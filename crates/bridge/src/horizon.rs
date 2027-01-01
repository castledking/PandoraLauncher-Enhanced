//! The official launcher owns Horizon's instances, authentication and server runtime.
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use schema::{
    content::ContentSource,
    content_label::ContentLabelEdit,
    instance::{InstanceJvmFlagsConfiguration, InstanceMemoryConfiguration},
    loader::Loader,
    server::ServerProperty,
};
use serde::{Deserialize, Serialize};
use ustr::Ustr;
use uuid::Uuid;

use crate::{
    instance::{
        ContentFolder, ContentSummary, ContentType, InstanceContentSummary, InstancePath, InstanceScreenshotSummary,
        InstanceServerSummary, InstanceStatus, InstanceWorldSummary,
    },
    message::QuickPlayLaunch,
    safe_path::SafePath,
    server_sync::SyncableMod,
};

/// Minecraft compatibility used for Horizon pack versions and server queries.
pub const GAME_VERSION: &str = "26.3";

/// Skyline installs a user wrapper even when the system command is installed.
/// Flatpak's own XDG_DATA_HOME points at a different, empty installation.
pub fn skyline_home() -> Option<PathBuf> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    let absolute = |key| std::env::var_os(key).map(PathBuf::from).filter(|p| p.is_absolute());
    let data = if crate::launcher::flatpak_id().is_some() {
        absolute("HOST_XDG_DATA_HOME")
    } else {
        absolute("XDG_DATA_HOME")
    };
    absolute("SKYLINE_HOME").or_else(|| {
        let home = directories::BaseDirs::new()?.home_dir().join(".local/share");
        let root = data.map(|d| d.join("skyline")).filter(|d| d.join("skyline").is_file());
        Some(root.unwrap_or_else(|| home.join("skyline")))
    })
}

#[derive(Clone, Default, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct PlayOptions {
    pub arguments: String,
    /// Refuse to play if another launcher has removed our wrapper.
    pub sandbox: bool,
    /// Keep the sandboxed game off the network.
    pub no_network: bool,
    /// For the JVMs that run Java mods. What's turned on goes in the environment.
    pub memory: Option<InstanceMemoryConfiguration>,
    pub jvm_flags: Option<InstanceJvmFlagsConfiguration>,
}

/// What a server is started with, which Pandora keeps, as Horizon has nowhere to.
#[derive(Clone, Default, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct ServerOptions {
    pub arguments: String,
    pub environment: String,
    pub memory: Option<InstanceMemoryConfiguration>,
    pub jvm_flags: Option<InstanceJvmFlagsConfiguration>,
    /// The instance its mods were last synced with, by its ID.
    pub linked_instance: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaunchSettings {
    pub environment: String,
    pub sandbox: bool,
    pub no_network: bool,
    pub hooks: LaunchHooks,
    /// Whether GameMode and MangoHud are there to be used.
    pub has_gamemode: bool,
    pub has_mangohud: bool,
}

/// What runs around an instance's game. A command that's empty isn't used.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LaunchHooks {
    pub pre_launch: String,
    /// The player's own, without the sandbox's.
    pub wrapper: String,
    pub post_exit: String,
    pub gamemode: bool,
    pub mangohud: bool,
    pub dedicated_gpu: bool,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Instance {
    pub id: String,
    pub name: String,
    pub home: PathBuf,
    /// `default` for the one Horizon starts with, `pack` for a modpack's, or else `own`.
    #[serde(default)]
    pub kind: String,
    /// The version it's pinned to. Without one it plays the newest installed.
    pub version: Option<String>,
    pub version_label: Option<String>,
    #[serde(default)]
    pub selected: bool,
    #[serde(default)]
    pub played_secs: u64,
    pub last_played_ms: Option<i64>,
    // Horizon can also manage ordinary Java clients. They use a different mod installer.
    pub java: Option<serde::de::IgnoredAny>,
}

