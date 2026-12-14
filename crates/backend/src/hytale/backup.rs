//! Local, stopped-server snapshots. Never copy the server directory wholesale.
//! The UI supplies an ID. Paths are derived here and never read from a manifest.
use anyhow::{Context, Result, bail, ensure};
use bridge::{
    hytale::{HytalePropertiesPatch, HytaleServerId, ServerBackup},
    modal_action::{ModalAction, ProgressTracker, ProgressTrackerFinishType},
};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
};

use super::{BackendState, properties};

const BACKUPS: &str = ".pandora-backups";
const RESTORING: &str = ".pandora-restoring";
const CHECKSUM: &str = "snapshot-v1.sha256";

pub(super) fn interrupted(root: &Path) -> bool {
    root.join(RESTORING).symlink_metadata().is_ok()
}

fn directory(path: &Path) -> Result<bool> {
    match path.symlink_metadata() {
        Ok(meta) => {
            ensure!(meta.is_dir(), "Expected a local directory at {}", path.display());
            Ok(true)
        },
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

fn private_dir(path: &Path) -> Result<()> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(path)?;
    Ok(())
}

pub(super) fn list(root: &Path) -> Vec<u64> {
    let base = root.join(BACKUPS);
    if !directory(&base).unwrap_or(false) {
        return vec![];
    }
    let Ok(entries) = fs::read_dir(base) else { return vec![] };
    let mut ids = entries
        .flatten()
        .filter_map(|e| {
            let id = e.file_name().to_str()?.parse::<u64>().ok()?;
            (e.file_name() == id.to_string().as_str()
                && e.file_type().ok()?.is_dir()
                && e.path().join(CHECKSUM).symlink_metadata().ok()?.is_file())
            .then_some(id)
        })
        .collect::<Vec<_>>();
    ids.sort_unstable_by(|a, b| b.cmp(a));
    ids
}

fn mod_files(server: &Path) -> Result<Vec<PathBuf>> {
    let mods = server.join("mods");
    let mut files = Vec::new();
    if directory(&mods)? {
        for entry in fs::read_dir(mods)? {
            let entry = entry?;
            let path = entry.path();
            let ext = path.extension().and_then(|s| s.to_str()).unwrap_or_default();
            if ext.eq_ignore_ascii_case("jar") || ext.eq_ignore_ascii_case("zip") {
                ensure!(entry.file_type()?.is_file(), "Linked or invalid mod package");
                files.push(Path::new("mods").join(entry.file_name()));
            }
        }
    }
    Ok(files)
}

// RocksDB leaves LOCK on disk after a clean exit. On Unix it uses POSIX record
// locks, which do not conflict with flock. Keep the handles until the job ends.
fn lock_database(path: &Path) -> Result<File> {
    let file = File::options().read(true).write(true).open(path)?;
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        // SAFETY: file owns a valid descriptor for this call. Zero covers the whole file.
        if unsafe { libc::lockf(file.as_raw_fd(), libc::F_TLOCK, 0) } != 0 {
            return Err(std::io::Error::last_os_error().into());
        }
    }
    #[cfg(not(unix))]
    file.try_lock()?;
    Ok(file)
}

fn database_file(name: &str) -> bool {
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    matches!(name, "CURRENT" | "IDENTITY")
        || ["MANIFEST-", "OPTIONS-"]
            .iter()
            .any(|prefix| name.strip_prefix(prefix).is_some_and(digits))
        || name
            .split_once('.')
            .is_some_and(|(n, ext)| digits(n) && matches!(ext, "log" | "sst" | "blob" | "ldb"))
}

