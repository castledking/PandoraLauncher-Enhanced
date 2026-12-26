//! Loaders built on Fabric Loader. Fabric itself covers 1.14 and up; the others bring it to older
//! versions. Each has mappings of its own, so a mod made for one doesn't run on another even though
//! they all start the same way, and each publishes what it takes to launch it from a server that
//! answers like Fabric's.

use serde::Deserialize;
use ustr::Ustr;

use crate::{
    loader::{FABRIC_API_MODRINTH_ID, Loader},
    maven::MavenCoordinate,
    version::{
        GameLibrary, GameLibraryArtifact, GameLibraryDownloads, GameLibraryExtractOptions, GameLogging, JavaVersion,
        LaunchArgument, LaunchArgumentValue, LaunchArguments, MinecraftVersion, OsName,
    },
};

/// Where a loader built on Fabric Loader publishes its versions, and what it needs besides them.
#[derive(Debug, PartialEq, Eq)]
pub struct FabricMeta {
    pub loader: Loader,
    base: &'static str,
    loaders: &'static str,
    /// The Java runtime its mods are made for, when that is newer than the one the game asks for.
    java: Option<(&'static str, u32)>,
    /// What the loader's own launcher packs pass to Java on top of its profile.
    jvm_arguments: &'static [&'static str],
    /// Libraries those packs have that the profile leaves out, from Mojang's own repository.
    extra_libraries: &'static [&'static str],
    /// The mod most others for it build on, which is offered when an instance is made.
    pub api: Option<RecommendedMod>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecommendedMod {
    pub name: &'static str,
    pub modrinth_project_id: &'static str,
}

const FABRIC: FabricMeta = FabricMeta {
    loader: Loader::Fabric,
    base: "https://meta.fabricmc.net/v2/versions",
    loaders: "loader",
    java: None,
    jvm_arguments: &[],
    extra_libraries: &[],
    api: Some(RecommendedMod {
        name: "Fabric API",
        modrinth_project_id: FABRIC_API_MODRINTH_ID,
    }),
};

/// The version Babric is for. Its own list, [`FabricMeta::games_url`], decides what is offered; this
/// is for telling its instances from Fabric's where only the name of the latter is given.
pub const BABRIC_VERSION: &str = "b1.7.3";

/// From <https://github.com/babric/prism-instance>, the instance Babric itself publishes.
const BABRIC: FabricMeta = FabricMeta {
    loader: Loader::Babric,
    base: "https://meta.babric.glass-launcher.net/v2/versions",
    loaders: "loader",
    java: Some(("java-runtime-delta", 21)),
    jvm_arguments: &["-Dsun.java2d.uiScale=1", "-Dapple.awt.application.appearance=system"],
    // Part of Guava, which fails on its futures and caches without it
    extra_libraries: &["com.google.guava:failureaccess:1.0.1"],
    api: Some(RecommendedMod {
        name: "StationAPI",
        modrinth_project_id: "472oW63Q",
    }),
};

// Ornithe Gen 2 and Legacy Fabric publish different intermediary mappings.
// Keep the metadata caches distinct even where the loader binaries coincide.
const ORNITHE_FABRIC: FabricMeta = FabricMeta {
    loader: Loader::OrnitheFabric,
    base: "https://meta.ornithemc.net/v3/versions/gen2",
    loaders: "fabric-loader",
    java: Some(("java-runtime-delta", 21)),
    jvm_arguments: &["-Dsun.java2d.uiScale=1"],
    extra_libraries: &[],
    api: None,
};

const ORNITHE_QUILT: FabricMeta = FabricMeta {
    loader: Loader::OrnitheQuilt,
    loaders: "quilt-loader",
    ..ORNITHE_FABRIC
};

const LEGACY_FABRIC: FabricMeta = FabricMeta {
    loader: Loader::LegacyFabric,
    base: "https://meta.legacyfabric.net/v2/versions",
    api: None,
    ..FABRIC
};

