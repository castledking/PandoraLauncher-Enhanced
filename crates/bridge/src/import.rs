use std::{path::Path, sync::Arc};
use strum::EnumIter;

#[derive(Debug)]
pub struct ImportFromOtherLauncherJob {
    pub import_accounts: bool,
    pub root: Arc<Path>,
    pub paths: Vec<Arc<Path>>,
    pub server_paths: Vec<Arc<Path>>,
}

#[derive(Debug, Clone, Copy, enum_map::Enum, EnumIter)]
pub enum OtherLauncher {
    Prism,
    CurseForge,
    Modrinth,
    MultiMC,
    ATLauncher,
}

impl OtherLauncher {
    pub fn name(self) -> &'static str {
        match self {
            OtherLauncher::Prism => "Prism",
            OtherLauncher::CurseForge => "CurseForge",
            OtherLauncher::Modrinth => "Modrinth",
            OtherLauncher::MultiMC => "MultiMC",
            OtherLauncher::ATLauncher => "ATLauncher",
        }
    }

    pub fn default_path(&self, directories: &directories::BaseDirs) -> Arc<Path> {
        // A launcher installed as its own Flatpak keeps its data in that app's sandbox
        // (`~/.var/app/<app-id>/...` on the host), which the usual data dir never sees. The
        // Flatpak build grants read-only access to those folders; prefer one when it holds
        // launcher files.
        if let Some(path) = self.flatpak_sibling_path(directories) {
            return path;
        }

        let data_dir = directories.data_dir();
        let document_dir = directories.home_dir().join("Documents");
        match self {
            OtherLauncher::Prism => data_dir.join("PrismLauncher").into(),
            OtherLauncher::CurseForge => document_dir.join("curseforge").join("minecraft").into(),
            OtherLauncher::Modrinth => data_dir.join("ModrinthApp").into(),
            OtherLauncher::MultiMC => data_dir.join("multimc").into(),
            OtherLauncher::ATLauncher => data_dir.join("atlauncher").into(),
        }
    }

    /// Where this launcher's data sits when it is installed as a Flatpak of its own, relative to
    /// the home directory. ATLauncher's Flatpak runs with that folder as its working directory,
    /// so its `configs/` and `instances/` sit directly inside it.
    fn flatpak_sibling_relative_path(self) -> Option<&'static str> {
        match self {
            OtherLauncher::Prism => Some(".var/app/org.prismlauncher.PrismLauncher/data/PrismLauncher"),
            OtherLauncher::Modrinth => Some(".var/app/com.modrinth.ModrinthApp/data/ModrinthApp"),
            OtherLauncher::ATLauncher => Some(".var/app/com.atlauncher.ATLauncher/data"),
            OtherLauncher::CurseForge | OtherLauncher::MultiMC => None,
        }
    }

    fn flatpak_sibling_path(&self, directories: &directories::BaseDirs) -> Option<Arc<Path>> {
        let relative = self.flatpak_sibling_relative_path()?;
        let path = directories.home_dir().join(relative);

        // Only prefer the sibling folder when it actually holds launcher files, so an unused
        // Flatpak install doesn't shadow a native one.
        let detected = match self {
            OtherLauncher::ATLauncher => has_atlauncher_files(&path),
            OtherLauncher::Prism => path.join("prismlauncher.cfg").is_file(),
            OtherLauncher::Modrinth => path.is_dir(),
            OtherLauncher::CurseForge | OtherLauncher::MultiMC => false,
        };

        detected.then(|| path.into())
    }
}

/// Whether `path` looks like an ATLauncher data folder: its config file, or at least one
/// instance or server. The content checks cover installs whose config can't be reached (the Flatpak's
/// `configs` is a symlink out of its data folder).
fn has_atlauncher_files(path: &Path) -> bool {
    if path.join("configs/ATLauncher.json").is_file() {
        return true;
    }
    [("instances", "instance.json"), ("servers", "server.json")]
        .iter()
        .any(|(folder, marker)| {
            std::fs::read_dir(path.join(folder)).is_ok_and(|mut entries| {
                entries.any(|entry| entry.is_ok_and(|entry| entry.path().join(marker).is_file()))
            })
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flatpak_sibling_paths_match_each_launchers_app_id() {
        assert_eq!(
            OtherLauncher::ATLauncher.flatpak_sibling_relative_path(),
            Some(".var/app/com.atlauncher.ATLauncher/data")
        );
        assert_eq!(
            OtherLauncher::Prism.flatpak_sibling_relative_path(),
            Some(".var/app/org.prismlauncher.PrismLauncher/data/PrismLauncher")
        );
        assert_eq!(
            OtherLauncher::Modrinth.flatpak_sibling_relative_path(),
            Some(".var/app/com.modrinth.ModrinthApp/data/ModrinthApp")
        );
        assert_eq!(OtherLauncher::CurseForge.flatpak_sibling_relative_path(), None);
        assert_eq!(OtherLauncher::MultiMC.flatpak_sibling_relative_path(), None);
    }

    #[test]
    fn atlauncher_detection_accepts_instances_without_config() {
        let root = std::env::temp_dir().join(format!("pandora-import-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("instances/pack")).unwrap();
        assert!(!has_atlauncher_files(&root));

        std::fs::write(root.join("instances/pack/instance.json"), "{}").unwrap();
        assert!(has_atlauncher_files(&root));

        let _ = std::fs::remove_dir_all(&root);
    }
}
