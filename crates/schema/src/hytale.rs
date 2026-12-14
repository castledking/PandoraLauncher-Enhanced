//! Hytale dedicated servers.
//!
//! A Hytale server is never an [`crate::instance::InstanceConfiguration`]: it has its own record
//! under `games/hytale/servers/<name>/`, which older Pandora versions don't scan, and carries only
//! the settings a Hytale server has.
//!
//! The layout below follows the official server files as the Hytale launcher installs them, in its
//! `install/<patchline>/package/game/latest`: `Server/HytaleServer.jar` (beside `Server/Licenses`,
//! and possibly an ahead-of-time cache, `Server/HytaleServer.aot`, which the release build checked
//! on 2026-12-11 doesn't ship) and `Assets.zip` beside the `Server` folder. The server runs with
//! `Server/` as its working directory, where it writes `config.json`, `permissions.json`,
//! `bans.json`, `logs/`, `mods/`, `telemetry/` and its saves, `universe/`.

use std::{
    ffi::OsString,
    net::{IpAddr, SocketAddr},
    path::{Path, PathBuf},
    sync::Arc,
};

use serde::{Deserialize, Serialize};

use crate::{
    game::GameId,
    instance::{InstanceJvmBinaryConfiguration, InstanceJvmFlagsConfiguration, InstanceMemoryConfiguration},
};

/// The folder inside a server's record that holds the official server files.
pub const GAME_DIR: &str = "game";
/// The folder holding the server jar, and the server's working directory.
pub const SERVER_DIR: &str = "Server";
pub const SERVER_JAR: &str = "HytaleServer.jar";
/// Optional ahead-of-time cache shipped beside the jar. Only valid for the jar it came with.
pub const AOT_CACHE: &str = "HytaleServer.aot";
/// The game's assets, beside the `Server` folder.
pub const ASSETS_ZIP: &str = "Assets.zip";

/// Baseline Java and managed runtime. Newer server JARs can require a later JDK.
pub const JAVA_MAJOR: u32 = 25;
pub const JAVA_COMPONENT: &str = "java-runtime-epsilon";

/// Hytale's default port. It is UDP (QUIC), unlike Minecraft's TCP.
pub const DEFAULT_PORT: u16 = 5520;

/// The memory the server manual asks for at least, in MiB.
pub const RECOMMENDED_MEMORY: u32 = 4096;

/// Typed into the console to ask the server to save and shut down. The official server saves and
/// exits with code 0 within a second (checked 2026-12-11). A server still running after
/// [`STOP_GRACE_SECONDS`] is asked to terminate, then killed.
pub const STOP_COMMAND: &str = "stop";
pub const STOP_GRACE_SECONDS: u64 = 30;

/// The settings of one Hytale dedicated server, saved as `info_v1.json` in its folder.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct HytaleServerConfiguration {
    /// Always [`GameId::Hytale`]. Written out so a Minecraft loader that comes across the folder
    /// recognises it as another game's and leaves it alone.
    #[serde(default = "hytale")]
    pub game: GameId,

    /// Where the server files were imported from, shown so the user knows which install it
    /// matches.
    #[serde(default, skip_serializing_if = "crate::skip_if_none")]
    pub imported_from: Option<Arc<Path>>,

    #[serde(default, skip_serializing_if = "crate::skip_if_none")]
    pub memory: Option<InstanceMemoryConfiguration>,
    #[serde(default, skip_serializing_if = "crate::skip_if_none")]
    pub jvm_flags: Option<InstanceJvmFlagsConfiguration>,
    /// A Java of the user's own, instead of automatic selection.
    #[serde(default, skip_serializing_if = "crate::skip_if_none")]
    pub jvm_binary: Option<InstanceJvmBinaryConfiguration>,

    /// Use the jar's ahead-of-time cache when it ships one. It shortens start-up; turning it off
    /// helps when a jar was replaced without its matching cache.
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub use_aot_cache: bool,

    /// Launcher policy, separate from the server's own updater and config.json.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub auto_restart: bool,

    /// The UDP port to listen on, when it isn't [`DEFAULT_PORT`]. The port isn't in the server's
    /// own `config.json`: it's given on the command line (see [`bind_argument`]).
    #[serde(default, skip_serializing_if = "crate::skip_if_none")]
    pub port: Option<u16>,
    /// The one address to listen on. Unset, the server listens on every address.
    #[serde(default, skip_serializing_if = "crate::skip_if_none")]
    pub bind_address: Option<IpAddr>,
}

fn hytale() -> GameId {
    GameId::Hytale
}

fn yes() -> bool {
    true
}

fn is_true(value: &bool) -> bool {
    *value
}

impl Default for HytaleServerConfiguration {
    fn default() -> Self {
        Self {
            game: GameId::Hytale,
            imported_from: None,
            memory: None,
            jvm_flags: None,
            jvm_binary: None,
            use_aot_cache: true,
            auto_restart: false,
            port: None,
            bind_address: None,
        }
    }
}

