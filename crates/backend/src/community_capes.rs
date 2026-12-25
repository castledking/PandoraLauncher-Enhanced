//! Talks to the service that has the capes players have published.
//!
//! Anyone can look at them. Publishing and reporting take a Minecraft account, which is proven the
//! same way as when joining a server: the launcher tells Mojang it's joining, and the service asks
//! Mojang whether that's true. The account's own token goes nowhere but to Mojang.

use std::sync::Arc;

use bridge::capes::{CapeSearch, CapesError, CommunityCape, CommunityCapes, ReportReason};
use parking_lot::Mutex;
use reqwest::{RequestBuilder, StatusCode, header::CONTENT_TYPE};
use rustc_hash::FxHashMap;
use schema::unique_bytes::UniqueBytes;
use serde::{
    Deserialize, Serialize,
    de::{DeserializeOwned, IgnoredAny},
};
use sha1::{Digest, Sha1};
use uuid::Uuid;

use crate::BackendState;

/// Where the service is, and the accounts that have proven themselves to it.
pub struct CapesService {
    url: String,
    sessions: Mutex<FxHashMap<Uuid, Arc<str>>>,
    /// Held while logging in, for that not to be done twice at once.
    logging_in: tokio::sync::Mutex<()>,
}

impl Default for CapesService {
    fn default() -> Self {
        // Without a service, there's nothing that would ask it for anything
        Self::at(bridge::capes::community_url().unwrap_or_default().into())
    }
}

#[derive(Deserialize)]
struct Page {
    capes: Vec<Listed>,
    next: Option<Arc<str>>,
}

#[derive(Deserialize)]
struct Listed {
    id: Arc<str>,
    name: Arc<str>,
    /// The hash its picture is found by.
    texture: String,
    author: Author,
}

#[derive(Deserialize)]
struct Author {
    id: Uuid,
    name: Arc<str>,
}

#[derive(Deserialize)]
struct Refusal {
    error: Arc<str>,
}

#[derive(Deserialize)]
struct Nonce {
    nonce: String,
}

#[derive(Serialize)]
struct Proof<'a> {
    nonce: &'a str,
    name: &'a str,
}

#[derive(Deserialize)]
struct Session {
    token: Arc<str>,
}

impl CapesService {
    pub fn at(url: String) -> Self {
        Self {
            url: url.trim_end_matches('/').to_owned(),
            sessions: Default::default(),
            logging_in: Default::default(),
        }
    }

    fn to(&self, path: &str) -> String {
        format!("{}/v1/{path}", self.url)
    }

    fn cape(&self, listed: Listed) -> Option<CommunityCape> {
        // It's made part of an address, so it has to be what it's supposed to be
        let is_hash = !listed.texture.is_empty() && listed.texture.bytes().all(|byte| byte.is_ascii_hexdigit());
        is_hash.then(|| CommunityCape {
            url: self.to(&format!("textures/{}.png", listed.texture)).into(),
            id: listed.id,
            name: listed.name,
            author: listed.author.id,
            author_name: listed.author.name,
        })
    }

    async fn search(&self, client: &reqwest::Client, search: &CapeSearch) -> Result<CommunityCapes, CapesError> {
        let mut query = Vec::new();
        if !search.text.is_empty() {
            query.push(("text", search.text.to_string()));
        }
        if let Some(author) = search.author {
            query.push(("author", author.to_string()));
        }
        if let Some(after) = &search.after {
            query.push(("after", after.to_string()));
        }
        let page: Page = answer(client.get(self.to("capes")).query(&query)).await?;
        Ok(CommunityCapes {
            capes: page.capes.into_iter().filter_map(|listed| self.cape(listed)).collect(),
            next: page.next,
        })
    }
}

/// What an account tells Mojang it's joining. It's not the service's to choose, or it could pick a
/// Minecraft server and join that as the player.
fn server_id(nonce: &str) -> String {
    hex::encode(Sha1::digest(format!("pandora-capes:{nonce}")))
}

async fn answer<T: DeserializeOwned>(request: RequestBuilder) -> Result<T, CapesError> {
    let unreachable = |error: reqwest::Error| {
        log::warn!("No answer from the capes service: {error:?}");
        CapesError::Unreachable
    };
    let response = request.send().await.map_err(unreachable)?;
    let status = response.status();
    if status.is_success() {
        return response.json().await.map_err(unreachable);
    }
    if status == StatusCode::UNAUTHORIZED {
        return Err(CapesError::NeedsLogin);
    }
    match response.json::<Refusal>().await {
        Ok(refusal) if status.is_client_error() => Err(CapesError::Refused(refusal.error)),
        _ => {
            log::warn!("The capes service answered with {status}");
            Err(CapesError::Unreachable)
        },
    }
}

