//! The profile Quickplay displays. Hytale Connect authenticates the player in the browser.
//! The player chooses a profile there. Only its public name, ID and cached skin go to disk.
//! Game launch, the server console and the downloader have independent authentication.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use bridge::{
    hytale_character::{HytaleAccountState, HytaleCharacter, HytaleProfile, HytaleSignIn, valid_public_id},
    message::MessageToFrontend,
};
use parking_lot::Mutex;
use schema::{hytale::HytaleServerFiles, hytale_character::PlayerSkin};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::character::{self, ZipAssets};
use crate::BackendState;

const PLAYERDB_URL: &str = "https://playerdb.co/api/player/hytale/";

/// The record of who's signed in, in the launcher's folder.
pub(crate) const ACCOUNT_FILE: &str = "hytale_account.json";

/// How long a skin is shown before PlayerDB is asked again.
const SKIN_REFRESH: Duration = Duration::from_secs(60 * 60);
/// How long after a failed skin lookup before trying again.
const SKIN_RETRY: Duration = Duration::from_secs(5 * 60);

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct StoredAccount {
    profile: Option<StoredProfile>,
    skin: Option<PlayerSkin>,
    /// When PlayerDB was last asked, in seconds since 1970.
    skin_checked: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredProfile {
    uuid: Uuid,
    username: String,
}

#[derive(Default)]
pub(crate) struct HytaleAccount {
    inner: Mutex<Inner>,
}

#[derive(Default)]
struct Inner {
    path: Option<PathBuf>,
    stored: StoredAccount,
    sign_in: Option<HytaleSignIn>,
    generation: u64,
    cancel: Option<tokio::sync::oneshot::Sender<()>>,
    skin_revision: u64,
    last_skin_attempt: Option<Instant>,
    skin_refreshing: bool,
    /// The last player put together, and from what.
    character: Option<(CharacterKey, Arc<HytaleCharacter>)>,
}

#[derive(PartialEq, Eq)]
struct CharacterKey {
    skin: PlayerSkin,
    assets: PathBuf,
    modified: Option<SystemTime>,
}

impl Inner {
    fn state(&self) -> HytaleAccountState {
        HytaleAccountState {
            profile: self.stored.profile.as_ref().map(|profile| HytaleProfile {
                uuid: profile.uuid,
                username: profile.username.as_str().into(),
            }),
            sign_in: self.sign_in.clone(),
            skin_revision: self.skin_revision,
        }
    }

    fn cancel_sign_in(&mut self) {
        self.generation += 1;
        self.cancel = None; // Closing the sender releases the loopback listener.
        self.sign_in = None;
    }

    fn save(&self) -> bool {
        let Some(path) = &self.path else {
            return false;
        };
        let result = if self.stored.profile.is_none() {
            match std::fs::remove_file(path) {
                Err(err) if err.kind() != std::io::ErrorKind::NotFound => Err(err.into()),
                _ => Ok(()),
            }
        } else {
            serde_json::to_vec_pretty(&self.stored)
                .map_err(anyhow::Error::from)
                .and_then(|bytes| crate::fs::write_safe(path, &bytes).map_err(anyhow::Error::from))
        };
        if let Err(err) = result {
            log::error!("Unable to save the Hytale account: {err}");
            return false;
        }
        true
    }

    fn skin_is_stale(&self, now: Instant) -> bool {
        if self.stored.profile.is_none() || self.skin_refreshing {
            return false;
        }
        if self.last_skin_attempt.is_some_and(|attempt| now.duration_since(attempt) < SKIN_RETRY) {
            return false;
        }
        self.stored
            .skin_checked
            .is_none_or(|checked| unix_now().saturating_sub(checked) >= SKIN_REFRESH.as_secs())
    }
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|time| time.as_secs())
        .unwrap_or_default()
}

impl HytaleAccount {
    pub(crate) fn load(&self, path: &Path) {
        let mut inner = self.inner.lock();
        inner.stored = match crate::fs::read_json::<StoredAccount>(path) {
            Ok(stored) => stored,
            Err(err) => {
                if path.exists() {
                    log::error!("Unable to read the Hytale account: {err}");
                }
                StoredAccount::default()
            },
        };
        inner.path = Some(path.to_owned());
    }
}