// Reject an unsafe world rather than produce a partial backup that would lose data on restore.
fn payload(server: &Path, locks: &mut Vec<File>, action: &ModalAction) -> Result<Vec<PathBuf>> {
    let mut files = mod_files(server)?;
    let universe = server.join("universe");
    if directory(&universe)? {
        for entry in walkdir::WalkDir::new(universe).follow_root_links(false) {
            cancel(action)?;
            let entry = entry?;
            let name = entry.file_name().to_str().context("Non-UTF-8 world filename")?.to_ascii_lowercase();
            let kind = entry.file_type();
            if kind.is_file() && entry.path().parent().and_then(Path::file_name).is_some_and(|n| n == "db") {
                let original = entry.file_name().to_str().unwrap();
                if original == "LOCK" {
                    locks.push(lock_database(entry.path()).context("World database is in use or cannot be locked")?);
                    continue;
                }
                if original == "LOG" || original.starts_with("LOG.old.") {
                    continue;
                }
                ensure!(database_file(original), "Unrecognized world database file {original}");
                files.push(entry.path().strip_prefix(server)?.to_owned());
                continue;
            }
            let ext = name.trim_end_matches(".bak").rsplit('.').next().unwrap_or("");
            ensure!(
                !name.contains("credential")
                    && !name.contains("token")
                    && !name.contains("password")
                    && !name.contains("secret")
                    && !name.starts_with("auth.")
                    && !name.starts_with("private_key")
                    && (kind.is_dir()
                        || (kind.is_file()
                            && matches!(ext, "json" | "bson" | "bin" | "dat" | "region" | "idx" | "png"))),
                "Unsupported or sensitive world entry {}. Check the save before backing up.",
                entry.path().display()
            );
            files.push(entry.path().strip_prefix(server)?.to_owned());
        }
    }
    files.sort();
    Ok(files)
}

fn cancel(action: &ModalAction) -> Result<()> {
    ensure!(!action.has_requested_cancel(), "Cancelled");
    Ok(())
}

fn copy_payload(
    source: &Path,
    dest: &Path,
    locks: &mut Vec<File>,
    action: &ModalAction,
    tracker: &ProgressTracker,
) -> Result<String> {
    cancel(action)?;
    let entries = payload(source, locks, action)?;
    tracker.set_total(entries.len());
    tracker.set_count(0);
    let mut digest = Sha256::new();
    let mut buffer = vec![0; 256 * 1024];
    for (index, relative) in entries.iter().enumerate() {
        cancel(action)?;
        let input = source.join(relative);
        let output = dest.join(relative);
        let name = relative.to_str().context("Unsupported filename")?;
        digest.update((name.len() as u64).to_le_bytes());
        digest.update(name.as_bytes());
        let meta = input.symlink_metadata()?;
        if meta.is_dir() {
            digest.update([0]);
            fs::create_dir_all(output)?;
        } else {
            ensure!(meta.is_file(), "Refusing a link or special file");
            digest.update([1]);
            digest.update(meta.len().to_le_bytes());
            fs::create_dir_all(output.parent().unwrap())?;
            let mut reader = File::open(input)?;
            let mut writer = File::create_new(output)?;
            let mut bytes = 0;
            loop {
                cancel(action)?;
                let n = reader.read(&mut buffer)?;
                if n == 0 {
                    break;
                }
                digest.update(&buffer[..n]);
                writer.write_all(&buffer[..n])?;
                bytes += n as u64;
            }
            ensure!(bytes == meta.len(), "A file changed while copying");
            writer.sync_all()?;
        }
        tracker.set_count(index + 1);
    }
    // Save only the public fields. Passwords, auth stores and unknown config keys stay live.
    let config = source.join(properties::CONFIG_FILE);
    if config.try_exists()? {
        ensure!(config.symlink_metadata()?.is_file(), "Invalid config.json");
    }
    let values = properties::read(&config).map_err(anyhow::Error::msg)?.properties;
    let patch = HytalePropertiesPatch {
        server_name: Some(values.server_name),
        motd: Some(values.motd),
        max_players: Some(values.max_players),
    };
    let path = dest.join(properties::CONFIG_FILE);
    properties::save(&path, bridge::hytale::HytaleConfigRevision(None), &patch).map_err(anyhow::Error::msg)?;
    digest.update(fs::read(path)?);
    Ok(hex::encode(digest.finalize()))
}

