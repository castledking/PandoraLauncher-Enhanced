//! What the frontend knows about Hytale dedicated servers. They have their own records and IDs,
//! apart from Minecraft instances, so nothing that handles an [`crate::instance::InstanceID`]
//! ever reaches one.

use std::{
    net::IpAddr,
    path::{Path, PathBuf},
    sync::Arc,
};

use schema::{
    hytale::HytaleServerConfiguration,
    instance::{InstanceJvmBinaryConfiguration, InstanceJvmFlagsConfiguration, InstanceMemoryConfiguration},
};

use crate::{instance::InstanceStatus, message::EmbeddedOrRaw};

/// Official downloader builds are currently available for these targets.
pub const DOWNLOADER_SUPPORTED: bool =
    cfg!(all(target_arch = "x86_64", any(target_os = "linux", target_os = "windows")));

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Patchline {
    Release,
    PreRelease,
}

impl Patchline {
    pub fn name(self) -> &'static str {
        match self {
            Self::Release => "release",
            Self::PreRelease => "pre-release",
        }
    }
}

/// The game as the official launcher installed it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HytaleInstall {
    pub folder: PathBuf,
    pub channel: Patchline,
    pub version: Option<Arc<str>>,
}

/// Snapshot IDs are local timestamps in milliseconds, never paths supplied by the UI.
#[derive(Debug, Clone, Copy)]
pub enum ServerBackup {
    Create,
    Restore(u64),
    Delete(u64),
}

/// Paths are resolved by the backend. The UI cannot supply a downloader executable.
#[derive(Debug, Clone)]
pub enum ServerPackage {
    Install {
        name: Arc<str>,
        channel: Patchline,
    },
    Update {
        id: HytaleServerId,
        channel: Patchline,
    },
    Restore {
        id: HytaleServerId,
    },
}

/// A sign-in the server is waiting for: the short-lived code, and the page to enter it on. The
/// code is kept out of Debug output, server records and console history.
#[derive(Clone, PartialEq, Eq)]
pub struct HytaleDeviceCode {
    pub code: Arc<str>,
    /// One of Hytale's own account pages, never an arbitrary link from server output.
    pub page: Arc<str>,
}

impl std::fmt::Debug for HytaleDeviceCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HytaleDeviceCode")
            .field("code", &"[private]")
            .field("page", &self.page)
            .finish()
    }
}

/// The public details Pandora edits in a Hytale server's own `config.json`: what players see in
/// the server list. The rest of that file, its password included, never leaves the backend.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HytaleServerProperties {
    pub server_name: Arc<str>,
    pub motd: Arc<str>,
    pub max_players: i32,
}

/// Which `config.json` some properties were read from: a digest of its exact contents, or `None`
/// when the server didn't have one yet. A save based on a file that has since changed is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HytaleConfigRevision(pub Option<[u8; 20]>);

/// A server's properties as its `config.json` has them, with the server's own defaults for the
/// ones it leaves out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HytaleServerPropertiesFile {
    pub properties: HytaleServerProperties,
    pub revision: HytaleConfigRevision,
}

/// Changes to some of a server's properties. A field left `None` stays as the file has it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HytalePropertiesPatch {
    pub server_name: Option<Arc<str>>,
    pub motd: Option<Arc<str>>,
    pub max_players: Option<i32>,
}

impl HytalePropertiesPatch {
    /// What changed from `from` to `to`.
    pub fn between(from: &HytaleServerProperties, to: &HytaleServerProperties) -> Self {
        Self {
            server_name: (from.server_name != to.server_name).then(|| to.server_name.clone()),
            motd: (from.motd != to.motd).then(|| to.motd.clone()),
            max_players: (from.max_players != to.max_players).then_some(to.max_players),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.server_name.is_none() && self.motd.is_none() && self.max_players.is_none()
    }
}

/// What a package in a server's `mods` folder adds to the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HytaleModKind {
    /// Server code, from a `.jar`.
    Plugin,
    /// Server code that brings its own assets too.
    PluginWithAssets,
    /// Assets only, from a `.zip` or a folder.
    AssetPack,
}

