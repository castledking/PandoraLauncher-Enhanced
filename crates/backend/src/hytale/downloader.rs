//! Run the official CLI in a private, single-use directory. Credentials and raw CLI
//! output never enter a server, launcher log, or Minecraft account store.
use std::{
    fs,
    io::{Cursor, Read},
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::Duration,
};

use anyhow::{Context, Result, bail, ensure};
use bridge::{
    hytale::{DOWNLOADER_SUPPORTED, Patchline, ServerPackage},
    modal_action::{ModalAction, ModalActionVisitUrl, ProgressTracker, ProgressTrackerFinishType},
};
use schema::hytale::GAME_DIR;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncBufReadExt, BufReader};
use zip::ZipArchive;

use super::{BackendState, RECORD, auth, is_valid_server_name, package};

const URL: &str = "https://downloader.hytale.com/hytale-downloader.zip";
// Official release 2026.05.13-99ade04. Review new binaries before changing these.
const CLI: (&str, &str) = if cfg!(windows) {
    (
        "hytale-downloader-windows-amd64.exe",
        "4b8aa98917368be71705a0903d15d2fc7e64fa2d60c5f5917e3015778afb704b",
    )
} else {
    (
        "hytale-downloader-linux-amd64",
        "52574d96cb67363c0eb4b5f1734348b00db4f39b7dcedfa8d56232eeced4705c",
    )
};

struct Stage(PathBuf);

impl Stage {
    fn new(parent: &Path) -> Result<Self> {
        fs::create_dir_all(parent)?;
        let path = parent.join(format!(".download-{:032x}", rand::random::<u128>()));
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder.create(&path)?;
        Ok(Self(path))
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        if let Err(err) = fs::remove_dir_all(&self.0) {
            log::warn!("Cannot clear private Hytale staging folder {}: {err}", self.0.display());
        }
    }
}

fn unpack_cli(stage: &Path, bytes: Vec<u8>) -> Result<PathBuf> {
    let mut bundle = ZipArchive::new(Cursor::new(bytes))?;
    let mut binary = Vec::new();
    bundle.by_name(CLI.0)?.take(32 << 20).read_to_end(&mut binary)?;
    ensure!(
        hex::encode(Sha256::digest(&binary)) == CLI.1,
        "The official downloader changed or failed verification. Update Pandora or import a local installation."
    );
    let exe = stage.join(CLI.0);
    fs::write(&exe, binary)?;
    #[cfg(unix)]
    fs::set_permissions(&exe, std::os::unix::fs::PermissionsExt::from_mode(0o700))?;
    Ok(exe)
}

async fn fetch_cli(backend: &BackendState, stage: &Path) -> Result<PathBuf> {
    ensure!(DOWNLOADER_SUPPORTED, "Use a local installation on this platform");
    let mut response = backend.http_client_provider.redirecting().get(URL).send().await?.error_for_status()?;
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        ensure!(bytes.len() + chunk.len() <= 32 << 20, "Unexpected downloader size");
        bytes.extend_from_slice(&chunk);
    }
    unpack_cli(stage, bytes)
}

/// The CLI prints both a complete link and a separate code. Strip the query
/// before the page reaches the browser. Only accept the official HTTPS origins.
fn authorization(line: &str) -> Option<ModalActionVisitUrl> {
    let mut url = url::Url::parse(line.trim()).ok()?;
    let code = url.query_pairs().find(|(key, _)| key == "user_code")?.1.into_owned();
    if !(6..=24).contains(&code.len()) || !code.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
        return None;
    }
    url.set_query(None);
    Some(ModalActionVisitUrl {
        url: auth::device_page(url.as_str())?,
        message: format!("Copy {code} and open Hytale").into(),
        copy_on_open: Some(code.into()),
        prevent_auto_finish: false,
    })
}