impl Instance {
    /// The launcher's main profile can be renamed. Older launchers omit the kind.
    pub fn can_delete(&self) -> bool {
        self.kind != "default" && self.id != "horizon" && self.java.is_none()
    }

    /// Whether the version it plays, given that its launcher is Skyline's, is Skyline. That has
    /// Horizon's own versions as well, which don't run Java mods; Skyline is added to it as a build.
    pub fn plays_skyline(&self) -> bool {
        match &self.version {
            Some(version) => version.starts_with("imported-"),
            None => is_server(&self.id),
        }
    }

    /// Whether registry content can go in it. A modpack's content is the pack's own.
    pub fn takes_content(&self) -> bool {
        self.kind != "pack" && self.java.is_none()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Server {
    pub name: String,
    pub dir: PathBuf,
    pub phase: String,
    /// The version servers run, when it could be found out.
    #[serde(default)]
    pub version: Option<String>,
}

/// What an ID starts with when it's a server's, which is known by its folder.
const SERVER: &str = "server:";

/// Whether an ID, such as of what mods go into, is a server's.
pub fn is_server(id: &str) -> bool {
    id.starts_with(SERVER)
}

impl Server {
    pub fn id(&self) -> String {
        format!("{SERVER}{}", self.dir.display())
    }

    /// The server as something with a folder that mods go into, the way an instance is.
    pub fn place(&self) -> Instance {
        Instance {
            id: self.id(),
            name: self.name.clone(),
            home: self.dir.clone(),
            kind: "server".into(),
            version: self.version.clone(),
            version_label: None,
            selected: false,
            played_secs: 0,
            last_played_ms: None,
            java: None,
        }
    }

    pub fn status(&self) -> InstanceStatus {
        match self.phase.as_str() {
            "running" => InstanceStatus::Running,
            "starting" | "restarting" => InstanceStatus::Launching,
            "stopping" => InstanceStatus::Stopping,
            _ => InstanceStatus::NotRunning,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Mod,
    Resource,
    Shader,
    Modpack,
    /// Not in Horizon's registry, but on the sites Minecraft's come from.
    Datapack,
}

impl Kind {
    /// What the registry has.
    pub const ALL: [Self; 4] = [Self::Mod, Self::Resource, Self::Shader, Self::Modpack];
}

/// A project as the public registry lists it, before Horizon has checked it against an instance.
#[derive(Clone, Debug)]
pub struct Project {
    pub id: Arc<str>,
    pub title: Arc<str>,
    pub summary: Arc<str>,
    pub authors: Arc<str>,
    pub kind: Kind,
    /// Compiled into the game, with the player's own rights on the computer.
    pub native: bool,
    pub icon: Option<Arc<str>>,
    pub categories: Arc<[Arc<str>]>,
    /// The names, tags and author, lowercase, for searching.
    pub keywords: Arc<str>,
    pub downloads: u64,
    /// When the first and the latest version came out, as `YYYY-MM-DD`.
    pub published: Arc<str>,
    pub updated: Arc<str>,
}

impl Project {
    pub fn page(&self) -> String {
        format!("https://playhorizon.dev/mods/{}", self.id)
    }
}

/// What Horizon says about installing a project into one instance.
#[derive(Clone, Debug, Deserialize)]
pub struct Review {
    pub id: String,
    pub support: String,
    pub reason: Option<String>,
    pub built_for: Option<String>,
    #[serde(default)]
    pub about: Vec<String>,
}

impl Review {
    pub fn installable(&self) -> bool {
        matches!(self.support.as_str(), "Works" | "Partly")
    }
}

/// Something Horizon's own browser installed in an instance.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Installed {
    pub source: String,
    pub project: String,
    pub title: String,
    /// The version, as its author wrote it.
    pub number: String,
    /// Where it is in the instance's folder, such as `resourcepacks/name.zip`.
    pub file: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerAction {
    Start,
    Stop,
    Restart,
    Backup,
}

#[derive(Debug, Clone)]
pub enum Request {
    LaunchSettings {
        id: String,
        home: PathBuf,
    },
    SaveLaunchSettings {
        id: String,
        home: PathBuf,
        previous: LaunchSettings,
        environment: String,
        options: PlayOptions,
        hooks: LaunchHooks,
    },
    OpenLauncher,
    Instances,
    /// The installed versions. Horizon goes online for them, so the instances don't wait for this.
    Versions,
    SignIn(Option<Uuid>),
    CreateInstance {
        name: String,
        version: Option<String>,
    },
    SetVersion {
        id: String,
        version: String,
    },
    ImportBuild {
        path: PathBuf,
        base: String,
        trust_unsigned: bool,
    },
    RenameInstance {
        id: String,
        name: String,
    },
    /// Makes another instance with the version, settings, worlds and mods of this one.
    CopyInstance {
        id: String,
        name: String,
    },
    DeleteInstance {
        id: String,
        home: PathBuf,
    },
    /// Resolves once the game has exited. The modal action finishes when it has started, and
    /// cancelling it stops the preparations or the game.
    Play {
        instance: String,
        home: PathBuf,
        options: PlayOptions,
        /// Pandora's selected Microsoft account, for Horizon to play as.
        account: Option<Uuid>,
        /// The world or server to go to at once.
        quick_play: Option<QuickPlayLaunch>,
    },
    Servers,
    CreateServer {
        name: String,
        operator: String,
        accept_eula: bool,
        /// The installed version servers run when none is set up for them yet.
        version: Option<String>,
    },
    /// Runs a command on a running server, as typed in its console.
    ServerCommand {
        dir: PathBuf,
        command: String,
    },
    /// What a running server's `help` says, about the start of a command.
    ServerHelp {
        dir: PathBuf,
        about: String,
    },
    /// The settings in a server's `server.toml`.
    ServerSettings(PathBuf),
    SetServerSettings {
        dir: PathBuf,
        settings: Vec<ServerProperty>,
    },
    Manage {
        dir: PathBuf,
        action: ServerAction,
        /// The arguments of the game, and `NAME=value` lines, that it's started with.
        arguments: String,
        environment: String,
    },
    /// Takes a server off Horizon's list, leaving its folder alone.
    ForgetServer(PathBuf),
    /// A link that signs in to a running server's web panel, once.
    Panel(PathBuf),
    Registry,
    Installed(String),
    /// Removes what Horizon's browser installed.
    RemoveContent {
        instance: String,
        project: String,
    },
    /// Turns a mod Horizon's browser installed on or off. Packs can't be.
    SetModEnabled {
        instance: String,
        project: String,
        enabled: bool,
    },
    Review {
        instance: String,
        kind: Kind,
        project: String,
    },
    Install {
        instance: String,
        project: String,
        /// The player agreed to compile and run this project's native code.
        native: bool,
    },
}

pub enum Response {
    LaunchSettings(LaunchSettings),
    Instances {
        entries: Vec<Instance>,
        /// Whether the launcher that was found is Skyline's.
        skyline: bool,
    },
    /// Older launchers may not report installed versions.
    Versions(Option<Vec<String>>),
    Imported(String),
    /// What an instance or server that was made goes by: an ID, or a server's folder.
    Created {
        id: String,
        home: PathBuf,
    },
    Servers(Vec<Server>),
    ServerSettings(Vec<ServerProperty>),
    ServerHelp(Vec<String>),
    Registry(Arc<[Project]>),
    Installed(Vec<Installed>),
    Review(Review),
    Link(Arc<str>),
    /// Installed, except for native mods the player hasn't allowed in Horizon yet.
    NativeModsOff,
    Done,
}

/// A loader and Minecraft version whose Java mods Skyline runs. It sorts the jars it finds in an
/// instance's `mods` folder into a folder for each when the game starts.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SkylineMods {
    #[default]
    NeoForge121,
    Fabric121,
    Forge120,
    Fabric120,
    Forge1710,
}

impl SkylineMods {
    pub const ALL: [Self; 5] = [
        Self::NeoForge121,
        Self::Fabric121,
        Self::Forge120,
        Self::Fabric120,
        Self::Forge1710,
    ];

    pub fn loader(self) -> Loader {
        match self {
            Self::NeoForge121 => Loader::NeoForge,
            Self::Fabric121 | Self::Fabric120 => Loader::Fabric,
            Self::Forge120 | Self::Forge1710 => Loader::Forge,
        }
    }

    pub fn version(self) -> &'static str {
        match self {
            Self::NeoForge121 | Self::Fabric121 => "1.21.1",
            Self::Forge120 | Self::Fabric120 => "1.20.1",
            Self::Forge1710 => "1.7.10",
        }
    }

    pub fn name(self) -> String {
        format!("{} {}", self.loader().pretty_name(), self.version())
    }

    /// Only offer updates before the first launch if the jar identifies a single target.
    /// Fabric is used for two versions, so its metadata format alone isn't enough.
    pub fn pending(kind: &ContentType, filename: &str) -> Option<Self> {
        let target = match kind {
            ContentType::LegacyForge => Self::Forge1710,
            ContentType::Forge => Self::Forge120,
            ContentType::NeoForge => Self::NeoForge121,
            ContentType::Fabric => match (names_release(filename, "1.20"), names_release(filename, "1.21")) {
                (true, false) => Self::Fabric120,
                (false, true) => Self::Fabric121,
                _ => return None,
            },
            _ => return None,
        };
        (!names_another_version(filename, target.version())).then_some(target)
    }

    /// Where Skyline keeps the mods of this kind.
    pub fn folder(self) -> &'static str {
        match self {
            Self::NeoForge121 => "mods-java-neoforge-1.21.1",
            Self::Fabric121 => "mods-java-fabric-1.21.1",
            Self::Forge120 => "mods-java-forge-1.20.1",
            Self::Fabric120 => "mods-java-1.20.1",
            Self::Forge1710 => "mods-java-1.7.10",
        }
    }
}

/// The folders of Java mods that haven't been sorted yet. The second is used when `mods` already
/// has something else in it.
pub const UNSORTED_MODS: [&str; 2] = ["mods", "mods-unsorted"];

/// A file in one of an instance's content folders.
#[derive(Clone, Debug)]
pub struct Content {
    pub path: Arc<Path>,
    /// The loader and version Skyline has sorted it under.
    pub sorted: Option<SkylineMods>,
    /// The loader and Minecraft version its updates are looked for.
    pub loader: Loader,
    pub version: Ustr,
    pub summary: InstanceContentSummary,
}

impl Content {
    /// Where it is from the instance's folder, which says more than its content folder does.
    pub fn instance_path(&self, home: &Path) -> Option<InstancePath> {
        let relative = self.path.strip_prefix(home).ok()?;
        SafePath::from_std_path(relative).map(InstancePath::InDotMinecraft)
    }

