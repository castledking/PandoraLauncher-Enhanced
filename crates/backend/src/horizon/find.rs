//! Where the official launcher is, when nobody has said.
use std::path::{Path, PathBuf};

const EXECUTABLE: &str = if cfg!(windows) {
    "horizon-launcher.exe"
} else {
    "horizon-launcher"
};

pub fn launcher(chosen: Option<PathBuf>) -> Result<PathBuf, String> {
    let usable = |path: &PathBuf| path.is_absolute() && path.is_file();
    if let Some(chosen) = chosen {
        return Some(chosen)
            .filter(usable)
            .ok_or_else(|| "The Horizon launcher isn’t where it was. Choose it again, or install it.".into());
    }
    command::get_command_path(EXECUTABLE)
        .map(|path| path.to_path_buf())
        .into_iter()
        .chain(usual_places())
        .find(usable)
        .ok_or_else(|| "The Horizon launcher isn’t installed, or Pandora can’t find it.".into())
}

/// Where its installer and its own menu entry put it.
fn usual_places() -> Vec<PathBuf> {
    let Some(dirs) = directories::BaseDirs::new() else {
        return Vec::new();
    };
    let mut places = vec![dirs.home_dir().join(".local/bin").join(EXECUTABLE)];
    if cfg!(windows) {
        places.push(dirs.data_local_dir().join("Programs/Horizon Launcher").join(EXECUTABLE));
    } else if cfg!(target_os = "macos") {
        for root in [Path::new("/"), dirs.home_dir()] {
            for app in ["Horizon.app", "Horizon Launcher.app"] {
                places.push(root.join("Applications").join(app).join("Contents/MacOS").join(EXECUTABLE));
            }
        }
    } else {
        // Horizon adds itself to the applications menu wherever it was unpacked
        let entry = dirs.data_dir().join("applications/horizon-launcher.desktop");
        places.extend(std::fs::read_to_string(entry).ok().and_then(|entry| desktop_program(&entry)));
    }
    places
}

/// The program a desktop entry starts.
fn desktop_program(entry: &str) -> Option<PathBuf> {
    let main = entry.split_once("[Desktop Entry]")?.1;
    let main = main.split("\n[").next()?;
    let exec = main.lines().find_map(|line| line.trim().strip_prefix("Exec="))?;
    let program = shell_words::split(exec).ok()?.into_iter().next()?;
    // Other apps' entries and wrappers around it aren't the launcher
    Some(PathBuf::from(program)).filter(|path| path.file_name().is_some_and(|name| name == EXECUTABLE))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn finds_the_launcher_its_menu_entry_starts() {
        let entry = "[Desktop Entry]\nName=Horizon\nExec=\"/home/me/My Games/horizon-launcher\" %u\nTryExec=/x\n";
        assert_eq!(desktop_program(entry), Some("/home/me/My Games/horizon-launcher".into()));
        let action = "[Desktop Entry]\nName=Horizon\n\n[Desktop Action New]\nExec=/tmp/horizon-launcher\n";
        assert_eq!(desktop_program(action), None);
        assert_eq!(desktop_program("[Desktop Entry]\nExec=sh -c horizon-launcher\n"), None);
        assert_eq!(desktop_program(""), None);
    }

    #[test]
    fn a_chosen_launcher_isnt_swapped_for_another() {
        assert!(launcher(Some("horizon-launcher".into())).is_err());
        assert!(launcher(Some(std::env::temp_dir().join("no such folder/horizon-launcher"))).is_err());
    }
}