impl Loader {
    /// Where this loader's versions come from, if it is built on Fabric Loader.
    pub fn fabric_meta(self) -> Option<&'static FabricMeta> {
        match self {
            Loader::Fabric => Some(&FABRIC),
            Loader::Babric => Some(&BABRIC),
            Loader::OrnitheFabric => Some(&ORNITHE_FABRIC),
            Loader::OrnitheQuilt => Some(&ORNITHE_QUILT),
            Loader::LegacyFabric => Some(&LEGACY_FABRIC),
            Loader::Forge | Loader::NeoForge | Loader::Paper | Loader::Vanilla => None,
        }
    }

    /// Whether this is one of the loaders that bring Fabric Loader to versions from before Fabric.
    pub fn is_legacy_fabric_family(self) -> bool {
        self != Loader::Fabric && self.fabric_meta().is_some()
    }
}

impl FabricMeta {
    pub fn base(&self) -> &'static str {
        self.base
    }

    pub fn loaders_url(&self) -> String {
        format!("{}/{}", self.base, self.loaders)
    }

    pub fn games_url(&self) -> String {
        format!("{}/game", self.base)
    }

    pub fn profile_url(&self, minecraft_version: &str, loader_version: &str, server: bool) -> String {
        let side = if server { "server" } else { "profile" };
        format!("{}/{}/{minecraft_version}/{loader_version}/{side}/json", self.base, self.loaders)
    }

    /// A server that downloads what it needs by itself the first time it runs.
    pub fn server_launcher_url(
        &self,
        minecraft_version: &str,
        loader_version: &str,
        installer_version: &str,
    ) -> String {
        format!(
            "{}/{}/{minecraft_version}/{loader_version}/{installer_version}/server/jar",
            self.base, self.loaders
        )
    }

    pub fn installers_url(&self) -> String {
        format!("{}/installer", self.base)
    }
}

/// The Minecraft versions a loader is made for, newest first.
#[derive(Deserialize, Debug)]
pub struct FabricGameVersions(pub Vec<FabricGameVersion>);

#[derive(Deserialize, Debug)]
pub struct FabricGameVersion {
    pub version: Ustr,
}

impl FabricGameVersions {
    pub fn contains(&self, minecraft_version: &str) -> bool {
        self.0.iter().any(|game| game.version == minecraft_version)
    }
}

/// How to launch one loader version on one Minecraft version, on top of what Mojang gives for it.
#[derive(Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct FabricProfile {
    pub main_class: Ustr,
    pub arguments: Option<LaunchArguments>,
    pub libraries: Vec<FabricProfileLibrary>,
    pub logging: Option<GameLogging>,
}

#[derive(Deserialize, Debug)]
pub struct FabricProfileLibrary {
    pub name: Ustr,
    /// The repository to get it from when it doesn't list its downloads.
    pub url: Option<Ustr>,
    pub sha1: Option<Ustr>,
    pub size: Option<u32>,
    pub downloads: Option<GameLibraryDownloads>,
    pub natives: Option<std::collections::HashMap<OsName, Ustr>>,
    pub extract: Option<GameLibraryExtractOptions>,
}

impl FabricProfileLibrary {
    /// None for one that doesn't say where to get it.
    fn to_game_library(&self) -> Option<GameLibrary> {
        let downloads = match (&self.downloads, self.url) {
            (Some(downloads), _) => downloads.clone(),
            (None, Some(repository)) => return Some(from_repository(&self.name, &repository, self.sha1, self.size)),
            (None, None) => return None,
        };
        Some(GameLibrary {
            downloads,
            name: self.name,
            rules: None,
            natives: self.natives.clone(),
            extract: self.extract.clone(),
        })
    }
}

const MOJANG_LIBRARIES: &str = "https://libraries.minecraft.net";

fn from_repository(name: &str, repository: &str, sha1: Option<Ustr>, size: Option<u32>) -> GameLibrary {
    let path = MavenCoordinate::create(name).artifact_path();
    GameLibrary {
        downloads: GameLibraryDownloads {
            artifact: Some(GameLibraryArtifact {
                url: format!("{}/{path}", repository.trim_end_matches('/')).into(),
                path: path.into(),
                sha1,
                size,
            }),
            classifiers: None,
        },
        name: name.into(),
        rules: None,
        natives: None,
        extract: None,
    }
}

/// `group:artifact` of a library, which is what makes two of them versions of the same thing.
fn library_key(name: &str) -> &str {
    name.match_indices(':').nth(1).map_or(name, |(end, _)| &name[..end])
}

/// Mojang's own launch code for old versions, and the ASM that comes with it. Fabric Loader brings a
/// newer ASM, split into parts, and won't start with two of them around.
const REPLACED_BY_FABRIC_LOADER: [&str; 2] = ["net.minecraft:launchwrapper", "org.ow2.asm:asm-all"];