/// Where a set of official server files lives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HytaleServerFiles {
    /// The `Server` folder, holding [`SERVER_JAR`].
    pub server_dir: PathBuf,
    /// [`ASSETS_ZIP`].
    pub assets: PathBuf,
}

impl HytaleServerFiles {
    /// Finds the official server files at `path`, which may be the folder holding `Server/` and
    /// `Assets.zip` (a launcher install's game folder, or a download), or the `Server` folder
    /// itself.
    pub fn find(path: &Path) -> Option<Self> {
        let candidates = [
            (path.join(SERVER_DIR), path.join(ASSETS_ZIP)),
            (path.to_path_buf(), path.parent()?.join(ASSETS_ZIP)),
        ];
        candidates
            .into_iter()
            .find(|(server_dir, assets)| server_dir.join(SERVER_JAR).is_file() && assets.is_file())
            .map(|(server_dir, assets)| Self { server_dir, assets })
    }
}

/// The game folders of an official Hytale launcher install, release patchline first.
///
/// `data_roots` are the launcher's data folders to look in; [`official_data_roots`] gives the
/// default ones for this platform.
pub fn official_install_candidates(data_roots: &[PathBuf]) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for root in data_roots {
        for patchline in ["release", "pre-release"] {
            let game = root.join("install").join(patchline).join("package").join("game").join("latest");
            if HytaleServerFiles::find(&game).is_some() && !found.contains(&game) {
                found.push(game);
            }
        }
    }
    found
}

/// Where the official launcher keeps its data on this platform, including its Flatpak.
pub fn official_data_roots(home: &Path, data_dir: Option<&Path>) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if cfg!(target_os = "linux") {
        roots.push(
            data_dir
                .map(Path::to_path_buf)
                .unwrap_or_else(|| home.join(".local/share"))
                .join("Hytale"),
        );
        roots.push(home.join(".var/app/com.hypixel.HytaleLauncher/data/Hytale"));
    } else if let Some(data_dir) = data_dir {
        // %APPDATA% on Windows and Application Support on macOS
        roots.push(data_dir.join("Hytale"));
    }
    roots
}

/// The value of the server's `--bind` option for the configured address and port, or `None` to
/// leave the server's default: every address on [`DEFAULT_PORT`].
///
/// Checked against the official server on 2026-12-11: `127.0.0.1:5599` and `[::1]:5598` listen on
/// that one address, and a bare port listens on every IPv4 and IPv6 address.
pub fn bind_argument(configuration: &HytaleServerConfiguration) -> Option<String> {
    match (configuration.bind_address, configuration.port) {
        (None, None) => None,
        (None, Some(port)) => Some(port.to_string()),
        (Some(address), port) => Some(SocketAddr::new(address, port.unwrap_or(DEFAULT_PORT)).to_string()),
    }
}

/// The arguments to start the server with, for `java`, run in the `Server` folder.
///
/// `has_aot_cache` says whether the server folder has [`AOT_CACHE`].
pub fn launch_arguments(configuration: &HytaleServerConfiguration, has_aot_cache: bool) -> Vec<OsString> {
    let mut args: Vec<OsString> = Vec::new();

    if let Some(memory) = &configuration.memory
        && memory.enabled
    {
        args.push(format!("-Xms{}M", memory.min).into());
        args.push(format!("-Xmx{}M", memory.max).into());
    }

    if let Some(jvm_flags) = &configuration.jvm_flags
        && jvm_flags.enabled
    {
        let flags = shell_words::split(&jvm_flags.flags)
            .unwrap_or_else(|_| jvm_flags.flags.split_whitespace().map(str::to_string).collect());
        args.extend(flags.into_iter().map(OsString::from));
    }

    if configuration.use_aot_cache && has_aot_cache {
        args.push(format!("-XX:AOTCache={AOT_CACHE}").into());
    }

    args.push("-jar".into());
    args.push(SERVER_JAR.into());
    args.push("--assets".into());
    args.push(Path::new("..").join(ASSETS_ZIP).into_os_string());
    if let Some(bind) = bind_argument(configuration) {
        args.push("--bind".into());
        args.push(bind.into());
    }
    args
}

#[cfg(test)]
mod tests {
    use super::*;

