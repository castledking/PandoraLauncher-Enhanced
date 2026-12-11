//! What the frontend knows about Hytale dedicated servers. They have their own records and IDs,
//! apart from Minecraft instances, so nothing that handles an [`crate::instance::InstanceID`]
//! ever reaches one.

use std::{net::IpAddr, path::Path, sync::Arc};

use schema::{
    hytale::HytaleServerConfiguration,
    instance::{InstanceJvmBinaryConfiguration, InstanceJvmFlagsConfiguration, InstanceMemoryConfiguration},
};

use crate::instance::InstanceStatus;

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
            port: self.port,
            bind_address: self.bind_address,
            ..configuration.clone()
        }
    }
}
