//! Only the official runtime files rotate. The working directory (including auth.enc,
//! config, saves, mods and logs) stays in place even when undoing an update.
use std::{
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use bridge::{
    hytale::Patchline,
    modal_action::{ModalAction, ProgressTracker},
};
use schema::hytale::{GAME_DIR, HytaleServerFiles};
use zip::ZipArchive;

const CHANNEL: &str = ".pandora-channel";
const PREVIOUS: &str = ".pandora-previous";
const SWITCHING: &str = ".pandora-switching";
const PARTS: [&str; 5] = [
    "Assets.zip",
    "Server/HytaleServer.jar",
    "Server/HytaleServer.aot",
    "Server/Licenses",
    CHANNEL,
];

pub(super) fn channel(root: &Path) -> Option<Patchline> {
    match fs::read_to_string(root.join(GAME_DIR).join(CHANNEL)).ok()?.as_str() {
        "release" => Some(Patchline::Release),
        "pre-release" => Some(Patchline::PreRelease),
        _ => None,
    }
}

pub(super) fn can_restore(root: &Path) -> bool {
    let previous = root.join(PREVIOUS);
    previous.join(".complete").is_file() && HytaleServerFiles::find(&previous).is_some()
}

pub(super) fn interrupted(root: &Path) -> bool {
    root.join(SWITCHING).symlink_metadata().is_ok()
}

pub(super) fn check_target(root: &Path) -> Result<()> {
    ensure!(
        !interrupted(root),
        "An interrupted package change needs recovery. Check .pandora-switching before starting."
    );
    for dir in [root.to_owned(), root.join(GAME_DIR), root.join("game/Server")] {
        ensure!(dir.symlink_metadata()?.is_dir(), "Server folders must be local directories");
    }
    for base in ["game", "game/Server"] {
        ensure!(
            !root.join(base).join("updater/staging/Server/HytaleServer.jar").try_exists()?,
            "The server has its own staged update. Resolve it before changing packages in Pandora."
        );
    }
    let previous = root.join(PREVIOUS);
    if previous.try_exists()? {
        ensure!(
            previous.symlink_metadata()?.is_dir()
                && previous.join("Server").symlink_metadata()?.is_dir()
                && can_restore(root),
            "The previous package is incomplete. Check .pandora-previous first."
        );
    }
    Ok(())
}

fn validate(game: &Path) -> Result<()> {
    let files = HytaleServerFiles::find(game).context("Missing Server/HytaleServer.jar or Assets.zip")?;
    ensure!(files.server_dir == game.join("Server"), "Unexpected Hytale package layout");
    let jar = ZipArchive::new(File::open(files.server_dir.join("HytaleServer.jar"))?).context("Invalid server jar")?;
    ensure!(jar.index_for_name("META-INF/MANIFEST.MF").is_some(), "Server jar has no manifest");
    let assets = ZipArchive::new(File::open(files.assets)?).context("Invalid Assets.zip")?;
    ensure!(!assets.is_empty(), "Assets.zip is empty");
    Ok(())
}

/// Extract our allowlist into a fresh directory. Never extract launch scripts or mutable files.
pub(super) fn extract(stage: &Path, channel: Patchline, action: &ModalAction, tracker: &ProgressTracker) -> Result<()> {
    let game = stage.join(GAME_DIR);
    fs::create_dir(&game)?;
    let input = File::open(stage.join("game.zip")).context("Downloader did not produce game.zip")?;
    let mut zip = ZipArchive::new(input).context("Invalid Hytale download")?;
    let mut buffer = vec![0; 256 * 1024];
    let mut remaining = 32u64 << 30;
    tracker.set_total(zip.len());
    for i in 0..zip.len() {
        ensure!(!action.has_requested_cancel(), "Cancelled");
        let mut entry = zip.by_index(i)?;
        let name = entry.name();
        ensure!(
            entry.enclosed_name().is_some()
                && !entry.is_symlink()
                && !name.contains(['\\', ':'])
                && !name.split('/').any(|p| p == ".."),
            "Unsafe archive entry"
        );
        if entry.is_dir() || !(PARTS[..3].contains(&name) || name.starts_with("Server/Licenses/")) {
            continue;
        }
        ensure!(
            name.split('/').all(|part| sanitize_filename::is_sanitized_with_options(
                part,
                sanitize_filename::OptionsForCheck {
                    windows: true,
                    ..Default::default()
                }
            )),
            "Invalid package filename"
        );
        let path = game.join(name);
        fs::create_dir_all(path.parent().unwrap())?;
        let mut output = File::create_new(path)?;
        let mut written = 0;
        loop {
            ensure!(!action.has_requested_cancel(), "Cancelled");
            let n = entry.read(&mut buffer)?;
            if n == 0 {
                break;
            }
            remaining = remaining.checked_sub(n as u64).context("Server package exceeds 32 GiB")?;
            output.write_all(&buffer[..n])?;
            written += n as u64;
        }
        ensure!(written == entry.size(), "Incomplete package entry");
        tracker.set_count(i + 1);
    }
    validate(&game)?;
    fs::write(game.join(CHANNEL), channel.name())?;
    Ok(())
}

/// The switching folder is also a launch interlock if power is lost between renames.
/// Keep an undo list and reverse every completed move on an ordinary filesystem error.
pub(super) fn replace(root: &Path, stage: &Path, restore: bool) -> Result<()> {
    check_target(root)?;
    let live = root.join(GAME_DIR);
    let previous = root.join(PREVIOUS);
    let incoming = if restore {
        previous.clone()
    } else {
        stage.join(GAME_DIR)
    };
    let backup = root.join(SWITCHING);
    ensure!(HytaleServerFiles::find(&live).is_some(), "The installed package is incomplete");
    validate(&incoming)?;
    for dir in [&live, &incoming] {
        for part in PARTS {
            let path = dir.join(part);
            if let Ok(meta) = path.symlink_metadata() {
                ensure!(
                    if part == "Server/Licenses" {
                        meta.is_dir()
                    } else {
                        meta.is_file()
                    },
                    "Unexpected file type for {part}"
                );
            }
        }
    }
    fs::create_dir(&backup)?;
    let mut moves = Vec::<(PathBuf, PathBuf)>::new();
    let mut move_file = |from: PathBuf, to: PathBuf| -> Result<()> {
        fs::rename(&from, &to).with_context(|| format!("Cannot move {}", from.display()))?;
        moves.push((from, to));
        Ok(())
    };
    let install = (|| -> Result<()> {
        fs::create_dir(backup.join("Server"))?;
        for part in PARTS {
            if live.join(part).try_exists()? {
                move_file(live.join(part), backup.join(part))?;
            }
            if incoming.join(part).try_exists()? {
                move_file(incoming.join(part), live.join(part))?;
            }
        }
        fs::write(backup.join(".complete"), b"")?;
        if previous.try_exists()? {
            move_file(previous.clone(), stage.join("obsolete"))?;
        }
        move_file(backup.clone(), previous)?;
        Ok(())
    })();
    if let Err(error) = install {
        for (from, to) in moves.into_iter().rev() {
            fs::rename(to, from).context("Rollback interrupted. Inspect .pandora-switching before proceeding")?;
        }
        fs::remove_dir_all(backup)?;
        return Err(error);
    }
    Ok(())
}