fn create(
    server: &Path,
    base: &Path,
    locks: &mut Vec<File>,
    action: &ModalAction,
    tracker: &ProgressTracker,
) -> Result<()> {
    let stage = base.join(format!(".creating-{:x}", rand::random::<u128>()));
    private_dir(&stage)?;
    let _cleanup = scopeguard::guard((), |_| {
        _ = fs::remove_dir_all(&stage);
    });
    let checksum = copy_payload(server, &stage, locks, action, tracker)?;
    fs::write(stage.join(CHECKSUM), checksum)?;
    cancel(action)?;
    let mut id = chrono::Utc::now().timestamp_millis() as u64;
    while base.join(id.to_string()).try_exists()? {
        id += 1;
    }
    fs::rename(&stage, base.join(id.to_string()))?;
    Ok(())
}

fn restore(root: &Path, server: &Path, snapshot: &Path, action: &ModalAction, tracker: &ProgressTracker) -> Result<()> {
    let base = root.join(BACKUPS);
    let stage = base.join(format!(".checking-{:x}", rand::random::<u128>()));
    private_dir(&stage)?;
    let _cleanup = scopeguard::guard((), |_| {
        _ = fs::remove_dir_all(&stage);
    });
    ensure!(
        snapshot.join(properties::CONFIG_FILE).symlink_metadata()?.is_file(),
        "Missing backup settings"
    );
    let expected = snapshot.join(CHECKSUM);
    let meta = expected.symlink_metadata()?;
    ensure!(meta.is_file() && meta.len() == 64, "Invalid snapshot checksum");
    let actual = copy_payload(snapshot, &stage, &mut Vec::new(), action, tracker)?;
    ensure!(
        fs::read_to_string(expected)? == actual,
        "Backup failed verification. The server is unchanged."
    );
    tracker.set_title("Backing up the current server before restoring".into());
    let mut locks = Vec::new();
    create(server, &base, &mut locks, action, tracker)?;
    let config = server.join(properties::CONFIG_FILE);
    let current = properties::read(&config).map_err(anyhow::Error::msg)?;
    let saved = properties::read(&stage.join(properties::CONFIG_FILE)).map_err(anyhow::Error::msg)?;
    let patch = HytalePropertiesPatch::between(&current.properties, &saved.properties);
    cancel(action)?;
    // From here onward finish the transaction even if the dialog closes.
    tracker.set_title("Restoring server data".into());
    switch(root, server, &stage, || {
        properties::save(&config, current.revision, &patch).map_err(anyhow::Error::msg)?;
        Ok(())
    })
}

fn switch(root: &Path, server: &Path, stage: &Path, save_config: impl FnOnce() -> Result<()>) -> Result<()> {
    let old = root.join(RESTORING);
    let parts = |dir: &Path| -> Result<Vec<PathBuf>> {
        let mut paths = mod_files(dir)?;
        if directory(&dir.join("universe"))? {
            paths.push("universe".into());
        }
        Ok(paths)
    };
    let live = parts(server)?;
    let incoming = parts(stage)?;
    private_dir(&old)?;
    let mut moves = vec![];
    let result = (|| -> Result<()> {
        for (from, to, paths) in [(server, old.as_path(), live), (stage, server, incoming)] {
            for part in paths {
                let src = from.join(&part);
                let dst = to.join(part);
                fs::create_dir_all(dst.parent().unwrap())?;
                fs::rename(&src, &dst)?;
                moves.push((src, dst));
            }
        }
        save_config()
    })();
    if result.is_err() {
        for (src, dst) in moves.into_iter().rev() {
            fs::rename(dst, src).context("Rollback interrupted. Preserve .pandora-restoring for recovery")?;
        }
    }
    fs::remove_dir_all(old).context("Check .pandora-restoring before starting")?;
    result
}