#[derive(Deserialize)]
struct PlayerDbResponse {
    #[serde(default)]
    success: bool,
    #[serde(default)]
    data: Option<PlayerDbData>,
}

#[derive(Deserialize)]
struct PlayerDbData {
    player: Option<PlayerDbPlayer>,
}

#[derive(Deserialize)]
struct PlayerDbPlayer {
    id: Uuid,
    #[serde(default)]
    skin: Option<PlayerSkin>,
}

impl PlayerDbResponse {
    fn skin_for(self, uuid: Uuid) -> Option<PlayerSkin> {
        let player = self.data?.player?;
        if !self.success || player.id != uuid {
            return None;
        }
        player.skin.filter(|skin| *skin != PlayerSkin::default())
    }
}

impl BackendState {
    fn hytale_account(&self) -> &HytaleAccount {
        &self.hytale.account
    }

    pub(crate) fn load_hytale_account(&self) {
        self.hytale_account().load(&self.directories.root_launcher_dir.join(ACCOUNT_FILE));
        self.publish_hytale_account(&self.hytale_account().inner.lock());
    }

    fn publish_hytale_account(&self, inner: &Inner) {
        self.send.send(MessageToFrontend::HytaleAccountUpdated { state: inner.state() });
    }

    pub(crate) fn start_hytale_sign_in(self: &Arc<Self>, public_client_id: Option<Arc<str>>) {
        let mut inner = self.hytale_account().inner.lock();
        inner.cancel_sign_in();
        let client_id = public_client_id
            .map(|id| id.to_string())
            .or_else(|| std::env::var("PANDORA_HYTALE_CLIENT_ID").ok())
            .or_else(|| option_env!("PANDORA_HYTALE_CLIENT_ID").map(str::to_owned));
        let Some(id) = client_id.filter(|id| valid_public_id(id)) else {
            inner.sign_in = Some(HytaleSignIn::Setup {
                redirect: auth::hytale::REDIRECT,
            });
            self.publish_hytale_account(&inner);
            return;
        };
        let generation = inner.generation;
        let (cancel, cancelled) = tokio::sync::oneshot::channel();
        inner.cancel = Some(cancel);
        inner.sign_in = Some(HytaleSignIn::Starting);
        self.publish_hytale_account(&inner);
        drop(inner);

        let this = self.clone();
        tokio::spawn(async move {
            let client = this.http_client_provider.client();
            let result = tokio::select! {
                biased;
                _ = cancelled => return,
                result = auth::hytale::sign_in(&client, &id, |url| {
                    let mut inner = this.hytale_account().inner.lock();
                    if inner.generation == generation {
                        inner.sign_in = Some(HytaleSignIn::Browser(url.as_str().into()));
                        this.publish_hytale_account(&inner);
                    }
                }) => result,
            };
            let mut inner = this.hytale_account().inner.lock();
            if inner.generation != generation {
                return;
            }
            inner.cancel = None;
            match result {
                Err(message) => inner.sign_in = Some(HytaleSignIn::Failed(message.into())),
                Ok(profile) => {
                    inner.stored = StoredAccount {
                        profile: Some(StoredProfile {
                            uuid: profile.uuid,
                            username: profile.username,
                        }),
                        ..StoredAccount::default()
                    };
                    inner.sign_in = None;
                    inner.last_skin_attempt = None;
                    inner.skin_refreshing = false;
                    inner.skin_revision += 1;
                    inner.character = None;
                    if !inner.save() {
                        this.send.send_warning(
                            "This Hytale profile could not be saved. It is available until Pandora closes.",
                        );
                    }
                },
            }
            this.publish_hytale_account(&inner);
        });
    }

    pub(crate) fn cancel_hytale_sign_in(&self) {
        let mut inner = self.hytale_account().inner.lock();
        inner.cancel_sign_in();
        self.publish_hytale_account(&inner);
    }

