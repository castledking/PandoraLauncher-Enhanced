use std::sync::Arc;

use serde::{Deserialize, Serialize};
use ustr::Ustr;

use crate::{loader::Loader, modrinth::ModrinthLoader, version_manifest::MinecraftVersionType};

/// The one version Project Poseidon runs.
pub const POSEIDON_VERSION: &str = "b1.7.3";

/// A Minecraft version as numbers, to tell which came first: "1.7.10" is `(1, 7, 10)` and "26.4" is
/// `(26, 4, 0)`. Betas and alphas come before 1.0, with "b1.7.3" as `(0, 7, 3)`, and a snapshot
/// counts as newer than everything, since old ones aren't offered for servers.
pub fn version_order(version: &str) -> (u32, u32, u32) {
    if version.starts_with('a') {
        return (0, 0, 0);
    }
    let beta = version.strip_prefix('b');
    let mut parts = beta.unwrap_or(version).split(|c: char| !c.is_ascii_alphanumeric()).map(|part| {
        // The last part can have a letter after it, as in "b1.3b"
        part.trim_end_matches(|c: char| c.is_ascii_alphabetic()).parse::<u32>().ok()
    });
    let Some(major) = parts.next().flatten() else {
        return (u32::MAX, 0, 0);
    };
    let mut next = || parts.next().flatten().unwrap_or(0);
    let (minor, patch) = (next(), next());
    (if beta.is_some() { 0 } else { major }, minor, patch)
}

/// The console command that makes it day in `version`. It came in Beta 1.3 and only took a number
/// until 1.3.
pub fn set_day_command(version: &str) -> Option<&'static str> {
    match version_order(version) {
        (0, 0..=2, _) => None,
        order if order < (1, 3, 0) => Some("time set 1000"),
        _ => Some("time set day"),
    }
}

/// The console command that clears the weather in `version`, which came in 1.4.
pub fn clear_weather_command(version: &str) -> Option<&'static str> {
    (version_order(version) >= (1, 4, 0)).then_some("weather clear")
}

/// Whether worlds in `version` can have datapacks, which came in 1.13.
pub fn has_datapacks(version: &str) -> bool {
    version_order(version) >= (1, 13, 0)
}

/// Whether Minecraft itself can log in to a server that has `online-mode` on. Mojang moved the
/// address it does that at in Beta 1.8, and the one before is gone. The launch wrapper makes up for
/// it in the launcher's own instances.
pub fn client_can_log_in(version: &str) -> bool {
    version_order(version) >= (0, 8, 0)
}

/// Whether a version is from before 1.0: "b1.7.3", "a1.2.6", "inf-20100618", "in-20100105",
/// "c0.30_01c", "rd-132211".
pub fn is_before_release(version: &str) -> bool {
    version.starts_with(['a', 'b', 'c', 'i', 'r'])
}

/// The year a snapshot is from, as they are named after their week: "13w16a".
pub fn snapshot_year(version: &str) -> Option<u32> {
    let (year, week) = version.split_once('w')?;
    week.starts_with(|c: char| c.is_ascii_digit()).then(|| year.parse().ok())?
}

/// Whether the game asks for the skins and capes of players at addresses made from their names.
/// Those are all gone; 1.7.6 moved to ones that come with the player.
pub fn finds_skins_by_name(version: &str) -> bool {
    match snapshot_year(version) {
        // Those from 2014 on are for 1.8
        Some(year) => year < 14,
        None => is_before_release(version) || version_order(version) < (1, 7, 6),
    }
}

/// What a server instance runs. Mirrors [`Loader`] for the modded platforms, and adds the
/// server-only platforms that have no client-side equivalent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, strum::EnumIter, Default)]
#[serde(rename_all = "lowercase")]
pub enum ServerPlatform {
    #[serde(alias = "Paper")]
    Paper,
    #[serde(alias = "Purpur")]
    Purpur,
    Sugarcane,
    SugarcaneCanvas,
    #[serde(alias = "Fabric")]
    Fabric,
    #[serde(alias = "Forge")]
    Forge,
    #[serde(alias = "NeoForge")]
    NeoForge,
    Poseidon,
    PoseidonV2,
    UberBukkit,
    Babric,
    Pumpkin,
    #[default]
    #[serde(other, alias = "Vanilla")]
    Vanilla,
}