impl FabricProfile {
    /// The version to launch: Mojang's, with the loader's libraries in place of the ones it has its
    /// own version of. Which of the two is newer doesn't matter, as the loader is tested with its own.
    pub fn apply_to(&self, meta: &FabricMeta, vanilla: &MinecraftVersion) -> MinecraftVersion {
        let mut version = vanilla.clone();

        version.libraries.retain(|library| {
            let key = library_key(&library.name);
            !REPLACED_BY_FABRIC_LOADER.contains(&key)
                && !self.libraries.iter().any(|replacement| library_key(&replacement.name) == key)
        });
        version
            .libraries
            .extend(self.libraries.iter().filter_map(FabricProfileLibrary::to_game_library));
        version.libraries.extend(
            meta.extra_libraries
                .iter()
                .map(|name| from_repository(name, MOJANG_LIBRARIES, None, None)),
        );
        version.main_class = self.main_class;

        let (game, jvm) = match &self.arguments {
            Some(arguments) => (&*arguments.game, &*arguments.jvm),
            None => (&[][..], &[][..]),
        };
        let extra_jvm = meta.jvm_arguments.iter().map(|argument| single(argument)).chain(jvm.iter().cloned());
        version.arguments = Some(match &vanilla.arguments {
            Some(arguments) => LaunchArguments {
                game: arguments.game.iter().chain(game).cloned().collect(),
                jvm: arguments.jvm.iter().cloned().chain(extra_jvm).collect(),
            },
            // Up to 1.12.2 a version only has arguments for the game itself, which stay next to these
            // unless the profile brings its own
            None => {
                if !game.is_empty() {
                    version.minecraft_arguments = None;
                }
                let mut jvm: Vec<LaunchArgument> = extra_jvm.collect();
                if !jvm.iter().any(|argument| is_single(argument, "-cp")) {
                    jvm.extend(["-Djava.library.path=${natives_directory}", "-cp", "${classpath}"].map(single));
                }
                LaunchArguments {
                    game: game.into(),
                    jvm: jvm.into(),
                }
            },
        });
        if let Some(logging) = &self.logging {
            version.logging = Some(logging.clone());
        }
        if let Some((component, major_version)) = meta.java {
            version.java_version = Some(JavaVersion {
                component: component.into(),
                major_version,
            });
        }
        version
    }
}

fn single(argument: &str) -> LaunchArgument {
    LaunchArgument::Single(LaunchArgumentValue::Single(argument.into()))
}

