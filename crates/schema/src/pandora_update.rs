use std::{collections::HashMap, path::PathBuf, sync::Arc};

use serde::Deserialize;

/// The Flatpak attached to each release. Flatpak installs can't replace themselves, so their
/// update prompt points here instead of installing anything.
pub const FLATPAK_BUNDLE: &str = "PandoraLauncher-Linux-x86_64.flatpak";

#[derive(Debug, Clone)]
pub enum UpdateInstallType {
    AppImage(PathBuf),
    Executable,
    App(PathBuf),
    /// Updated by installing the new release's [`FLATPAK_BUNDLE`], which the launcher only offers
    /// to download.
    Flatpak,
}

impl UpdateInstallType {
    pub fn key(&self) -> &'static str {
        match self {
            UpdateInstallType::AppImage(..) => "appimage",
            UpdateInstallType::Executable => "executable",
            UpdateInstallType::App(..) => "app",
            UpdateInstallType::Flatpak => "flatpak",
        }
    }
}

#[derive(Debug, Clone)]
pub struct UpdatePrompt {
    pub old_version: Arc<str>,
    pub new_version: Arc<str>,
    pub install_type: UpdateInstallType,
    pub exe: UpdateManifestExe,
}

/// What changed in one release, as written in its GitHub release.
#[derive(Debug, Clone)]
pub struct ReleaseNotes {
    pub version: Arc<str>,
    pub title: Arc<str>,
    /// The day it was released, as `YYYY-MM-DD`.
    pub published: Option<Arc<str>>,
    /// The release's page on GitHub.
    pub url: Arc<str>,
    /// Markdown.
    pub body: Arc<str>,
}

#[derive(Deserialize, Debug, Clone)]
pub struct UpdateManifest {
    pub version: Arc<str>,
    pub downloads: UpdateManifestArchs,
}

#[derive(Deserialize, Debug, Clone)]
pub struct UpdateManifestArchs {
    #[serde(flatten)]
    pub archs: HashMap<Arc<str>, UpdateManifestExes>,
}

#[derive(Deserialize, Debug, Clone)]
pub struct UpdateManifestExes {
    #[serde(flatten)]
    pub exes: HashMap<Arc<str>, UpdateManifestExe>,
}

#[derive(Deserialize, Debug, Clone)]
pub struct UpdateManifestExe {
    pub download: Arc<str>,
    pub size: usize,
    pub sha1: Arc<str>,
    pub sig: Arc<str>,
}
