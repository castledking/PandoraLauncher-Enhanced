//! What the frontend knows about Hytale dedicated servers. They have their own records and IDs,
//! apart from Minecraft instances, so nothing that handles an [`crate::instance::InstanceID`]
//! ever reaches one.

use std::{net::IpAddr, path::Path, sync::Arc};

use schema::{
    hytale::HytaleServerConfiguration,
    instance::{InstanceJvmBinaryConfiguration, InstanceJvmFlagsConfiguration, InstanceMemoryConfiguration},
};

use crate::instance::InstanceStatus;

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

/// Identifies a Hytale server for as long as the launcher runs. Not saved anywhere.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct HytaleServerId(pub u32);

#[derive(Debug, Clone)]
pub struct HytaleServerSummary {
    pub id: HytaleServerId,
    /// The server's folder name under `games/hytale/servers`.
    pub name: Arc<str>,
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