fn is_single(argument: &LaunchArgument, expected: &str) -> bool {
    matches!(argument, LaunchArgument::Single(LaunchArgumentValue::Single(argument)) if argument == expected)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vanilla(libraries: &str, arguments: &str) -> MinecraftVersion {
        let download = r#"{"sha1":"0","size":1,"url":"https://example.com/client.jar"}"#;
        serde_json::from_str(&format!(
            r#"{{"assetIndex":{{"id":"pre-1.6","sha1":"0","size":1,"totalSize":1,"url":"https://example.com"}},
            "assets":"pre-1.6","downloads":{{"client":{download}}},"id":"b1.7.3",{arguments},
            "javaVersion":{{"component":"jre-legacy","majorVersion":8}},"libraries":[{libraries}],
            "mainClass":"net.minecraft.launchwrapper.Launch","minimumLauncherVersion":7,
            "releaseTime":"2011-07-08T00:00:00+00:00","time":"2011-07-08T00:00:00+00:00","type":"old_beta"}}"#
        ))
        .unwrap()
    }

    fn library(name: &str) -> String {
        format!(r#"{{"downloads":{{}},"name":"{name}"}}"#)
    }

    fn names(version: &MinecraftVersion) -> Vec<&str> {
        version.libraries.iter().map(|library| library.name.as_str()).collect()
    }

    fn arguments(arguments: &[LaunchArgument]) -> Vec<&str> {
        arguments
            .iter()
            .map(|argument| match argument {
                LaunchArgument::Single(LaunchArgumentValue::Single(argument)) => argument.as_str(),
                _ => panic!("unexpected argument"),
            })
            .collect()
    }

    #[test]
    fn a_profile_replaces_the_libraries_and_arguments_it_has_its_own_of() {
        let vanilla = vanilla(
            &[
                "net.minecraft:launchwrapper:1.5",
                "org.ow2.asm:asm-all:4.1",
                "net.java.jinput:jinput:2.0.5",
                "org.lwjgl.lwjgl:lwjgl:2.9.0",
                "org.lwjgl.lwjgl:lwjgl:2.9.1-nightly-20130708-debug3",
                "org.lwjgl.lwjgl:lwjgl-platform:2.9.0",
            ]
            .map(library)
            .join(","),
            r#""minecraftArguments":"${auth_player_name} ${auth_session}""#,
        );
        let profile: FabricProfile = serde_json::from_str(
            r#"{"id":"fabric-loader-0.20.1-b1.7.3","mainClass":"KnotClient",
            "arguments":{"game":["${auth_player_name}"],"jvm":["-DFabricMcEmu= net.minecraft.client.main.Main ","-cp","${classpath}"]},
            "libraries":[
                {"name":"org.ow2.asm:asm:9.10.1","url":"https://maven.fabricmc.net/","sha1":"ada","size":126151,"md5":"x"},
                {"name":"babric:intermediary-upstream:b1.7.3","url":"https://maven.glass-launcher.net/babric"},
                {"name":"org.lwjgl.lwjgl:lwjgl:2.9.4-babric.1","url":"https://maven.glass-launcher.net/babric/",
                 "downloads":{"artifact":{"path":"a.jar","url":"https://example.com/a.jar","size":3,"sha1":"b"}}}]}"#,
        )
        .unwrap();

        let version = profile.apply_to(Loader::Babric.fabric_meta().unwrap(), &vanilla);
        assert_eq!(
            names(&version),
            [
                "net.java.jinput:jinput:2.0.5",
                "org.lwjgl.lwjgl:lwjgl-platform:2.9.0",
                "org.ow2.asm:asm:9.10.1",
                "babric:intermediary-upstream:b1.7.3",
                "org.lwjgl.lwjgl:lwjgl:2.9.4-babric.1",
                "com.google.guava:failureaccess:1.0.1",
            ]
        );
        let intermediary = version.libraries[3].downloads.artifact.as_ref().unwrap();
        assert_eq!(
            intermediary.url,
            "https://maven.glass-launcher.net/babric/babric/intermediary-upstream/b1.7.3/intermediary-upstream-b1.7.3.jar"
        );
        assert_eq!(version.libraries[4].downloads.artifact.as_ref().unwrap().path, "a.jar");
        assert_eq!(version.main_class, "KnotClient");
        assert_eq!(version.java_version.unwrap().component, "java-runtime-delta");
        assert_eq!(version.minecraft_arguments, None);
        let launch = version.arguments.unwrap();
        assert_eq!(arguments(&launch.game), ["${auth_player_name}"]);
        assert_eq!(
            arguments(&launch.jvm),
            [
                "-Dsun.java2d.uiScale=1",
                "-Dapple.awt.application.appearance=system",
                "-DFabricMcEmu= net.minecraft.client.main.Main ",
                "-cp",
                "${classpath}",
            ]
        );
    }

    #[test]
    fn a_profile_without_arguments_leaves_those_of_the_game() {
        let profile: FabricProfile = serde_json::from_str(
            r#"{"mainClass":"KnotClient","libraries":[],"arguments":{"game":[],"jvm":["-Da=b"]}}"#,
        )
        .unwrap();
        let meta = Loader::Babric.fabric_meta().unwrap();

        let old = profile.apply_to(meta, &vanilla("", r#""minecraftArguments":"${auth_player_name}""#));
        assert_eq!(old.minecraft_arguments.unwrap(), "${auth_player_name}");
        let launch = old.arguments.unwrap();
        assert!(launch.game.is_empty());
        assert_eq!(
            arguments(&launch.jvm)[2..],
            [
                "-Da=b",
                "-Djava.library.path=${natives_directory}",
                "-cp",
                "${classpath}"
            ]
        );

        let newer = profile.apply_to(meta, &vanilla("", r#""arguments":{"game":["--demo"],"jvm":["-cp","x"]}"#));
        let launch = newer.arguments.unwrap();
        assert_eq!(arguments(&launch.game), ["--demo"]);
        assert_eq!(arguments(&launch.jvm)[..2], ["-cp", "x"]);
        assert_eq!(arguments(&launch.jvm).len(), 5);
    }
}