impl BackendState {
    pub async fn community_capes(&self, search: CapeSearch) -> Result<CommunityCapes, CapesError> {
        self.capes.search(&self.http_client_provider.client(), &search).await
    }

    pub async fn publish_cape(
        &self,
        account: Uuid,
        name: &str,
        cape: &UniqueBytes,
    ) -> Result<CommunityCape, CapesError> {
        let published = self.send_as(account, |client| {
            client
                .post(self.capes.to("capes"))
                .query(&[("name", name)])
                .header(CONTENT_TYPE, "image/png")
                .body(cape.to_vec())
        });
        self.capes.cape(published.await?).ok_or(CapesError::Unreachable)
    }

    pub async fn unpublish_cape(&self, account: Uuid, cape: &str) -> Result<(), CapesError> {
        let url = self.capes.to(&format!("capes/{cape}"));
        self.send_as(account, |client| client.delete(&url)).await.map(|IgnoredAny| ())
    }

    pub async fn report_cape(
        &self,
        account: Uuid,
        cape: &str,
        reason: ReportReason,
        details: &str,
    ) -> Result<(), CapesError> {
        let url = self.capes.to(&format!("capes/{cape}/reports"));
        let report = serde_json::json!({ "reason": reason.as_str(), "details": details });
        self.send_as(account, |client| client.post(&url).json(&report)).await.map(|IgnoredAny| ())
    }

    /// Sends something that needs an account, logging in for it if that wasn't done or has expired.
    async fn send_as<T: DeserializeOwned>(
        &self,
        account: Uuid,
        request: impl Fn(reqwest::Client) -> RequestBuilder,
    ) -> Result<T, CapesError> {
        let known = self.capes.sessions.lock().get(&account).cloned();
        if let Some(session) = known {
            match answer(request(self.http_client_provider.client()).bearer_auth(&session)).await {
                Err(CapesError::NeedsLogin) => {
                    let mut sessions = self.capes.sessions.lock();
                    if sessions.get(&account) == Some(&session) {
                        sessions.remove(&account);
                    }
                },
                result => return result,
            }
        }
        let session = self.log_in_to_capes(account).await?;
        answer(request(self.http_client_provider.client()).bearer_auth(&session)).await
    }

    async fn log_in_to_capes(&self, account: Uuid) -> Result<Arc<str>, CapesError> {
        let _logging_in = self.capes.logging_in.lock().await;
        if let Some(session) = self.capes.sessions.lock().get(&account) {
            return Ok(session.clone());
        }
        // For trying things out without an account
        #[cfg(debug_assertions)]
        if let Ok(session) = std::env::var("PANDORA_CAPES_SESSION") {
            return Ok(session.into());
        }

        let (profile, access_token) = self.noninteractive_login_flow(account).await.ok_or(CapesError::NeedsLogin)?;
        let client = self.http_client_provider.client();
        let Nonce { nonce } = answer(client.post(self.capes.to("login"))).await?;
        if self.join_session(&profile, &access_token, &server_id(&nonce)).await.is_err() {
            return Err(CapesError::NeedsLogin);
        }
        let proof = Proof {
            nonce: &nonce,
            name: &profile.name,
        };
        let Session { token } = answer(client.post(self.capes.to("login/finish")).json(&proof)).await?;
        self.capes.sessions.lock().insert(account, token.clone());
        Ok(token)
    }
}

#[cfg(test)]
mod tests {
    use super::{CapesService, Listed, server_id};

    #[test]
    fn the_service_cant_choose_what_is_joined() {
        // The service works this out as well, so it can't change by itself
        assert_eq!(server_id("abc"), "ef4aeccb608760ce9edd58b2b67a9e5195f73b91");
    }

    #[test]
    fn pictures_come_from_the_service() {
        let service = CapesService::at("http://localhost:3000/capes/".into());
        let listed = |texture: &str| {
            let json = serde_json::json!({
                "id": "1",
                "name": "Banner",
                "texture": texture,
                "author": { "id": "069a79f444e94726a5befca90e38aaf5", "name": "Notch" },
                "published": 0,
            });
            serde_json::from_value::<Listed>(json).unwrap()
        };
        let cape = service.cape(listed("00ff")).unwrap();
        assert_eq!(&*cape.url, "http://localhost:3000/capes/v1/textures/00ff.png");
        assert!(service.cape(listed("../login")).is_none());
        assert!(service.cape(listed("")).is_none());
    }
}