impl ServerPlatform {
    pub fn pretty_name(self) -> &'static str {
        match self {
            ServerPlatform::Vanilla => "Vanilla",
            ServerPlatform::Pumpkin => "PumpkinMC",
            ServerPlatform::Poseidon => "Poseidon",
            ServerPlatform::PoseidonV2 => "Poseidon V2",
            ServerPlatform::UberBukkit => "UberBukkit",
            ServerPlatform::Paper => "Paper",
            ServerPlatform::Purpur => "Purpur",
            ServerPlatform::Sugarcane => "Sugarcane",
            ServerPlatform::SugarcaneCanvas => "Sugarcane Canvas",
            ServerPlatform::Fabric => "Fabric",
            ServerPlatform::Babric => "Babric",
            ServerPlatform::Forge => "Forge",
            ServerPlatform::NeoForge => "NeoForge",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "Vanilla" | "vanilla" => Some(Self::Vanilla),
            "PumpkinMC" | "Pumpkin" | "pumpkin" => Some(Self::Pumpkin),
            "Poseidon" | "poseidon" => Some(Self::Poseidon),
            "Poseidon V2" | "poseidonv2" => Some(Self::PoseidonV2),
            "UberBukkit" | "uberbukkit" => Some(Self::UberBukkit),
            "Paper" | "paper" => Some(Self::Paper),
            "Purpur" | "purpur" => Some(Self::Purpur),
            "Sugarcane" | "sugarcane" => Some(Self::Sugarcane),
            "Sugarcane Canvas" | "sugarcanecanvas" => Some(Self::SugarcaneCanvas),
            "Fabric" | "fabric" => Some(Self::Fabric),
            "Babric" | "babric" => Some(Self::Babric),
            "Forge" | "forge" => Some(Self::Forge),
            "NeoForge" | "neoforge" => Some(Self::NeoForge),
            _ => None,
        }
    }

    /// The loader the instance's content should be resolved against. Every plugin server reports
    /// [`Loader::Paper`]: Purpur runs Paper plugins, and which of them a Poseidon server can run
    /// comes down to its Minecraft version.
    pub fn loader(self) -> Loader {
        match self {
            ServerPlatform::Vanilla | ServerPlatform::Pumpkin => Loader::Vanilla,
            ServerPlatform::Paper
            | ServerPlatform::Purpur
            | ServerPlatform::Sugarcane
            | ServerPlatform::SugarcaneCanvas
            | ServerPlatform::Poseidon
            | ServerPlatform::PoseidonV2
            | ServerPlatform::UberBukkit => Loader::Paper,
            ServerPlatform::Fabric => Loader::Fabric,
            ServerPlatform::Babric => Loader::Babric,
            ServerPlatform::Forge => Loader::Forge,
            ServerPlatform::NeoForge => Loader::NeoForge,
        }
    }

    /// The platforms that are the same software in another edition, this one included, with what the
    /// edition is called. Empty for software that only comes in one.
    pub fn editions(self) -> &'static [(ServerPlatform, &'static str)] {
        match self {
            Self::Sugarcane | Self::SugarcaneCanvas => &[(Self::Sugarcane, "Paper"), (Self::SugarcaneCanvas, "Canvas")],
            _ => &[],
        }
    }

    pub fn beta_only(self) -> bool {
        matches!(self, Self::Babric | Self::Poseidon | Self::PoseidonV2 | Self::UberBukkit)
    }

    pub fn uses_java(self) -> bool {
        self != Self::Pumpkin
    }

    /// The first release a platform that came later than Minecraft has a server for. Forge has older
    /// ones, but without an installer, or that download what is long gone when they start. Sugarcane's
    /// list is what says for it.
    fn first_version(self) -> (u32, u32, u32) {
        match self {
            Self::Paper => (1, 7, 10),
            Self::Purpur => (1, 14, 1),
            Self::Fabric => (1, 14, 0),
            Self::Forge => (1, 6, 1),
            Self::NeoForge => (1, 20, 2),
            Self::Pumpkin => (26, 0, 0),
            _ => (0, 0, 0),
        }
    }

    /// Whether a version from Mojang's manifest is one to offer for this platform, going by what
    /// kind of version it is. The platforms that publish their own list narrow it down further.
    pub fn offers_version(self, version: &str, kind: MinecraftVersionType) -> bool {
        match self {
            ServerPlatform::Poseidon | ServerPlatform::PoseidonV2 | ServerPlatform::UberBukkit => {
                version == POSEIDON_VERSION
            },
            ServerPlatform::Babric => version == crate::fabric_meta::BABRIC_VERSION,
            ServerPlatform::Vanilla => matches!(kind, MinecraftVersionType::Release | MinecraftVersionType::OldBeta),
            // The first looks for another version of a library than its installer gets, and the second
            // only runs on Java 7
            ServerPlatform::Forge if matches!(version, "1.6.3" | "1.7.2") => false,
            _ => matches!(kind, MinecraftVersionType::Release) && version_order(version) >= self.first_version(),
        }
    }

    /// Keep worlds and configuration separate when switching between Pumpkin and Java servers.
    pub fn working_directory(self, game_dir: &std::path::Path) -> std::path::PathBuf {
        match self {
            Self::Pumpkin => game_dir.join("pumpkin"),
            _ => game_dir.to_path_buf(),
        }
    }

    /// Plugins go in `plugins/`, mods in `mods/`. Vanilla takes neither.
    pub fn uses_plugins(self) -> bool {
        matches!(
            self,
            ServerPlatform::Paper
                | ServerPlatform::Purpur
                | ServerPlatform::Sugarcane
                | ServerPlatform::SugarcaneCanvas
                | ServerPlatform::Poseidon
                | ServerPlatform::PoseidonV2
                | ServerPlatform::UberBukkit
        )
    }

    pub fn uses_mods(self) -> bool {
        matches!(
            self,
            ServerPlatform::Babric | ServerPlatform::Fabric | ServerPlatform::Forge | ServerPlatform::NeoForge
        )
    }

    /// The loader to search Modrinth with. Paper and Purpur both accept Paper plugins, and Purpur
    /// is a Paper fork, so Purpur searches as Paper. That search covers Bukkit plugins too, which is
    /// what the ones for Poseidon are.
    pub fn modrinth_loader(self) -> ModrinthLoader {
        match self {
            ServerPlatform::Vanilla | ServerPlatform::Pumpkin => ModrinthLoader::Unknown,
            ServerPlatform::Paper
            | ServerPlatform::Purpur
            | ServerPlatform::Sugarcane
            | ServerPlatform::SugarcaneCanvas
            | ServerPlatform::Poseidon
            | ServerPlatform::PoseidonV2
            | ServerPlatform::UberBukkit => ModrinthLoader::Paper,
            ServerPlatform::Fabric => ModrinthLoader::Fabric,
            ServerPlatform::Babric => ModrinthLoader::Babric,
            ServerPlatform::Forge => ModrinthLoader::Forge,
            ServerPlatform::NeoForge => ModrinthLoader::NeoForge,
        }
    }

    /// Whether the provider resolves a separate build identifier for the server download.
    pub fn needs_build(self) -> bool {
        matches!(
            self,
            Self::Paper
                | Self::Purpur
                | Self::Sugarcane
                | Self::SugarcaneCanvas
                | Self::Poseidon
                | Self::PoseidonV2
                | Self::UberBukkit
                | Self::Pumpkin
        )
    }

    /// Forge and NeoForge ship an installer that has to be run to produce the launchable server.
    pub fn needs_installer(self) -> bool {
        matches!(self, ServerPlatform::Forge | ServerPlatform::NeoForge)
    }
}