/// Something the server will complain about when it starts, found the way it checks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HytaleModProblem {
    /// Its `manifest.json` is missing or can't be read, so the server skips it.
    Unreadable(Arc<str>),
    /// Another package has the same ID. The server won't start with both.
    Duplicate,
    /// Made for other server versions. The server warns about it but loads it.
    ServerVersion { wanted: Arc<str> },
    /// Doesn't say which server version it's for. The server warns about it but loads it.
    NoServerVersion,
    /// Needs a mod that isn't installed or is turned off. The server skips it.
    MissingDependency { id: Arc<str> },
    /// Needs another version of a mod that's installed. The server skips it.
    DependencyVersion {
        id: Arc<str>,
        wanted: Arc<str>,
        installed: Arc<str>,
    },
}

/// A plugin or asset pack in a server's `mods` folder, as its `manifest.json` describes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HytaleMod {
    /// Its name in the `mods` folder, which is how the frontend refers to it.
    pub file_name: Arc<str>,
    /// An unpacked asset pack, which Pandora leaves to the user to remove.
    pub folder: bool,
    pub kind: HytaleModKind,
    /// `Group:Name`, which the server turns mods on and off by. `None` when the manifest can't be
    /// read.
    pub id: Option<Arc<str>>,
    /// The manifest's name, or the file name when it has none.
    pub name: Arc<str>,
    pub version: Option<Arc<str>>,
    pub description: Option<Arc<str>>,
    pub authors: Arc<[Arc<str>]>,
    /// Whether the server loads it, from its `config.json` and the mod's own default.
    pub enabled: bool,
    pub problems: Arc<[HytaleModProblem]>,
    /// The project it came from, when Pandora installed it or an update check recognised it.
    pub origin: Option<HytaleModOrigin>,
}

/// The plugins and asset packs a server has.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HytaleModList {
    pub mods: Arc<[HytaleMod]>,
    /// The version mods are checked against, from the server's own files.
    pub server_version: Option<Arc<str>>,
    /// Why mods can't be turned on or off right now, when they can't.
    pub switches_error: Option<Arc<str>>,
}

/// A change to a stopped server's mods. Mods are named by their file in the `mods` folder.
#[derive(Debug, Clone)]
pub enum HytaleModChange {
    /// Turns a mod on or off in the server's `config.json`, for every world.
    SetEnabled {
        file_name: Arc<str>,
        enabled: bool,
    },
    /// Copies `.jar` and `.zip` packages into the `mods` folder, all of them or none.
    Add {
        paths: Arc<[PathBuf]>,
    },
    /// Deletes a `.jar` or `.zip` package. Its data folder stays.
    Remove { file_name: Arc<str> },
    /// Downloads the file of a project that best suits the server's version and adds it as `Add`
    /// does.
    Install {
        source: HytaleContentSource,
        project_id: Arc<str>,
    },
    /// Replaces installed packages with the newer files an update check found.
    Update {
        updates: Arc<[HytaleModUpdate]>,
    },
}

/// A site Hytale mods can be installed from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HytaleContentSource {
    #[default]
    Curseforge,
    Modtale,
}

impl HytaleContentSource {
    pub fn name(self) -> &'static str {
        match self {
            Self::Curseforge => "CurseForge",
            Self::Modtale => "Modtale",
        }
    }

    /// The kinds of mods the site can be searched for.
    pub fn kinds(self) -> &'static [HytaleContentKind] {
        match self {
            Self::Curseforge => &[HytaleContentKind::Mods],
            Self::Modtale => &[
                HytaleContentKind::Mods,
                HytaleContentKind::DataPacks,
                HytaleContentKind::ArtPacks,
            ],
        }
    }
}

