use std::{collections::BTreeSet, sync::Arc};

use enumset::{EnumSet, EnumSetType};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::instance::{
    InstanceJavaRuntimeConfiguration, InstanceJvmBinaryConfiguration, InstanceJvmFlagsConfiguration,
    InstanceMemoryConfiguration, is_default_java_runtime_configuration, is_default_jvm_binary_configuration,
    is_default_jvm_flags_configuration, is_default_memory_configuration,
};

#[derive(Debug, Default, Serialize, Deserialize, Clone)]
pub struct BackendConfig {
    #[serde(
        default,
        skip_serializing_if = "is_default_sync_targets",
        deserialize_with = "try_deserialize_sync_targets"
    )]
    pub sync_targets: SyncTargets,
    #[serde(
        default,
        skip_serializing_if = "crate::skip_if_default",
        deserialize_with = "crate::try_deserialize"
    )]
    pub dont_open_game_output_when_launching: bool,
    #[serde(
        default,
        skip_serializing_if = "crate::skip_if_default",
        deserialize_with = "crate::try_deserialize"
    )]
    pub proxy: ProxyConfig,
    #[serde(
        default,
        skip_serializing_if = "crate::skip_if_default",
        deserialize_with = "crate::try_deserialize"
    )]
    pub allow_modify_while_running: bool,
    /// Whether instances created from now on start with the sandbox enabled.
    /// Existing instances keep whatever they already have.
    #[serde(
        default,
        skip_serializing_if = "crate::skip_if_default",
        deserialize_with = "crate::try_deserialize"
    )]
    pub sandbox_by_default: bool,
    #[serde(
        default,
        deserialize_with = "crate::try_deserialize",
        skip_serializing_if = "is_default_memory_configuration"
    )]
    pub memory: Option<InstanceMemoryConfiguration>,
    #[serde(
        default,
        deserialize_with = "crate::try_deserialize",
        skip_serializing_if = "is_default_jvm_flags_configuration"
    )]
    pub jvm_flags: Option<InstanceJvmFlagsConfiguration>,
    #[serde(
        default,
        deserialize_with = "crate::try_deserialize",
        skip_serializing_if = "is_default_jvm_binary_configuration"
    )]
    pub jvm_binary: Option<InstanceJvmBinaryConfiguration>,
    #[serde(
        default,
        deserialize_with = "crate::try_deserialize",
        skip_serializing_if = "is_default_java_runtime_configuration"
    )]
    pub java_runtime: Option<InstanceJavaRuntimeConfiguration>,
    #[serde(
        default,
        skip_serializing_if = "crate::skip_if_default",
        deserialize_with = "crate::try_deserialize"
    )]
    pub server_defaults: ServerDefaults,
    /// Commands run around every Minecraft instance that doesn't have its own.
    #[serde(
        default,
        skip_serializing_if = "crate::skip_if_default",
        deserialize_with = "crate::try_deserialize"
    )]
    pub launch_hooks: LaunchHooks,
    #[serde(
        default,
        skip_serializing_if = "crate::skip_if_default",
        deserialize_with = "crate::try_deserialize"
    )]
    pub resources: ResourceLimits,
}

/// Commands run before, around and after a game. An empty one is not run.
#[derive(Debug, Default, Serialize, Deserialize, Clone, PartialEq, Eq)]
pub struct LaunchHooks {
    /// Has to succeed before the game starts.
    #[serde(default, skip_serializing_if = "is_blank")]
    pub pre_launch: Arc<str>,
    /// Put in front of the game's own command.
    #[serde(default, skip_serializing_if = "is_blank")]
    pub wrapper: Arc<str>,
    #[serde(default, skip_serializing_if = "is_blank")]
    pub post_exit: Arc<str>,
}

fn is_blank(command: &Arc<str>) -> bool {
    command.trim_ascii().is_empty()
}

/// How much of the computer and connection the launcher may use at once.
#[derive(Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(default)]
pub struct ResourceLimits {
    pub concurrent_downloads: u32,
    pub concurrent_writes: u32,
    /// How many GiB of downloads no instance uses anymore to keep for later. Everything is kept if
    /// this isn't set.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub keep_unused_gib: Option<u32>,
}

impl ResourceLimits {
    /// More connections than this at once gets the launcher rate limited.
    pub const DOWNLOADS: std::ops::RangeInclusive<u32> = 1..=10;
    pub const WRITES: std::ops::RangeInclusive<u32> = 1..=50;
    pub const MAX_KEEP_UNUSED_GIB: u32 = 1000;

