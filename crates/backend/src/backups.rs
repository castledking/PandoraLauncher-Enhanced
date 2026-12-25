//! Copies of the launcher's own settings and lists, in case one of them gets lost or damaged.
//!
//! Worlds and mods aren't in there, only what the launcher keeps about them. Neither is anything
//! that signs in to an account.

use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
};

use sha1::{Digest, Sha1};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

use crate::directories::LauncherDirectories;

const KEPT: usize = 14;
const PREFIX: &str = "backup-";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackupReason {
    /// The launcher started. At most one a day, and none if nothing changed.
    Startup,
    Asked,
}

/// Writes a backup, and deletes the oldest ones if there are too many. Returns the new backup, or
/// `None` if there was no need for one.
pub fn back_up(directories: &LauncherDirectories, reason: BackupReason) -> std::io::Result<Option<PathBuf>> {
    let now = chrono::Local::now();
    let today = format!("{PREFIX}{}", now.format("%Y-%m-%d"));
    let folder = &directories.backups_dir;
    std::fs::create_dir_all(folder)?;

    let existing = existing_backups(folder);
    let latest = existing.last();
    let made_today = latest.is_some_and(|latest| file_name(latest).starts_with(&today));
    if reason == BackupReason::Startup && made_today {
        return Ok(None);
    }

    let files = files_to_back_up(directories);
    let digest = digest(&files);
    if reason == BackupReason::Startup && latest.is_some_and(|latest| read_digest(latest).as_deref() == Some(&digest)) {
        return Ok(None);
    }

    let mut zip = ZipWriter::new(std::io::Cursor::new(Vec::new()));
    zip.set_comment(digest)?;
    for (name, contents) in &files {
        zip.start_file(name.as_str(), SimpleFileOptions::default())?;
        zip.write_all(contents)?;
    }
    let zip = zip.finish()?.into_inner();

    let path = folder.join(format!("{today}_{}.zip", now.format("%H-%M-%S")));
    crate::fs::write_safe(&path, &zip)?;

    let mut kept = existing_backups(folder);
    let extra = kept.len().saturating_sub(KEPT);
    for old in kept.drain(..extra) {
        _ = std::fs::remove_file(old);
    }
    Ok(Some(path))
}

/// Oldest first, which is the order of their names. Only ones the launcher made.
fn existing_backups(folder: &Path) -> Vec<PathBuf> {
    let mut backups = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            let name = file_name(path);
            name.strip_prefix(PREFIX)
                .and_then(|name| name.strip_suffix(".zip"))
                .is_some_and(|date| chrono::NaiveDateTime::parse_from_str(date, "%Y-%m-%d_%H-%M-%S").is_ok())
        })
        .collect::<Vec<_>>();
    backups.sort();
    backups
}

fn file_name(path: &Path) -> &str {
    path.file_name().and_then(|name| name.to_str()).unwrap_or_default()
}

/// Every file to back up, by its path inside the launcher's folder.
fn files_to_back_up(directories: &LauncherDirectories) -> Vec<(String, Vec<u8>)> {
    let root = &directories.root_launcher_dir;
    let mut paths = vec![
        directories.config_json.to_path_buf(),
        directories.accounts_json.to_path_buf(),
        root.join("interface.json"),
        directories.content_meta_dir.join("project_tags.json"),
    ];
    paths.extend(children(&root.join("themes")).filter(|path| path.extension().is_some_and(|kind| kind == "json")));
    for folder in [&directories.instances_dir, &directories.servers_dir] {
        paths.extend(
            children(folder).flat_map(|instance| [instance.join("info_v1.json"), instance.join("stats_v1.json")]),
        );
    }

    let mut files = paths
        .into_iter()
        .filter_map(|path| {
            let name = path.strip_prefix(root).ok()?;
            let name = name.iter().map(|part| part.to_string_lossy()).collect::<Vec<_>>().join("/");
            Some((name, std::fs::read(&path).ok()?))
        })
        .collect::<Vec<_>>();
    files.sort();
    files
}

fn children(folder: &Path) -> impl Iterator<Item = PathBuf> {
    std::fs::read_dir(folder).into_iter().flatten().flatten().map(|entry| entry.path())
}