/// Everything about an instance that only applies when it is a server. Its presence on an
/// [`crate::instance::InstanceConfiguration`] is what makes that instance a server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerConfiguration {
    #[serde(default, deserialize_with = "crate::try_deserialize")]
    pub platform: ServerPlatform,

    /// Resolved build of the server jar, for platforms that have one. Kept so the same jar is
    /// reused across launches and so the UI can show what is installed.
    #[serde(
        default,
        skip_serializing_if = "crate::skip_if_none",
        deserialize_with = "crate::try_deserialize"
    )]
    pub build: Option<Ustr>,

    /// Mojang requires the EULA to be accepted before a server will start. The launcher only
    /// writes `eula.txt` once the user has ticked this.
    #[serde(
        default,
        skip_serializing_if = "crate::skip_if_default",
        deserialize_with = "crate::try_deserialize"
    )]
    pub eula_accepted: bool,

    #[serde(
        default,
        skip_serializing_if = "crate::skip_if_default",
        deserialize_with = "crate::try_deserialize"
    )]
    pub auto_restart: bool,

    /// Client instance this server's mods were last synced from, by name, so the server page can
    /// offer to sync from it again.
    #[serde(
        default,
        skip_serializing_if = "crate::skip_if_none",
        deserialize_with = "crate::try_deserialize"
    )]
    pub linked_instance: Option<Arc<str>>,

    /// A jar the user supplied to run instead of the one downloaded for the platform. The
    /// platform still decides whether the server takes plugins or mods.
    #[serde(
        default,
        skip_serializing_if = "crate::skip_if_none",
        deserialize_with = "crate::try_deserialize"
    )]
    pub custom_jar: Option<ServerCustomJar>,

    /// Software name reported by the server when it last ran, when it differs from `platform`
    /// (for example a Paper/Folia fork such as Canvas run through a custom jar).
    #[serde(
        default,
        skip_serializing_if = "crate::skip_if_none",
        deserialize_with = "crate::try_deserialize"
    )]
    pub detected_platform: Option<Arc<str>>,
}