    fn official_layout(root: &Path) {
        std::fs::create_dir_all(root.join(SERVER_DIR)).unwrap();
        std::fs::write(root.join(SERVER_DIR).join(SERVER_JAR), b"jar").unwrap();
        std::fs::write(root.join(ASSETS_ZIP), b"zip").unwrap();
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("pandora-hytale-{name}-{}", std::process::id()));
        _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn server_files_are_found_from_the_game_folder_or_the_server_folder() {
        let root = temp_dir("find");
        assert_eq!(HytaleServerFiles::find(&root), None);

        official_layout(&root);
        let expected = HytaleServerFiles {
            server_dir: root.join(SERVER_DIR),
            assets: root.join(ASSETS_ZIP),
        };
        assert_eq!(HytaleServerFiles::find(&root).as_ref(), Some(&expected));
        assert_eq!(HytaleServerFiles::find(&root.join(SERVER_DIR)).as_ref(), Some(&expected));

        // Both files are needed
        std::fs::remove_file(root.join(ASSETS_ZIP)).unwrap();
        assert_eq!(HytaleServerFiles::find(&root), None);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn official_installs_are_found_per_patchline() {
        let data = temp_dir("installs");
        let release = data.join("install/release/package/game/latest");
        let pre_release = data.join("install/pre-release/package/game/latest");
        official_layout(&release);
        assert_eq!(official_install_candidates(&[data.clone()]), vec![release.clone()]);

        official_layout(&pre_release);
        assert_eq!(official_install_candidates(&[data.clone(), data.clone()]), vec![release, pre_release]);
        std::fs::remove_dir_all(data).unwrap();
    }

    #[test]
    fn launches_the_jar_with_the_assets_beside_its_folder() {
        let args = launch_arguments(&HytaleServerConfiguration::default(), false);
        let args: Vec<_> = args.iter().map(|arg| arg.to_string_lossy().into_owned()).collect();
        let assets = Path::new("..").join(ASSETS_ZIP).to_string_lossy().into_owned();
        assert_eq!(args, ["-jar", SERVER_JAR, "--assets", assets.as_str()]);
    }

    #[test]
    fn memory_flags_and_the_aot_cache_come_before_the_jar() {
        let configuration = HytaleServerConfiguration {
            memory: Some(InstanceMemoryConfiguration {
                enabled: true,
                min: 2048,
                max: 6144,
            }),
            jvm_flags: Some(InstanceJvmFlagsConfiguration {
                enabled: true,
                flags: "-XX:+UseZGC -Dname=\"two words\"".into(),
            }),
            ..Default::default()
        };
        let args = launch_arguments(&configuration, true);
        let args: Vec<_> = args.iter().map(|arg| arg.to_string_lossy().into_owned()).collect();
        assert_eq!(
            &args[..6],
            [
                "-Xms2048M",
                "-Xmx6144M",
                "-XX:+UseZGC",
                "-Dname=two words",
                "-XX:AOTCache=HytaleServer.aot",
                "-jar"
            ]
        );

        // Turned off, or with no cache shipped, the cache isn't passed
        let without = launch_arguments(
            &HytaleServerConfiguration {
                use_aot_cache: false,
                ..configuration
            },
            true,
        );
        assert!(!without.iter().any(|arg| arg.to_string_lossy().starts_with("-XX:AOTCache")));
    }

    #[test]
    fn the_address_and_port_are_passed_as_bind() {
        let bind = |bind_address: Option<&str>, port: Option<u16>| {
            let configuration = HytaleServerConfiguration {
                bind_address: bind_address.map(|address| address.parse().unwrap()),
                port,
                ..Default::default()
            };
            let args: Vec<_> = launch_arguments(&configuration, false)
                .iter()
                .map(|arg| arg.to_string_lossy().into_owned())
                .collect();
            let at = args.iter().position(|arg| arg == "--bind");
            at.map(|at| {
                assert_eq!(at, args.len() - 2, "--bind comes after the jar's other options");
                args[at + 1].clone()
            })
        };
        assert_eq!(bind(None, None), None);
        assert_eq!(bind(None, Some(5599)).as_deref(), Some("5599"));
        assert_eq!(bind(Some("127.0.0.1"), Some(5599)).as_deref(), Some("127.0.0.1:5599"));
        assert_eq!(bind(Some("192.168.1.20"), None).as_deref(), Some("192.168.1.20:5520"));
        assert_eq!(bind(Some("::1"), Some(5598)).as_deref(), Some("[::1]:5598"));

        let saved = serde_json::to_value(HytaleServerConfiguration {
            bind_address: Some("::1".parse().unwrap()),
            port: Some(5598),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(saved["bind_address"], "::1");
        assert_eq!(saved["port"], 5598);
    }

    #[test]
    fn records_say_they_are_hytale_and_default_sensibly() {
        let saved = serde_json::to_string(&HytaleServerConfiguration::default()).unwrap();
        assert_eq!(saved, r#"{"game":"hytale"}"#);

        let loaded: HytaleServerConfiguration = serde_json::from_str("{}").unwrap();
        assert_eq!(loaded, HytaleServerConfiguration::default());
        assert!(!loaded.auto_restart);
        let enabled = HytaleServerConfiguration {
            auto_restart: true,
            ..loaded
        };
        let saved = serde_json::to_string(&enabled).unwrap();
        assert_eq!(serde_json::from_str::<HytaleServerConfiguration>(&saved).unwrap(), enabled);
    }
}