fn run(root: &Path, operation: ServerBackup, action: &ModalAction, tracker: &ProgressTracker) -> Result<()> {
    let server = root.join("game/Server");
    ensure!(
        directory(root)? && directory(&root.join("game"))? && directory(&server)?,
        "Missing server folder"
    );
    ensure!(!interrupted(root), "A previous restore needs recovery");
    let base = root.join(BACKUPS);
    if !directory(&base)? {
        private_dir(&base)?;
    }
    cancel(action)?;
    match operation {
        ServerBackup::Create => create(&server, &base, &mut Vec::new(), action, tracker),
        ServerBackup::Restore(id) | ServerBackup::Delete(id) => {
            if !list(root).contains(&id) {
                bail!("Backup no longer exists");
            }
            let snapshot = base.join(id.to_string());
            match operation {
                ServerBackup::Restore(_) => restore(root, &server, &snapshot, action, tracker),
                _ => Ok(fs::remove_dir_all(snapshot)?),
            }
        },
    }
}

impl BackendState {
    pub(crate) fn manage_hytale_backup(&self, id: HytaleServerId, operation: ServerBackup, action: ModalAction) {
        let tracker = action.push_tracker("Checking server data".into());
        let result = self
            .lock_hytale_files(id)
            .and_then(|(root, _unlock)| run(&root, operation, &action, &tracker));
        self.send_hytale_servers();
        tracker.set_finished(ProgressTrackerFinishType::from_err(result.is_err()));
        match result {
            Ok(()) => {
                self.send.send_success(match operation {
                    ServerBackup::Create => "Server backup created",
                    ServerBackup::Restore(_) => "Server backup restored",
                    ServerBackup::Delete(_) => "Server backup deleted",
                });
                action.set_finished();
            },
            Err(e) if e.to_string() == "Cancelled" => action.set_finished(),
            Err(e) => action.set_finished_with_error(format!("{e:#}").into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> impl std::ops::Deref<Target = PathBuf> {
        let root = std::env::temp_dir().join(format!("backup-test-{:x}", rand::random::<u128>()));
        let server = root.join("game/Server");
        let world = server.join("universe/worlds/default/db");
        fs::create_dir_all(&world).unwrap();
        for name in [
            "LOCK",
            "LOG",
            "000004.log",
            "CURRENT",
            "IDENTITY",
            "MANIFEST-000005",
            "OPTIONS-000007",
            "000003.sst",
        ] {
            fs::write(world.join(name), name).unwrap();
        }
        fs::create_dir(server.join("mods")).unwrap();
        for name in [
            "auth.enc",
            "HytaleServer.jar",
            "mods/mod.jar",
            "mods/pack.zip",
            "mods/settings.json",
            "config.json.bak",
        ] {
            fs::write(server.join(name), name).unwrap();
        }
        fs::write(
            server.join("config.json"),
            br#"{"Version":4,"Password":"sensitive","MOTD":"original","Other":9}"#,
        )
        .unwrap();
        scopeguard::guard(root, |root| {
            _ = fs::remove_dir_all(root);
        })
    }

    fn job(root: &Path, op: ServerBackup) -> Result<()> {
        let action = ModalAction::default();
        run(root, op, &action, &action.push_tracker("test".into()))
    }

    #[test]
    fn snapshots_preserve_world_database_and_mod_packages_but_exclude_secrets() {
        let root = fixture();
        let server = root.join("game/Server");
        job(&root, ServerBackup::Create).unwrap();
        let id = list(&root)[0];
        let backup = root.join(BACKUPS).join(id.to_string());
        for name in [
            "auth.enc",
            "HytaleServer.jar",
            "mods/settings.json",
            "config.json.bak",
            "universe/worlds/default/db/LOCK",
            "universe/worlds/default/db/LOG",
        ] {
            assert!(!backup.join(name).exists(), "{name}");
        }
        assert!(!fs::read_to_string(backup.join("config.json")).unwrap().contains("sensitive"));
        fs::write(server.join("config.json"), br#"{"Version":4,"Password":"keep","MOTD":"new","Other":10}"#).unwrap();
        fs::write(server.join("mods/new.jar"), "new").unwrap();
        fs::remove_file(server.join("mods/mod.jar")).unwrap();
        let log = server.join("universe/worlds/default/db/000004.log");
        fs::write(&log, "changed").unwrap();
        job(&root, ServerBackup::Restore(id)).unwrap();
        assert_eq!(list(&root).len(), 2);
        assert_eq!(fs::read_to_string(&log).unwrap(), "000004.log");
        assert!(!server.join("mods/new.jar").exists());
        for name in [
            "mods/mod.jar",
            "mods/pack.zip",
            "mods/settings.json",
            "auth.enc",
            "HytaleServer.jar",
        ] {
            assert_eq!(fs::read_to_string(server.join(name)).unwrap(), name);
        }
        let config: serde_json::Value = serde_json::from_slice(&fs::read(server.join("config.json")).unwrap()).unwrap();
        assert_eq!(config["Password"], "keep");
        assert_eq!(config["Other"], 10);
        assert_eq!(config["MOTD"], "original");
        job(&root, ServerBackup::Restore(list(&root)[0])).unwrap();
        assert_eq!(fs::read_to_string(log).unwrap(), "changed");
        job(&root, ServerBackup::Delete(id)).unwrap();
        assert!(!backup.exists());
        assert!(job(&root, ServerBackup::Restore(id)).is_err());
    }

    #[test]
    fn cancelled_and_damaged_snapshots_leave_live_data_alone() {
        let root = fixture();
        let action = ModalAction::default();
        action.request_cancel.cancel();
        assert!(run(&root, ServerBackup::Create, &action, &action.push_tracker("test".into())).is_err());
        assert!(list(&root).is_empty());
        job(&root, ServerBackup::Create).unwrap();
        let id = list(&root)[0];
        fs::write(root.join(BACKUPS).join(id.to_string()).join("mods/mod.jar"), "modified").unwrap();
        assert!(job(&root, ServerBackup::Restore(id)).is_err());
        assert_eq!(list(&root), vec![id]);
        assert_eq!(fs::read_to_string(root.join("game/Server/mods/mod.jar")).unwrap(), "mods/mod.jar");
        assert!(!interrupted(&root));
    }

    #[test]
    fn failed_config_save_reverses_world_and_mod_moves() {
        let root = fixture();
        let server = root.join("game/Server");
        let stage = root.join("stage");
        fs::create_dir_all(stage.join("universe")).unwrap();
        fs::create_dir_all(stage.join("mods")).unwrap();
        fs::write(stage.join("mods/mod.jar"), "replacement").unwrap();
        assert!(switch(&root, &server, &stage, || bail!("simulated save failure")).is_err());
        assert_eq!(fs::read_to_string(server.join("mods/mod.jar")).unwrap(), "mods/mod.jar");
        assert!(server.join("universe/worlds/default/db/CURRENT").is_file());
        assert!(!interrupted(&root));
    }

    #[cfg(unix)]
    #[test]
    fn refuses_links_and_sensitive_world_files() {
        let root = fixture();
        let server = root.join("game/Server");
        let secret = server.join("universe/credentials.json");
        fs::write(&secret, "private").unwrap();
        assert!(job(&root, ServerBackup::Create).is_err());
        fs::remove_file(secret).unwrap();
        std::os::unix::fs::symlink(server.join("auth.enc"), server.join("universe/test.json")).unwrap();
        assert!(job(&root, ServerBackup::Create).is_err());
        assert!(list(&root).is_empty());
    }
}