impl ServerConfiguration {
    pub fn new(platform: ServerPlatform) -> Self {
        Self {
            platform,
            build: None,
            eula_accepted: false,
            auto_restart: false,
            linked_instance: None,
            custom_jar: None,
            detected_platform: None,
        }
    }

    /// The custom jar to launch, if one is picked and switched on.
    pub fn active_custom_jar(&self) -> Option<&str> {
        self.custom_jar
            .as_ref()
            .filter(|jar| self.platform.uses_java() && jar.enabled)
            .map(|jar| &*jar.file)
    }

    /// The software name to display in the UI: the name reported by the running server when it
    /// differs from `platform`, otherwise `platform`'s own name.
    pub fn display_platform(&self) -> &str {
        self.detected_platform.as_deref().unwrap_or_else(|| self.platform.pretty_name())
    }
}

/// Replaces `$p` with `platform` and `$v` with `version` in an instance/server name.
/// Returns the expanded string and whether any placeholder was substituted.
pub fn expand_name_placeholders(name: &str, platform: &str, version: &str) -> (String, bool) {
    if !name.contains('$') {
        return (name.to_string(), false);
    }
    let bytes = name.as_bytes();
    let mut out = String::with_capacity(name.len() + 16);
    let mut i = 0;
    let mut replaced = false;
    while i < bytes.len() {
        if bytes[i] == b'$' && i + 1 < bytes.len() {
            let token = bytes[i + 1];
            let followed_by_letter = bytes.get(i + 2).is_some_and(u8::is_ascii_alphabetic);
            if !followed_by_letter {
                match token {
                    b'p' => {
                        out.push_str(platform);
                        replaced = true;
                        i += 2;
                        continue;
                    },
                    b'v' => {
                        out.push_str(version);
                        replaced = true;
                        i += 2;
                        continue;
                    },
                    _ => {},
                }
            }
        }
        let ch = name[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    (out, replaced)
}

/// Kept when switched off, so going back to the custom jar doesn't mean picking it again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerCustomJar {
    #[serde(default, deserialize_with = "crate::try_deserialize")]
    pub enabled: bool,
    /// File name of the jar. It is copied into the server directory when picked, so the server
    /// keeps working if the original moves, and travels with it when it is duplicated or exported.
    pub file: Arc<str>,
}

/// A single `server.properties` entry, kept in file order so the editor can round-trip the file
/// without reordering or dropping anything it doesn't recognise.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerProperty {
    pub key: Arc<str>,
    pub value: Arc<str>,
}

/// Which widget the properties editor should use for a key, and the choices for a dropdown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerPropertyKind {
    Bool,
    Integer { min: i64, max: i64 },
    Choice(&'static [&'static str]),
    Text,
}