/// What to search for. Every kind goes in a server's `mods` folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum HytaleContentKind {
    /// CurseForge's mods, plugins and asset packs both, or Modtale's plugins.
    #[default]
    Mods,
    /// Modtale's data packs, which are asset packs.
    DataPacks,
    /// Modtale's art packs, which are asset packs too.
    ArtPacks,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum HytaleContentSort {
    /// CurseForge has no relevance order, so it sorts by popularity.
    #[default]
    Relevance,
    Downloads,
    Updated,
    Newest,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct HytaleContentQuery {
    pub source: HytaleContentSource,
    pub search: Arc<str>,
    pub kind: HytaleContentKind,
    pub sort: HytaleContentSort,
    /// Which page of results, counted from 0.
    pub page: u32,
}

/// A project found on CurseForge or Modtale.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HytaleContentHit {
    pub source: HytaleContentSource,
    /// CurseForge's project number or Modtale's UUID, as text.
    pub project_id: Arc<str>,
    pub title: Arc<str>,
    pub summary: Arc<str>,
    pub authors: Arc<str>,
    pub icon_url: Option<Arc<str>>,
    pub downloads: u64,
    /// The project's page on the site.
    pub page_url: Arc<str>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HytaleContentResults {
    pub hits: Arc<[HytaleContentHit]>,
    /// How many projects match in all.
    pub total: u64,
    /// How many hits a full page has.
    pub page_size: u32,
}

/// The project a mod's file came from, as Pandora recorded when it installed the file or as
/// CurseForge recognised it by fingerprint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HytaleModOrigin {
    pub source: HytaleContentSource,
    pub project_id: Arc<str>,
}

/// A newer file for an installed mod.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HytaleModUpdate {
    /// The installed package it replaces.
    pub file_name: Arc<str>,
    pub source: HytaleContentSource,
    pub project_id: Arc<str>,
    /// CurseForge's file number or Modtale's version number, which the backend downloads it by.
    pub file_id: Arc<str>,
    /// The new version, or the new file's name when the site gives no version, to show.
    pub label: Arc<str>,
}

/// Identifies a Hytale server for as long as the launcher runs. Not saved anywhere.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct HytaleServerId(pub u32);

#[derive(Debug, Clone)]
pub struct HytaleServerSummary {
    pub id: HytaleServerId,
    /// The server's folder name under `games/hytale/servers`.
    pub name: Arc<str>,
    pub icon: Option<EmbeddedOrRaw>,
    /// The server's folder, holding its record and its files.
    pub root_path: Arc<Path>,
    /// The server's working directory, where it keeps its configuration, saves and logs.
    pub server_dir: Arc<Path>,
    pub status: InstanceStatus,
    pub updating: bool,
    pub channel: Option<Patchline>,
    pub can_restore: bool,
    pub backups: Vec<u64>,
    /// A crash retry is cancellable until the next launch starts. Never persisted.
    pub retry_at: Option<std::time::Instant>,
    pub device_code: Option<HytaleDeviceCode>,
    pub configuration: HytaleServerConfiguration,
    /// Whether the official server files are in place. False when they were removed or moved,
    /// which the server can't start without.
    pub files_present: bool,
    /// The server's version, as its jar gives it.
    pub version: Option<Arc<str>>,
}

/// What a Hytale server's settings dialog saves. The rest of its record, like where its files came
/// from, stays as it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HytaleServerSettings {
    /// The server's folder name. Changing it renames the folder, which needs the server stopped.
    pub name: Arc<str>,
    pub memory: Option<InstanceMemoryConfiguration>,
    pub jvm_flags: Option<InstanceJvmFlagsConfiguration>,
    pub jvm_binary: Option<InstanceJvmBinaryConfiguration>,
    pub use_aot_cache: bool,
    pub auto_restart: bool,
    pub port: Option<u16>,
    pub bind_address: Option<IpAddr>,
}

impl HytaleServerSettings {
    pub fn of(name: Arc<str>, configuration: &HytaleServerConfiguration) -> Self {
        Self {
            name,
            memory: configuration.memory,
            jvm_flags: configuration.jvm_flags.clone(),
            jvm_binary: configuration.jvm_binary.clone(),
            use_aot_cache: configuration.use_aot_cache,
            auto_restart: configuration.auto_restart,
            port: configuration.port,
            bind_address: configuration.bind_address,
        }
    }

    /// `configuration` with these settings in place of its own.
    pub fn applied_to(&self, configuration: &HytaleServerConfiguration) -> HytaleServerConfiguration {
        HytaleServerConfiguration {
            memory: self.memory,
            jvm_flags: self.jvm_flags.clone(),
            jvm_binary: self.jvm_binary.clone(),
            use_aot_cache: self.use_aot_cache,
            auto_restart: self.auto_restart,
            port: self.port,
            bind_address: self.bind_address,
            ..configuration.clone()
        }
    }
}