/// Kept in the backup, to tell whether the next one would be any different.
fn digest(files: &[(String, Vec<u8>)]) -> String {
    let mut hasher = Sha1::new();
    for (name, contents) in files {
        hasher.update((name.len() as u64).to_le_bytes());
        hasher.update(name);
        hasher.update((contents.len() as u64).to_le_bytes());
        hasher.update(contents);
    }
    hex::encode(hasher.finalize())
}

fn read_digest(backup: &Path) -> Option<String> {
    let mut bytes = Vec::new();
    std::fs::File::open(backup).ok()?.read_to_end(&mut bytes).ok()?;
    let zip = ZipArchive::new(std::io::Cursor::new(bytes)).ok()?;
    String::from_utf8(zip.comment().to_vec()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Launcher(PathBuf, LauncherDirectories);

    impl Launcher {
        fn new(name: &str) -> Self {
            let root = std::env::temp_dir().join(format!("pandora-backups-{}-{name}", std::process::id()));
            _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(root.join("instances/Pack/.minecraft/saves/World")).unwrap();
            std::fs::write(root.join("config.json"), "{}").unwrap();
            std::fs::write(root.join("credentials"), "a token").unwrap();
            std::fs::write(root.join("instances/Pack/info_v1.json"), "pack").unwrap();
            std::fs::write(root.join("instances/Pack/.minecraft/saves/World/level.dat"), "world").unwrap();
            let directories = LauncherDirectories::new(root.clone().into());
            Self(root, directories)
        }

        fn backups(&self) -> Vec<PathBuf> {
            existing_backups(&self.1.backups_dir)
        }
    }

    impl Drop for Launcher {
        fn drop(&mut self) {
            _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn backs_up_the_launchers_own_files_and_nothing_else() {
        let launcher = Launcher::new("contents");

        let backup = back_up(&launcher.1, BackupReason::Asked).unwrap().unwrap();

        let zip = ZipArchive::new(std::fs::File::open(backup).unwrap()).unwrap();
        let mut names = zip.file_names().collect::<Vec<_>>();
        names.sort();
        assert_eq!(names, ["config.json", "instances/Pack/info_v1.json"]);
    }

    #[test]
    fn starting_twice_a_day_makes_one_backup() {
        let launcher = Launcher::new("daily");

        assert!(back_up(&launcher.1, BackupReason::Startup).unwrap().is_some());
        std::fs::write(launcher.0.join("config.json"), "changed").unwrap();
        assert!(back_up(&launcher.1, BackupReason::Startup).unwrap().is_none());
        assert_eq!(launcher.backups().len(), 1);
    }

    #[test]
    fn a_later_start_only_backs_up_what_changed() {
        let launcher = Launcher::new("unchanged");
        let first = back_up(&launcher.1, BackupReason::Startup).unwrap().unwrap();
        std::fs::rename(&first, launcher.1.backups_dir.join("backup-2020-01-01_10-00-00.zip")).unwrap();

        assert!(back_up(&launcher.1, BackupReason::Startup).unwrap().is_none());
        std::fs::write(launcher.0.join("config.json"), "changed").unwrap();
        assert!(back_up(&launcher.1, BackupReason::Startup).unwrap().is_some());
        assert_eq!(launcher.backups().len(), 2);
    }

    #[test]
    fn deletes_its_own_oldest_backups_and_leaves_other_files() {
        let launcher = Launcher::new("prune");
        let folder = &launcher.1.backups_dir;
        std::fs::create_dir_all(folder).unwrap();
        for day in 1..=20 {
            std::fs::write(folder.join(format!("backup-2020-01-{day:02}_10-00-00.zip")), "old").unwrap();
        }
        std::fs::write(folder.join("backup-important.zip"), "the user's own").unwrap();

        back_up(&launcher.1, BackupReason::Asked).unwrap().unwrap();

        let left = launcher.backups();
        assert_eq!(left.len(), KEPT);
        assert_eq!(file_name(&left[0]), "backup-2020-01-08_10-00-00.zip");
        assert!(folder.join("backup-important.zip").exists());
    }
}