/// Shape of the well-known `server.properties` keys, so they can be presented as switches,
/// number fields and dropdowns instead of raw text. Anything not listed here still shows up as a
/// text field, which is what keeps forks and plugins that add their own keys working.
pub fn server_property_kind(key: &str) -> ServerPropertyKind {
    const DIFFICULTY: &[&str] = &["peaceful", "easy", "normal", "hard"];
    const GAMEMODE: &[&str] = &["survival", "creative", "adventure", "spectator"];
    const LEVEL_TYPE: &[&str] = &[
        "minecraft:normal",
        "minecraft:flat",
        "minecraft:large_biomes",
        "minecraft:amplified",
        "minecraft:single_biome_surface",
    ];

    match key {
        "allow-flight"
        | "allow-nether"
        | "broadcast-console-to-ops"
        | "broadcast-rcon-to-ops"
        | "enable-command-block"
        | "enable-jmx-monitoring"
        | "enable-query"
        | "enable-rcon"
        | "enable-status"
        | "enforce-secure-profile"
        | "enforce-whitelist"
        | "force-gamemode"
        | "generate-structures"
        | "hardcore"
        | "hide-online-players"
        | "log-ips"
        | "online-mode"
        | "prevent-proxy-connections"
        | "pvp"
        | "require-resource-pack"
        | "spawn-monsters"
        | "sync-chunk-writes"
        | "use-native-transport"
        | "white-list" => ServerPropertyKind::Bool,

        "difficulty" => ServerPropertyKind::Choice(DIFFICULTY),
        "gamemode" => ServerPropertyKind::Choice(GAMEMODE),
        "level-type" => ServerPropertyKind::Choice(LEVEL_TYPE),

        "max-players" => ServerPropertyKind::Integer { min: 0, max: 1_000_000 },
        "server-port" | "query.port" | "rcon.port" => ServerPropertyKind::Integer { min: 1, max: 65_535 },
        "view-distance" | "simulation-distance" => ServerPropertyKind::Integer { min: 2, max: 32 },
        "spawn-protection" => ServerPropertyKind::Integer { min: 0, max: 16_384 },
        "op-permission-level" | "function-permission-level" => ServerPropertyKind::Integer { min: 0, max: 4 },
        "player-idle-timeout" => ServerPropertyKind::Integer { min: 0, max: 525_600 },
        "max-world-size" => ServerPropertyKind::Integer {
            min: 1,
            max: 29_999_984,
        },
        "entity-broadcast-range-percentage" => ServerPropertyKind::Integer { min: 10, max: 1000 },
        "rate-limit" | "network-compression-threshold" | "max-chained-neighbor-updates" | "max-tick-time" => {
            ServerPropertyKind::Integer { min: -1, max: i64::MAX }
        },

        _ => ServerPropertyKind::Text,
    }
}

/// Parses `server.properties`, keeping comments and unknown keys so the file can be written back
/// without losing anything.
pub fn parse_server_properties(contents: &str) -> Vec<ServerProperty> {
    let mut properties = Vec::new();

    for line in contents.lines() {
        let trimmed = line.trim_ascii();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with('!') {
            continue;
        }
        let Some((key, value)) = trimmed.split_once('=') else {
            continue;
        };
        properties.push(ServerProperty {
            key: key.trim_ascii().into(),
            value: value.trim_ascii().into(),
        });
    }

    properties
}

/// Rewrites `server.properties`, replacing the values of keys that already appear in the file and
/// appending the rest. Comments and key order in the original file are preserved.
pub fn write_server_properties(original: &str, properties: &[ServerProperty]) -> String {
    let mut written = vec![false; properties.len()];
    let mut out = String::with_capacity(original.len() + 64);

    for line in original.lines() {
        let trimmed = line.trim_ascii();
        let key = (!trimmed.is_empty() && !trimmed.starts_with('#') && !trimmed.starts_with('!'))
            .then(|| trimmed.split_once('='))
            .flatten()
            .map(|(key, _)| key.trim_ascii());

        match key.and_then(|key| properties.iter().position(|property| &*property.key == key)) {
            Some(index) => {
                written[index] = true;
                out.push_str(&properties[index].key);
                out.push('=');
                out.push_str(&properties[index].value);
                out.push('\n');
            },
            None => {
                out.push_str(line);
                out.push('\n');
            },
        }
    }

    for (property, written) in properties.iter().zip(written) {
        if !written {
            out.push_str(&property.key);
            out.push('=');
            out.push_str(&property.value);
            out.push('\n');
        }
    }

    out
}

/// The `server.properties` the launcher ships with, used as the reference set of keys the
/// supported Minecraft versions understand. Its `white-list` is off, as a file without one means off
/// to every version before 26.x, and those have it written when the server is created.
pub const DEFAULT_SERVER_PROPERTIES: &str = include_str!("../../../assets/server.properties");