    pub fn downloads(&self) -> usize {
        self.concurrent_downloads.clamp(*Self::DOWNLOADS.start(), *Self::DOWNLOADS.end()) as usize
    }

    pub fn writes(&self) -> usize {
        self.concurrent_writes.clamp(*Self::WRITES.start(), *Self::WRITES.end()) as usize
    }
}

impl Default for ResourceLimits {
    fn default() -> Self {
        Self {
            concurrent_downloads: 8,
            concurrent_writes: 32,
            keep_unused_gib: None,
        }
    }
}

/// What every server the launcher creates starts out with, so the same people don't have to be
/// opped and whitelisted again on each new server.
#[derive(Debug, Default, Serialize, Deserialize, Clone, PartialEq, Eq)]
pub struct ServerDefaults {
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "crate::try_deserialize"
    )]
    pub players: Vec<ServerDefaultPlayer>,
    /// Whether new servers start with the whitelist on, so only whitelisted players can join.
    /// Written into every new server either way, since newer Minecraft versions (26.x) default it to on.
    #[serde(
        default,
        skip_serializing_if = "crate::skip_if_default",
        deserialize_with = "crate::try_deserialize"
    )]
    pub enable_whitelist: bool,
}

impl ServerDefaults {
    /// The player with this name, which a server treats case-insensitively.
    pub fn player(&self, name: &str) -> Option<&ServerDefaultPlayer> {
        self.players.iter().find(|player| player.name.eq_ignore_ascii_case(name))
    }
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
pub struct ServerDefaultPlayer {
    pub name: Arc<str>,
    /// What a server matches the player on. Missing for a typed name until it has been looked up.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uuid: Option<Uuid>,
    #[serde(default = "default_true")]
    pub operator: bool,
    #[serde(default = "default_true")]
    pub whitelisted: bool,
}

impl ServerDefaultPlayer {
    pub fn new(name: Arc<str>, uuid: Option<Uuid>) -> Self {
        Self {
            name,
            uuid,
            operator: true,
            whitelisted: true,
        }
    }
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Default, Serialize, Deserialize, Clone, PartialEq, Eq)]
pub struct ProxyConfig {
    #[serde(
        default,
        skip_serializing_if = "crate::skip_if_default",
        deserialize_with = "crate::try_deserialize"
    )]
    pub enabled: bool,
    #[serde(
        default,
        skip_serializing_if = "crate::skip_if_default",
        deserialize_with = "crate::try_deserialize"
    )]
    pub protocol: ProxyProtocol,
    #[serde(
        default,
        skip_serializing_if = "crate::skip_if_default",
        deserialize_with = "crate::try_deserialize"
    )]
    pub host: String,
    #[serde(
        default,
        skip_serializing_if = "crate::skip_if_default",
        deserialize_with = "crate::try_deserialize"
    )]
    pub port: u16,
    #[serde(
        default,
        skip_serializing_if = "crate::skip_if_default",
        deserialize_with = "crate::try_deserialize"
    )]
    pub auth_enabled: bool,
    #[serde(
        default,
        skip_serializing_if = "crate::skip_if_default",
        deserialize_with = "crate::try_deserialize"
    )]
    pub username: String,
}

impl ProxyConfig {
    pub fn to_url(&self, password: Option<&str>) -> Option<String> {
        if !self.enabled || self.host.is_empty() {
            return None;
        }

        let scheme = self.protocol.scheme();

        if self.auth_enabled && !self.username.is_empty() {
            let password = password.unwrap_or("");
            // URL-encode username and password to handle special characters
            let username = urlencoding::encode(&self.username);
            let password = urlencoding::encode(password);
            Some(format!("{}://{}:{}@{}:{}", scheme, username, password, self.host, self.port))
        } else {
            Some(format!("{}://{}:{}", scheme, self.host, self.port))
        }
    }
}

#[derive(Debug, Default, Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
pub enum ProxyProtocol {
    #[default]
    Http,
    Https,
    Socks5,
}

impl ProxyProtocol {
    pub fn scheme(&self) -> &'static str {
        match self {
            ProxyProtocol::Http => "http",
            ProxyProtocol::Https => "https",
            ProxyProtocol::Socks5 => "socks5",
        }
    }

    pub fn name(&self) -> &'static str {
        match self {
            ProxyProtocol::Http => "HTTP",
            ProxyProtocol::Https => "HTTPS",
            ProxyProtocol::Socks5 => "SOCKS5",
        }
    }

    pub fn from_name(name: &str) -> Self {
        match name {
            "HTTP" => ProxyProtocol::Http,
            "HTTPS" => ProxyProtocol::Https,
            "SOCKS5" => ProxyProtocol::Socks5,
            _ => ProxyProtocol::Http,
        }
    }
}