    pub(crate) fn sign_out_hytale(&self) {
        let mut inner = self.hytale_account().inner.lock();
        inner.cancel_sign_in();
        inner.stored = StoredAccount::default();
        inner.character = None;
        inner.skin_refreshing = false;
        inner.last_skin_attempt = None;
        inner.skin_revision += 1;
        if !inner.save() {
            self.send
                .send_warning("Could not remove hytale_account.json. The saved profile may reappear on restart.");
        }
        self.publish_hytale_account(&inner);
    }

    /// Asks PlayerDB for the signed-in player's skin, in the background. The model is told to
    /// update if it changed.
    fn refresh_hytale_skin(self: &Arc<Self>, revision: u64) {
        let uuid = {
            let mut inner = self.hytale_account().inner.lock();
            if inner.skin_revision != revision || !inner.skin_is_stale(Instant::now()) {
                return;
            }
            let Some(profile) = &inner.stored.profile else {
                return;
            };
            let uuid = profile.uuid;
            inner.skin_refreshing = true;
            inner.last_skin_attempt = Some(Instant::now());
            uuid
        };
        let this = self.clone();
        tokio::spawn(async move {
            let result = this.fetch_hytale_skin(uuid).await;
            let mut inner = this.hytale_account().inner.lock();
            if inner.skin_revision != revision {
                return;
            }
            inner.skin_refreshing = false;
            let Ok(Some(skin)) = result else {
                return;
            };
            let changed = inner.stored.skin.as_ref() != Some(&skin);
            inner.stored.skin = Some(skin);
            inner.stored.skin_checked = Some(unix_now());
            inner.save();
            if changed {
                inner.skin_revision += 1;
                this.publish_hytale_account(&inner);
            }
        });
    }

    /// The player's skin from PlayerDB. `Ok(None)` if it has none to give, as for a player it
    /// hasn't seen.
    async fn fetch_hytale_skin(&self, uuid: Uuid) -> anyhow::Result<Option<PlayerSkin>> {
        let response = self.http_client_provider.client().get(format!("{PLAYERDB_URL}{uuid}")).send().await?;
        let response: PlayerDbResponse = response.error_for_status()?.json().await?;
        Ok(response.skin_for(uuid))
    }

    /// Prefer an official install. An incomplete update or an unsupported asset
    /// format in one archive should not hide a working copy in another.
    fn hytale_assets(&self) -> impl Iterator<Item = PathBuf> {
        let official = self
            .find_hytale_installs()
            .into_iter()
            .filter_map(|game| HytaleServerFiles::find(&game).map(|files| files.assets));
        let servers: Vec<PathBuf> = self
            .hytale
            .entries
            .lock()
            .values()
            .filter_map(|entry| entry.files().map(|files| files.assets))
            .collect();
        official.chain(servers).filter(|path| path.is_file())
    }