/// Merges a server's `server.properties` contents over the shipped defaults, so the editor
/// shows every key the supported versions understand, with the server's own values where it
/// has them.
pub fn merge_server_properties(file_contents: &str) -> Vec<ServerProperty> {
    merge_properties(DEFAULT_SERVER_PROPERTIES, file_contents)
}

/// Only seed keys understood by Beta. Keep additional properties written by
/// the particular server or its plugins.
pub fn beta_server_properties(file_contents: &str) -> Vec<ServerProperty> {
    merge_properties(
        "server-port=25565
server-ip=
online-mode=true
white-list=false
level-name=world
level-seed=
max-players=20
pvp=true
allow-flight=false
allow-nether=true
spawn-animals=true
spawn-monsters=true
view-distance=10",
        file_contents,
    )
}

fn merge_properties(defaults: &str, file_contents: &str) -> Vec<ServerProperty> {
    let defaults = parse_server_properties(defaults);
    let file_values = parse_server_properties(file_contents);

    let mut result: Vec<ServerProperty> = defaults
        .into_iter()
        .map(|property| {
            let override_value = file_values.iter().find(|p| &*p.key == &*property.key).map(|p| p.value.clone());
            ServerProperty {
                key: property.key,
                value: override_value.unwrap_or_else(|| property.value),
            }
        })
        .collect();

    // Append keys found in the file but not in defaults
    for property in file_values {
        if !result.iter().any(|p| &*p.key == &*property.key) {
            result.push(property);
        }
    }

    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::instance::InstanceConfiguration;

    #[test]
    fn properties_round_trip_keeps_comments_order_and_unknown_keys() {
        let original = "#Minecraft server properties\n#Mon Oct 06 12:00:00 2026\nmotd=A Minecraft Server\npvp=true\nsome-plugin-key=keep me\n\nmax-players=20\n";

        let mut properties = parse_server_properties(original);
        assert_eq!(properties.len(), 4);
        assert_eq!(&*properties[0].key, "motd");
        assert_eq!(&*properties[2].value, "keep me");

        properties.iter_mut().find(|p| &*p.key == "pvp").unwrap().value = "false".into();
        properties.push(ServerProperty {
            key: "difficulty".into(),
            value: "hard".into(),
        });

        let written = write_server_properties(original, &properties);
        assert_eq!(
            written,
            "#Minecraft server properties\n#Mon Oct 06 12:00:00 2026\nmotd=A Minecraft Server\npvp=false\nsome-plugin-key=keep me\n\nmax-players=20\ndifficulty=hard\n"
        );
    }

    #[test]
    fn properties_values_may_contain_equals_signs() {
        let properties = parse_server_properties("motd=a=b=c\n");
        assert_eq!(&*properties[0].value, "a=b=c");
    }

    #[test]
    fn property_kinds_cover_the_common_keys() {
        assert_eq!(server_property_kind("pvp"), ServerPropertyKind::Bool);
        assert_eq!(server_property_kind("server-port"), ServerPropertyKind::Integer { min: 1, max: 65_535 });
        assert!(
            matches!(server_property_kind("difficulty"), ServerPropertyKind::Choice(choices) if choices.contains(&"hard"))
        );
        assert_eq!(server_property_kind("motd"), ServerPropertyKind::Text);
        assert_eq!(server_property_kind("not-a-real-key"), ServerPropertyKind::Text);
    }

    #[test]
    fn platforms_map_to_the_right_content() {
        assert_eq!(ServerPlatform::Paper.loader(), Loader::Paper);
        assert_eq!(ServerPlatform::Purpur.loader(), Loader::Paper);
        assert_eq!(ServerPlatform::Fabric.loader(), Loader::Fabric);
        assert_eq!(ServerPlatform::Vanilla.loader(), Loader::Vanilla);
        assert!(ServerPlatform::Paper.uses_plugins() && !ServerPlatform::Paper.uses_mods());
        assert!(ServerPlatform::NeoForge.uses_mods() && !ServerPlatform::NeoForge.uses_plugins());
        assert!(!ServerPlatform::Vanilla.uses_mods() && !ServerPlatform::Vanilla.uses_plugins());
        assert!(!Loader::Paper.is_client_loader());
        assert_eq!(ServerPlatform::Poseidon.loader(), Loader::Paper);
        assert!(ServerPlatform::Poseidon.uses_plugins());
    }

    #[test]
    fn old_betas_are_offered_where_there_are_servers_for_them() {
        use MinecraftVersionType::{OldAlpha, OldBeta, Release, Snapshot};

        assert!(ServerPlatform::Vanilla.offers_version("b1.7.3", OldBeta));
        assert!(ServerPlatform::Vanilla.offers_version("1.21.1", Release));
        assert!(!ServerPlatform::Vanilla.offers_version("a1.2.6", OldAlpha));
        assert!(!ServerPlatform::Vanilla.offers_version("25w41a", Snapshot));

        assert!(ServerPlatform::Babric.offers_version("b1.7.3", OldBeta));
        assert!(!ServerPlatform::Babric.offers_version("1.7.3", Release));
        assert!(ServerPlatform::Babric.uses_mods());
        assert_eq!(ServerPlatform::Babric.loader(), Loader::Babric);
        assert!(ServerPlatform::Poseidon.offers_version("b1.7.3", OldBeta));
        assert!(!ServerPlatform::Poseidon.offers_version("b1.8.1", OldBeta));
        assert!(!ServerPlatform::Poseidon.offers_version("1.7.3", Release));

        assert!(!ServerPlatform::Paper.offers_version("b1.7.3", OldBeta));

        // Loaders and forks don't go back as far as the game does
        for (platform, first, before) in [
            (ServerPlatform::Paper, "1.7.10", "1.7.9"),
            (ServerPlatform::Purpur, "1.14.1", "1.14"),
            (ServerPlatform::Fabric, "1.14", "1.13.2"),
            (ServerPlatform::Forge, "1.6.1", "1.5.2"),
            (ServerPlatform::Forge, "1.7.10", "1.7.2"),
            (ServerPlatform::NeoForge, "1.20.2", "1.20.1"),
        ] {
            assert!(platform.offers_version(first, Release), "{platform:?} {first}");
            assert!(platform.offers_version("26.4.1", Release), "{platform:?} 26.4.1");
            assert!(!platform.offers_version(before, Release), "{platform:?} {before}");
            assert!(!platform.offers_version("1.0", Release), "{platform:?} 1.0");
        }
        for (platform, _) in ServerPlatform::Sugarcane.editions() {
            assert!(platform.offers_version("26.4.1", Release), "left to its own list");
            assert_eq!(platform.editions(), ServerPlatform::Sugarcane.editions());
            assert_eq!(ServerPlatform::from_name(platform.pretty_name()), Some(*platform));
        }
    }

    #[test]
    fn existing_instance_configs_still_load_as_clients() {
        let json = r#"{"minecraft_version":"1.21.1","loader":"fabric"}"#;
        let configuration: InstanceConfiguration = serde_json::from_str(json).unwrap();
        assert!(configuration.server.is_none());

        // and a client config doesn't grow a server key when saved
        let saved = serde_json::to_string(&configuration).unwrap();
        assert!(!saved.contains("\"server\""));
    }

    #[test]
    fn server_configs_round_trip() {
        let mut configuration = InstanceConfiguration::new("1.21.1".into(), Loader::Paper);
        let mut server = ServerConfiguration::new(ServerPlatform::Purpur);
        server.eula_accepted = true;
        server.auto_restart = true;
        server.linked_instance = Some("My Pack".into());
        server.custom_jar = Some(ServerCustomJar {
            enabled: true,
            file: "folia-1.21.1.jar".into(),
        });
        configuration.server = Some(server.clone());

        let saved = serde_json::to_string(&configuration).unwrap();
        let loaded: InstanceConfiguration = serde_json::from_str(&saved).unwrap();
        assert_eq!(loaded.server, Some(server));
        assert_eq!(loaded.loader, Loader::Paper);
    }

    #[test]
    fn custom_jar_only_applies_when_switched_on() {
        let mut server = ServerConfiguration::new(ServerPlatform::Paper);
        assert_eq!(server.active_custom_jar(), None);

        server.custom_jar = Some(ServerCustomJar {
            enabled: false,
            file: "spigot.jar".into(),
        });
        assert_eq!(server.active_custom_jar(), None);

        server.custom_jar.as_mut().unwrap().enabled = true;
        assert_eq!(server.active_custom_jar(), Some("spigot.jar"));
    }

    #[test]
    fn unknown_platforms_fall_back_to_vanilla() {
        let server: ServerConfiguration = serde_json::from_str(r#"{"platform":"folia"}"#).unwrap();
        assert_eq!(server.platform, ServerPlatform::Vanilla);
    }

    #[test]
    fn merge_server_properties_overlays_defaults() {
        let file = "server-port=25566\nunknown-key=value\n";
        let merged = merge_server_properties(file);
        let get = |key: &str| {
            merged
                .iter()
                .find(|property| &*property.key == key)
                .map(|property| property.value.to_string())
        };
        assert_eq!(get("server-port").as_deref(), Some("25566"));
        assert_eq!(get("unknown-key").as_deref(), Some("value"));
        // Defaults not present in the file are still there
        assert_eq!(get("motd").as_deref(), Some("A Minecraft Server"));
        assert_eq!(get("white-list").as_deref(), Some("false"));
    }

    #[test]
    fn merge_server_properties_keeps_every_key_from_the_file() {
        // Nothing is dropped, so a server that comes up with its own keys keeps them
        let file = "server-port=25565\nplugin-key=custom\n";
        let merged = merge_server_properties(file);
        assert!(merged.iter().any(|property| &*property.key == "plugin-key"));
    }

    #[test]
    fn versions_are_in_the_order_they_came_out() {
        let versions = [
            "b1.0", "b1.0_01", "b1.0.2", "b1.3b", "b1.3_01", "b1.7.3", "b1.8", "1.0", "1.2.5",
        ];
        let later = ["1.3.1", "1.7.5", "1.7.10", "1.21.1", "26.3", "26.4.1", "25w41a"];
        let orders: Vec<_> = versions.iter().chain(&later).map(|version| version_order(version)).collect();
        assert!(orders.is_sorted_by(|a, b| a < b), "{orders:?}");
        assert!(version_order("a1.2.6") <= version_order("b1.0"));
        assert_eq!(version_order("1.21.1-rc1"), (1, 21, 1));
    }

    #[test]
    fn quick_commands_go_by_the_version() {
        assert_eq!(set_day_command("b1.2_02"), None);
        assert_eq!(set_day_command("b1.7.3"), Some("time set 1000"));
        assert_eq!(set_day_command("1.2.5"), Some("time set 1000"));
        assert_eq!(set_day_command("1.3.1"), Some("time set day"));
        assert_eq!(set_day_command("26.4"), Some("time set day"));

        assert_eq!(clear_weather_command("b1.7.3"), None);
        assert_eq!(clear_weather_command("1.3.2"), None);
        assert_eq!(clear_weather_command("1.4.2"), Some("weather clear"));
        assert_eq!(clear_weather_command("26.4"), Some("weather clear"));

        assert!(!client_can_log_in("b1.7.3") && client_can_log_in("b1.8") && client_can_log_in("1.0"));
        for version in [
            "c0.30_01c",
            "inf-20100618",
            "a1.2.6",
            "b1.7.3",
            "1.2.5",
            "13w16a",
            "1.7.5",
        ] {
            assert!(finds_skins_by_name(version), "{version}");
        }
        for version in [
            "1.7.6-pre1",
            "1.7.10",
            "14w02a",
            "1.8.9",
            "1.21.1",
            "25w14craftmine",
            "26.4",
        ] {
            assert!(!finds_skins_by_name(version), "{version}");
        }
    }

    #[test]
    fn datapacks_came_in_1_13() {
        for version in ["b1.7.3", "1.5.2", "1.12.2"] {
            assert!(!has_datapacks(version), "{version}");
        }
        for version in ["1.13", "1.21.1", "26.4.1"] {
            assert!(has_datapacks(version), "{version}");
        }
    }

    #[test]
    fn expands_platform_and_version_placeholders() {
        assert_eq!(
            expand_name_placeholders("Allium ($p $v)", "Canvas", "26.3"),
            ("Allium (Canvas 26.3)".to_string(), true)
        );
        assert_eq!(expand_name_placeholders("$p-$v", "Paper", "1.21.6"), ("Paper-1.21.6".to_string(), true));
        assert_eq!(expand_name_placeholders("Allium $v", "Canvas", "26.3"), ("Allium 26.3".to_string(), true));
        assert_eq!(expand_name_placeholders("Allium", "Canvas", "26.3"), ("Allium".to_string(), false));
        assert_eq!(
            expand_name_placeholders("Server $price $version", "Canvas", "26.3"),
            ("Server $price $version".to_string(), false)
        );
    }
}