async fn run_cli(
    exe: &Path,
    stage: &Path,
    channel: Patchline,
    action: &ModalAction,
    tracker: &ProgressTracker,
) -> Result<()> {
    let mut command = tokio::process::Command::new(exe);
    #[cfg(windows)]
    command.creation_flags(0x08000000); // CREATE_NO_WINDOW
    let mut child = command
        .current_dir(stage)
        .args([
            "-skip-update-check",
            "-patchline",
            channel.name(),
            "-download-path",
            "game.zip",
            "-credentials-path",
            ".hytale-downloader-credentials.json",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .context("Could not run the Hytale Downloader")?;
    let mut stdout = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut stderr = BufReader::new(child.stderr.take().unwrap()).lines();
    let (mut out, mut err) = (true, true);
    let mut tick = tokio::time::interval(Duration::from_millis(500));
    let zip = stage.join("game.zip");
    let mut received = 0;
    loop {
        let line = tokio::select! {
            biased;
            _ = action.request_cancel.cancelled() => {
                child.kill().await?;
                bail!("Cancelled");
            }
            status = child.wait() => {
                ensure!(status?.success(), "Hytale Downloader failed. Check network access, account entitlement and available space.");
                return Ok(());
            }
            _ = tick.tick() => {
                if let Ok(meta) = zip.metadata() && meta.len() > received {
                    received = meta.len();
                    action.unset_visit_url();
                    tracker.set_title(format!("Downloading server files · {} MiB",received >> 20).into());
                }
                continue;
            }
            line = stdout.next_line(), if out => {let line = line?; out = line.is_some(); line}
            line = stderr.next_line(), if err => {let line = line?; err = line.is_some(); line}
        };
        if received == 0
            && let Some(prompt) = line.as_deref().and_then(authorization)
        {
            tracker.set_title("Authorize the download with your Hytale account".into());
            action.set_visit_url(prompt);
        }
    }
}

async fn download(
    backend: &BackendState,
    stage: Stage,
    channel: Patchline,
    action: &ModalAction,
    tracker: &ProgressTracker,
) -> Result<Stage> {
    let exe = tokio::select! {
        _ = action.request_cancel.cancelled() => bail!("Cancelled"),
        result = fetch_cli(backend, &stage.0) => result?,
    };
    tracker.set_title("Starting Hytale Downloader".into());
    let result = run_cli(&exe, &stage.0, channel, action, tracker).await;
    action.unset_visit_url();
    result?;
    tracker.set_title("Checking and extracting server files".into());
    let (action, tracker) = (action.clone(), tracker.clone());
    tokio::task::spawn_blocking(move || {
        package::extract(&stage.0, channel, &action, &tracker)?;
        Ok(stage)
    })
    .await?
}

fn publish(servers: &Path, name: &str, stage: &Stage) -> Result<schema::hytale::HytaleServerConfiguration> {
    let root = servers.join(name);
    let configuration = super::new_configuration(None);
    let record = serde_json::to_vec_pretty(&configuration)?;
    fs::create_dir_all(servers)?;
    fs::create_dir(&root).context("Could not reserve the new server folder")?;
    if let Err(err) = fs::rename(stage.0.join(GAME_DIR), root.join(GAME_DIR))
        .and_then(|_| crate::fs::write_safe(&root.join(RECORD), &record))
    {
        _ = fs::remove_dir_all(&root);
        return Err(err.into());
    }
    Ok(configuration)
}

impl BackendState {
    pub(crate) async fn provision_hytale_server(self: Arc<Self>, request: ServerPackage, action: ModalAction) {
        let tracker = action.push_tracker("Preparing Hytale server files".into());
        let result = self.provision(&request, &action, &tracker).await;
        tracker.set_finished(ProgressTrackerFinishType::from_err(result.is_err()));
        self.send_hytale_servers();
        match result {
            Ok(()) => {
                self.send.send_success("Hytale server files installed");
                action.set_finished();
            },
            Err(err) if action.has_requested_cancel() && err.to_string() == "Cancelled" => action.set_finished(),
            Err(err) => action.set_finished_with_error(format!("{err:#}").into()),
        }
    }

    async fn provision(&self, request: &ServerPackage, action: &ModalAction, tracker: &ProgressTracker) -> Result<()> {
        let servers = &self.directories.hytale_servers_dir;
        let stage = Stage::new(servers.parent().unwrap())?;
        match *request {
            ServerPackage::Install { ref name, channel } => {
                ensure!(is_valid_server_name(name), "Invalid server name");
                let root = servers.join(&**name);
                ensure!(!root.try_exists()? && !self.hytale.is_name_taken(name), "That server already exists");
                let stage = download(self, stage, channel, action, tracker).await?;
                ensure!(!action.has_requested_cancel(), "Cancelled");
                // Reserve the destination again after the network round trip.
                let configuration = publish(servers, name, &stage)?;
                self.hytale.register(name.clone(), root.into(), configuration);
            },
            ServerPackage::Update { id, .. } | ServerPackage::Restore { id } => {
                let root = {
                    let mut entries = self.hytale.entries.lock();
                    let entry = entries.get_mut(&id).context("Unknown Hytale server")?;
                    ensure!(
                        !entry.updating
                            && !entry.starting
                            && entry.running.is_none()
                            && entry.recovery.retry_at.is_none(),
                        "Stop the server and cancel pending restarts before updating"
                    );
                    package::check_target(&entry.root)?;
                    entry.updating = true;
                    entry.root.clone()
                };
                let _unlock = scopeguard::guard((), |_| {
                    if let Some(entry) = self.hytale.entries.lock().get_mut(&id) {
                        entry.updating = false;
                    }
                });
                self.send_hytale_servers();
                let restore = matches!(request, ServerPackage::Restore { .. });
                let stage = if let ServerPackage::Update { channel, .. } = *request {
                    download(self, stage, channel, action, tracker).await?
                } else {
                    ensure!(package::can_restore(&root), "No previous server package to restore");
                    stage
                };
                ensure!(!action.has_requested_cancel(), "Cancelled");
                tracker.set_title("Switching server files".into());
                package::replace(&root, &stage.0, restore)?;
            },
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use zip::{ZipWriter, write::SimpleFileOptions};

    fn zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
        for (name, data) in entries {
            writer.start_file(*name, SimpleFileOptions::default()).unwrap();
            writer.write_all(data).unwrap();
        }
        writer.finish().unwrap().into_inner()
    }

    fn archive(version: &[u8], aot: bool) -> Vec<u8> {
        let jar = zip(&[("META-INF/MANIFEST.MF", version)]);
        let assets = zip(&[("sample", version)]);
        let mut entries = vec![
            ("Server/HytaleServer.jar", jar.as_slice()),
            ("Assets.zip", assets.as_slice()),
            ("Server/Licenses/notice.txt", version),
            ("Server/config.json", b"not user data"),
            ("Server/auth.enc", b"not credentials"),
            ("Server/mods/unsafe.jar", b"not a mod"),
            ("start.sh", b"ignored"),
        ];
        if aot {
            entries.push(("Server/HytaleServer.aot", version));
        }
        zip(&entries)
    }

    fn extract(stage: &Stage, bytes: &[u8]) -> Result<()> {
        fs::write(stage.0.join("game.zip"), bytes)?;
        let action = ModalAction::default();
        package::extract(&stage.0, Patchline::PreRelease, &action, &action.push_tracker("Test".into()))
    }

    #[test]
    fn rejects_unknown_binary_before_writing_it() {
        let stage = Stage::new(&std::env::temp_dir()).unwrap();
        assert!(unpack_cli(&stage.0, zip(&[(CLI.0, b"unexpected")])).is_err());
        assert!(!stage.0.join(CLI.0).exists());
    }

    #[test]
    fn device_prompt_is_private_and_only_opens_the_official_page() {
        let page = "https://oauth.accounts.hytale.com/oauth2/device/verify";
        let prompt = authorization(&format!("{page}?user_code=TEST-1234")).unwrap();
        assert_eq!(&*prompt.url, page);
        assert_eq!(prompt.copy_on_open.as_deref(), Some("TEST-1234"));
        let action = ModalAction::default();
        action.set_visit_url(prompt);
        assert!(!format!("{action:?}").contains("TEST-1234"));
        assert!(authorization("https://example.org/device?user_code=TEST-1234").is_none());
        assert!(authorization(&format!("{page}?user_code=bad%0Acode")).is_none());
    }

    #[test]
    fn malformed_incomplete_and_escaping_packages_never_publish() {
        let outer = Stage::new(&std::env::temp_dir()).unwrap();
        for data in [
            vec![0xff],
            zip(&[("Assets.zip", b"missing jar")]),
            zip(&[("Assets.zip", b"broken"), ("Server/HytaleServer.jar", b"broken")]),
            zip(&[("Server/Licenses/../../../../escaped", b"x")]),
            zip(&[("Server/Licenses/..\\..\\escaped", b"x")]),
        ] {
            let stage = Stage::new(&outer.0).unwrap();
            let dir = stage.0.clone();
            assert!(extract(&stage, &data).is_err());
            drop(stage);
            assert!(!dir.exists());
        }
        assert_eq!(outer.0.read_dir().unwrap().count(), 0);
    }

    #[test]
    fn update_and_restore_preserve_mutable_data_and_rotate_only_packages() -> Result<()> {
        let root = Stage::new(&std::env::temp_dir())?;
        let stage = Stage::new(&root.0)?;
        extract(&root, &archive(b"original", true))?;
        let live = root.0.join("game/Server");
        assert!(!live.join("config.json").exists() && !live.join("auth.enc").exists());
        assert!(!live.join("mods").exists() && !root.0.join("game/start.sh").exists());
        let paths = ["auth.enc", "config.json", "universe/worlds/save", "mods/local.jar"];
        for path in paths {
            fs::create_dir_all(live.join(path).parent().unwrap())?;
            fs::write(live.join(path), b"preserve")?;
        }
        fs::remove_file(root.0.join("game/.pandora-channel"))?;
        let original = fs::read(root.0.join("game/Assets.zip"))?;
        extract(&stage, &archive(b"new", false))?;
        package::replace(&root.0, &stage.0, false)?;
        assert!(package::can_restore(&root.0));
        assert_eq!(package::channel(&root.0), Some(Patchline::PreRelease));
        assert!(!live.join("HytaleServer.aot").exists());
        assert_eq!(fs::read(live.join("Licenses/notice.txt"))?, b"new");
        assert_ne!(fs::read(root.0.join("game/Assets.zip"))?, original);
        let restore = Stage::new(&root.0)?;
        package::replace(&root.0, &restore.0, true)?;
        assert_eq!(fs::read(root.0.join("game/Assets.zip"))?, original);
        assert_eq!(package::channel(&root.0), None);
        assert_eq!(fs::read(live.join("HytaleServer.aot"))?, b"original");
        for path in paths {
            assert_eq!(fs::read(live.join(path))?, b"preserve");
        }
        Ok(())
    }

    #[test]
    fn failed_switch_rolls_back_and_conflicting_updates_are_refused() -> Result<()> {
        let root = Stage::new(&std::env::temp_dir())?;
        extract(&root, &archive(b"v1", true))?;
        let next = Stage::new(&root.0)?;
        extract(&next, &archive(b"v2", false))?;
        package::replace(&root.0, &next.0, false)?;
        let stage = Stage::new(&root.0)?;
        extract(&stage, &archive(b"v3", true))?;
        // Force the last rotation to fail after replacing the live files.
        fs::write(stage.0.join("obsolete"), b"occupied")?;
        assert!(package::replace(&root.0, &stage.0, false).is_err());
        assert_eq!(fs::read(root.0.join("game/Server/Licenses/notice.txt"))?, b"v2");
        assert_eq!(fs::read(root.0.join(".pandora-previous/Server/Licenses/notice.txt"))?, b"v1");
        assert!(!package::interrupted(&root.0));
        fs::create_dir_all(root.0.join("game/updater/staging/Server"))?;
        fs::write(root.0.join("game/updater/staging/Server/HytaleServer.jar"), b"server update")?;
        assert!(package::check_target(&root.0).is_err());
        Ok(())
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn successful_cli_install_publishes_only_package_files_and_record() -> Result<()> {
        let root = Stage::new(&std::env::temp_dir())?;
        let stage = Stage::new(&root.0)?;
        let exe = stage.0.join("fake");
        fs::write(stage.0.join("fixture.zip"), archive(b"test", true))?;
        fs::write(
            &exe,
            r#"#!/bin/sh
set -eu
test "$3" = "release"
echo private >.hytale-downloader-credentials.json
mv fixture.zip game.zip
"#,
        )?;
        fs::set_permissions(&exe, std::os::unix::fs::PermissionsExt::from_mode(0o700))?;
        let action = ModalAction::default();
        let tracker = action.push_tracker("Test".into());
        run_cli(&exe, &stage.0, Patchline::Release, &action, &tracker).await?;
        package::extract(&stage.0, Patchline::Release, &action, &tracker)?;
        let servers = root.0.join("servers");
        fs::create_dir_all(servers.join("taken"))?;
        assert!(publish(&servers, "taken", &stage).is_err());
        let configuration = publish(&servers, "new", &stage)?;
        drop(stage);
        let installed = servers.join("new");
        assert_eq!(package::channel(&installed), Some(Patchline::Release));
        assert_eq!(configuration.memory.unwrap().max, 4096);
        assert!(configuration.imported_from.is_none());
        assert!(installed.join(RECORD).is_file());
        assert_eq!(installed.read_dir()?.count(), 2);
        assert!(!installed.join("game/.hytale-downloader-credentials.json").exists());
        assert!(installed.join("game/Server/HytaleServer.jar").is_file());
        Ok(())
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn stand_in_cli_receives_channel_and_private_paths_and_can_be_cancelled() -> Result<()> {
        let stage = Stage::new(&std::env::temp_dir())?;
        let exe = stage.0.join("fake");
        fs::write(
            &exe,
            r#"#!/bin/sh
test "$*" = "-skip-update-check -patchline pre-release -download-path game.zip -credentials-path .hytale-downloader-credentials.json" || exit 2
echo dummy >.hytale-downloader-credentials.json
echo 'https://oauth.accounts.hytale.com/oauth2/device/verify?user_code=TEST-1234' >&2
exec sleep 60
"#,
        )?;
        fs::set_permissions(&exe, std::os::unix::fs::PermissionsExt::from_mode(0o700))?;
        let action = ModalAction::default();
        let tracker = action.push_tracker("Test".into());
        let run = run_cli(&exe, &stage.0, Patchline::PreRelease, &action, &tracker);
        let cancel = async {
            let notify = action.get_notify();
            while action.get_visit_url().is_none() {
                notify.notified().await;
            }
            action.request_cancel.cancel();
        };
        let (result, _) = tokio::time::timeout(Duration::from_secs(5), async { tokio::join!(run, cancel) }).await?;
        assert!(result.is_err());
        let path = stage.0.clone();
        assert!(path.join(".hytale-downloader-credentials.json").exists());
        drop(stage);
        assert!(!path.exists());
        Ok(())
    }
}