    pub(crate) async fn get_hytale_character(self: &Arc<Self>, default: bool) -> Option<Arc<HytaleCharacter>> {
        let (skin, revision) = {
            let inner = self.hytale_account().inner.lock();
            let skin = match (&inner.stored.profile, &inner.stored.skin) {
                (Some(_), Some(skin)) if !default => skin.clone(),
                _ => character::default_skin(),
            };
            (skin, inner.skin_revision)
        };
        let this = self.clone();
        let character = tokio::task::spawn_blocking(move || {
            for assets in this.hytale_assets() {
                let key = CharacterKey {
                    modified: std::fs::metadata(&assets).and_then(|metadata| metadata.modified()).ok(),
                    assets,
                    skin: skin.clone(),
                };
                if let Some((cached, character)) = &this.hytale_account().inner.lock().character
                    && *cached == key
                {
                    return Some(character.clone());
                }

                let started = Instant::now();
                let Ok(mut zip) = ZipAssets::open(&key.assets) else {
                    continue;
                };
                let Some(character) = character::compose(&mut zip, &skin) else {
                    continue;
                };
                log::debug!("Put a Hytale player together in {:?}", started.elapsed());
                let character = Arc::new(character);
                let mut inner = this.hytale_account().inner.lock();
                if inner.skin_revision == revision {
                    inner.character = Some((key, character.clone()));
                }
                return Some(character);
            }
            None
        })
        .await
        .ok()
        .flatten()?;
        // Do not send the profile ID to a skin service if we can't display the result.
        if !default {
            self.refresh_hytale_skin(revision);
        }
        Some(character)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_stored_account_holds_no_tokens() {
        let stored = StoredAccount {
            profile: Some(StoredProfile {
                uuid: Uuid::nil(),
                username: "Someone".into(),
            }),
            skin: Some(PlayerSkin::default()),
            skin_checked: Some(1),
        };
        let json = serde_json::to_value(&stored).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "profile": {"username": "Someone", "uuid": Uuid::nil()},
                "skin": PlayerSkin::default(),
                "skin_checked": 1
            })
        );
    }

    #[test]
    fn sign_in_is_cancelled_and_its_browser_url_is_private() {
        let (tx, mut cancelled) = tokio::sync::oneshot::channel();
        let mut inner = Inner {
            cancel: Some(tx),
            sign_in: Some(HytaleSignIn::Browser("private-url".into())),
            ..Default::default()
        };
        assert!(!format!("{:?}", inner.state()).contains("private-url"));
        let old = inner.generation;
        inner.cancel_sign_in();
        assert_ne!(inner.generation, old);
        assert!(inner.sign_in.is_none());
        assert_eq!(cancelled.try_recv(), Err(tokio::sync::oneshot::error::TryRecvError::Closed));
        assert!(!valid_public_id("hytale-server"));
        assert!(!valid_public_id(""));
        assert!(valid_public_id("example-app-id"));
    }

    #[test]
    fn skins_are_refreshed_hourly_and_retried_after_a_while() {
        let now = Instant::now();
        let mut inner = Inner::default();
        assert!(!inner.skin_is_stale(now), "nobody signed in");
        inner.stored.profile = Some(StoredProfile {
            uuid: Uuid::nil(),
            username: "Someone".into(),
        });
        assert!(inner.skin_is_stale(now), "never looked up");
        inner.stored.skin_checked = Some(unix_now());
        assert!(!inner.skin_is_stale(now));
        inner.stored.skin_checked = Some(unix_now() - SKIN_REFRESH.as_secs());
        assert!(inner.skin_is_stale(now));
        inner.last_skin_attempt = Some(now);
        assert!(!inner.skin_is_stale(now), "just tried");
        assert!(inner.skin_is_stale(now + SKIN_RETRY));
        inner.skin_refreshing = true;
        assert!(!inner.skin_is_stale(now + SKIN_RETRY), "already asking");
    }

    #[test]
    fn only_accept_a_skin_for_the_linked_player() {
        let found: PlayerDbResponse = serde_json::from_str(
            r#"{"code":"player.found","success":true,"data":{"player":{"id":"00000000-0000-0000-0000-000000000042","username":"y",
                "skin":{"bodyCharacteristic":"Default.10","haircut":"Bob.Black"}}}}"#,
        )
        .unwrap();
        let id = Uuid::from_u128(0x42);
        let skin = found.skin_for(id).unwrap();
        assert_eq!(skin.haircut.as_deref(), Some("Bob.Black"));

        let no_skin: PlayerDbResponse = serde_json::from_str(
            r#"{"success":true,"data":{"player":{"id":"00000000-0000-0000-0000-000000000042","skin":null}}}"#,
        )
        .unwrap();
        assert!(no_skin.skin_for(id).is_none());
        let wrong_player: PlayerDbResponse = serde_json::from_str(
            r#"{"success":true,"data":{"player":{"id":"00000000-0000-0000-0000-000000000043","skin":{"haircut":"Bob.Black"}}}}"#
        ).unwrap();
        assert!(wrong_player.skin_for(id).is_none());

        let missing: PlayerDbResponse =
            serde_json::from_str(r#"{"code":"player.not_found","success":false,"data":{}}"#).unwrap();
        assert!(missing.skin_for(id).is_none());
    }
}
