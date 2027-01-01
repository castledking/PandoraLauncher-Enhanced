use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use schema::{
    content::{ContentInstallReason, ContentSource},
    loader::Loader,
};
use ustr::Ustr;

use crate::{
    instance::{ContentFolder, InstanceID, InstancePath},
    message::EmbeddedOrRaw,
    safe_path::SafePath,
};

#[derive(Debug, Clone)]
pub enum InstallTarget {
    Instance(InstanceID),
    /// A game folder Pandora has no instance of its own for, such as one of Horizon's.
    Folder(Arc<Path>),
    /// Only replace the Horizon archive selected before the download started.
    ReplacePack {
        home: Arc<Path>,
        expected: [u8; 20],
    },
    Library,
    NewInstance {
        loader_version: Option<Ustr>,
        name: Option<Arc<str>>,
        icon: Option<EmbeddedOrRaw>,
        group: Option<Arc<str>>,
    },
}

#[derive(Debug, Clone)]
pub struct ContentInstall {
    pub target: InstallTarget,
    pub loader: Loader,
    pub minecraft_version: Ustr,
    pub files: Arc<[ContentInstallFile]>,
}

#[derive(Debug, Clone)]
pub enum ContentInstallPath {
    InDotMinecraft(SafePath),
    InContentFolder {
        folder: Option<ContentFolder>,
        path: Option<SafePath>,
    },
}

impl ContentInstallPath {
    pub fn automatic() -> Self {
        Self::InContentFolder {
            folder: None,
            path: None,
        }
    }
}

impl From<InstancePath> for ContentInstallPath {
    fn from(value: InstancePath) -> Self {
        match value {
            InstancePath::InDotMinecraft(safe_path) => ContentInstallPath::InDotMinecraft(safe_path),
            InstancePath::InContentFolder { folder, path } => ContentInstallPath::InContentFolder {
                folder: Some(folder),
                path: Some(path),
            },
        }
    }
}

#[derive(Debug, Clone)]
pub struct ContentInstallFile {
    pub replace_old: Option<InstancePath>,
    pub path: ContentInstallPath,
    pub download: ContentDownload,
    pub content_source: ContentSource,
    pub reason: ContentInstallReason,
}

#[derive(Debug, Clone)]
pub enum ContentDownload {
    Modrinth {
        project_id: Arc<str>,
        version_id: Option<Arc<str>>,
        install_dependencies: bool,
        /// Only builds for these loaders, when a version is being picked. Set when the user chose a
        /// loader, so that, say, a datapack stays a datapack instead of the mod build the instance's
        /// own loader would have picked.
        only_loaders: Option<Arc<[schema::modrinth::ModrinthLoader]>>,
    },
    Curseforge {
        project_id: u32,
        install_dependencies: bool,
    },
    Url {
        url: Arc<str>,
        sha1: [u8; 20],
        size: usize,
    },
    File {
        path: PathBuf,
    },
}