    /// Whether it's a mod for this loader and version. One that hasn't been sorted yet goes by its
    /// own loader, and by the version in its file name when there is one.
    pub fn is_for(&self, loader: Loader, version: &str) -> bool {
        if let Some(sorted) = self.sorted {
            return sorted.loader() == loader && sorted.version() == version;
        }
        let kind = &self.summary.content_summary.extra;
        if let Some(target) = SkylineMods::pending(kind, &self.summary.filename) {
            return target.loader() == loader && target.version() == version;
        }
        let made_for = kind.mod_loader();
        made_for.is_none_or(|made_for| made_for == loader) && !names_another_version(&self.summary.filename, version)
    }
}

fn names_release(filename: &str, release: &str) -> bool {
    filename.match_indices(release).any(|(start, _)| {
        !filename[..start].ends_with(|c: char| c.is_ascii_digit())
            && !filename[start + release.len()..].starts_with(|c: char| c.is_ascii_digit())
    })
}

/// Whether a file name such as `create-1.20.1-6.0.jar` has a version Skyline runs, but not this one.
fn names_another_version(filename: &str, version: &str) -> bool {
    let mut named = false;
    for (marker, target) in [("1.20", "1.20.1"), ("1.21", "1.21.1"), ("1.7.10", "1.7.10")] {
        if names_release(filename, marker) {
            if target == version {
                return false;
            }
            named = true;
        }
    }
    named
}

/// What Pandora reads and changes in an instance's folder itself.
#[derive(Clone, Debug)]
pub enum FolderRequest {
    Worlds,
    Servers,
    MoveServer {
        from: usize,
        to: usize,
    },
    Screenshots,
    DeleteScreenshot(Arc<Path>),
    Content(ContentFolder),
    /// Finds out which projects the files are from, for their icons and updates.
    Identify(Vec<Content>),
    /// Each with the loader and version it's for.
    CheckUpdates(Vec<(Arc<ContentSummary>, Loader, Ustr)>),
    /// Installs the newer versions that were found.
    Update {
        folder: ContentFolder,
        packs: Vec<(Arc<Path>, [u8; 20])>,
    },
    /// Says which project files put there by hand are from.
    SetProject {
        hashes: Arc<[[u8; 20]]>,
        source: ContentSource,
    },
    SetEnabled {
        paths: Vec<Arc<Path>>,
        enabled: bool,
    },
    DeleteContent(Vec<Arc<Path>>),
    /// Puts files in a category or gives them a colour in the list.
    SetLabel {
        folder: ContentFolder,
        paths: Vec<Arc<Path>>,
        edit: ContentLabelEdit,
    },
    /// Copies datapacks from the instance's `datapacks` folder into one of its worlds.
    AddToWorld {
        datapacks: Vec<Arc<Path>>,
        world: Arc<Path>,
    },
    /// Whether Minecraft's EULA has been agreed to for a server, which it needs to start.
    Eula,
    AcceptEula(bool),
    /// What a server's mods need in order to match an instance's.
    PlanSync {
        instance: Arc<Path>,
    },
    Sync {
        instance: Arc<Path>,
        mods: Arc<[SyncableMod]>,
    },
}

pub enum FolderResponse {
    Worlds(Arc<[InstanceWorldSummary]>),
    Servers(Arc<[InstanceServerSummary]>),
    Screenshots(Arc<[InstanceScreenshotSummary]>),
    Content {
        files: Arc<[Content]>,
        /// The IDs of Horizon's own mods that are on.
        mods_on: Arc<[String]>,
    },
    /// Whether looking the files up found anything new.
    Identified(bool),
    Eula(bool),
    SyncPlan(Arc<[SyncableMod]>),
    Done,
}

#[cfg(test)]
mod skyline_tests {
    use super::{ContentType, SkylineMods};

    #[test]
    fn ambiguous_fabric_jars_wait_for_skyline_to_choose_the_game_version() {
        let pending = |name| SkylineMods::pending(&ContentType::Fabric, name);
        assert_eq!(pending("mod-1.7.2.jar"), None);
        assert_eq!(pending("mod-11.20-1.210.jar"), None);
        assert_eq!(pending("mod-1.20-1.21.jar"), None);
        assert_eq!(pending("mod-mc1.20.1-1.7.2.jar.disabled"), Some(SkylineMods::Fabric120));
        assert_eq!(pending("mod+1.21.1.jar"), Some(SkylineMods::Fabric121));
    }

    #[test]
    fn legacy_and_modern_forge_jars_use_different_targets() {
        assert_eq!(SkylineMods::pending(&ContentType::LegacyForge, "mod.jar"), Some(SkylineMods::Forge1710));
        assert_eq!(SkylineMods::pending(&ContentType::Forge, "mod.jar"), Some(SkylineMods::Forge120));
        assert_eq!(SkylineMods::pending(&ContentType::NeoForge, "mod-1.20.1.jar"), None);
    }
}