#[derive(Debug, Default, Serialize, Deserialize, Clone)]
pub struct SyncTargets {
    pub files: BTreeSet<Arc<str>>,
    pub folders: BTreeSet<Arc<str>>,
}

fn is_default_sync_targets(sync_targets: &SyncTargets) -> bool {
    sync_targets.files.is_empty() && sync_targets.folders.is_empty()
}

fn try_deserialize_sync_targets<'de, D>(deserializer: D) -> Result<SyncTargets, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;

    // Migration from previous bitset
    if let serde_json::Value::Number(_) = value {
        let Ok(legacy) = EnumSet::<LegacySyncTarget>::deserialize(value) else {
            return Ok(SyncTargets::default());
        };

        let mut targets = SyncTargets::default();
        for legacy_target in legacy {
            let (name, file) = legacy_target.get_new_target();
            if file {
                targets.files.insert(name.into());
            } else {
                targets.folders.insert(name.into());
            }
        }
        return Ok(targets);
    }

    Ok(SyncTargets::deserialize(value).unwrap_or_default())
}

#[derive(Debug, enum_map::Enum, EnumSetType, strum::EnumIter)]
enum LegacySyncTarget {
    Options = 0,
    Servers = 1,
    Commands = 2,
    Hotbars = 13,
    Saves = 3,
    Config = 4,
    Screenshots = 5,
    Resourcepacks = 6,
    Shaderpacks = 7,
    Flashback = 8,
    DistantHorizons = 9,
    Voxy = 10,
    XaerosMinimap = 11,
    Bobby = 12,
    Litematic = 14,
}

impl LegacySyncTarget {
    pub fn get_new_target(self) -> (&'static str, bool) {
        match self {
            LegacySyncTarget::Options => ("options.txt", true),
            LegacySyncTarget::Servers => ("servers.dat", true),
            LegacySyncTarget::Commands => ("command_history.txt", true),
            LegacySyncTarget::Hotbars => ("hotbar.nbt", true),
            LegacySyncTarget::Saves => ("saves", false),
            LegacySyncTarget::Config => ("config", false),
            LegacySyncTarget::Screenshots => ("screenshots", false),
            LegacySyncTarget::Resourcepacks => ("resourcepacks", false),
            LegacySyncTarget::Shaderpacks => ("shaderpacks", false),
            LegacySyncTarget::Flashback => ("flashback", false),
            LegacySyncTarget::DistantHorizons => ("Distant_Horizons_server_data", false),
            LegacySyncTarget::Voxy => (".voxy", false),
            LegacySyncTarget::XaerosMinimap => ("xaero", false),
            LegacySyncTarget::Bobby => (".bobby", false),
            LegacySyncTarget::Litematic => ("schematics", false),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{BackendConfig, LaunchHooks, ResourceLimits};

    #[test]
    fn an_untouched_config_mentions_no_hooks_or_limits() {
        let json = serde_json::to_value(BackendConfig::default()).unwrap();

        assert!(json.get("launch_hooks").is_none(), "{json}");
        assert!(json.get("resources").is_none(), "{json}");
    }

    #[test]
    fn hooks_and_limits_survive_a_save() {
        let config = BackendConfig {
            launch_hooks: LaunchHooks {
                pre_launch: "git pull".into(),
                ..Default::default()
            },
            resources: ResourceLimits {
                concurrent_downloads: 2,
                keep_unused_gib: Some(5),
                ..Default::default()
            },
            ..Default::default()
        };

        let loaded: BackendConfig = serde_json::from_str(&serde_json::to_string(&config).unwrap()).unwrap();

        assert_eq!(loaded.launch_hooks, config.launch_hooks);
        assert_eq!(loaded.resources, config.resources);
    }

    #[test]
    fn limits_edited_by_hand_stay_usable() {
        let config: BackendConfig =
            serde_json::from_str(r#"{"resources": {"concurrent_downloads": 0, "concurrent_writes": 100000}}"#).unwrap();

        assert_eq!(config.resources.downloads(), 1);
        assert_eq!(config.resources.writes(), 50);
        assert_eq!(config.resources.keep_unused_gib, None);
    }
}
