use std::{
    collections::BTreeMap,
    ffi::OsString,
    path::{Path, PathBuf},
    sync::{Arc, atomic::AtomicU8},
};

use schema::{
    backend_config::{BackendConfig, LaunchHooks, ProxyConfig, ResourceLimits, ServerDefaults},
    content::ContentSourceOrigin,
    content_label::ContentLabelEdit,
    instance::{
        InstanceConfiguration, InstanceJavaRuntimeConfiguration, InstanceJvmBinaryConfiguration,
        InstanceJvmFlagsConfiguration, InstanceLinuxWrapperConfiguration, InstanceMemoryConfiguration,
        InstanceSystemLibrariesConfiguration, InstanceWrapperCommandConfiguration, UpdateChannel,
    },
    loader::Loader,
    minecraft_profile::{MinecraftProfileCape, SkinVariant},
    pandora_update::{ReleaseNotes, UpdatePrompt},
    quickplay::QuickplayPreset,
    server::{ServerPlatform, ServerProperty},
    server_list::{ServerListAddOutcome, ServerListEntry, ServerListFile},
    unique_bytes::UniqueBytes,
};
use ustr::Ustr;
use uuid::Uuid;

use crate::{
    account::Account,
    capes::{
        CapeFile, CapeFileError, CapeSearch, CapeSource, CapesResult, CommunityCape, CommunityCapes, ReportReason,
    },
    game_output::GameOutputLogLevel,
    hytale::{
        HytaleConfigRevision, HytaleContentQuery, HytaleContentResults, HytaleModChange, HytaleModList,
        HytaleModUpdate, HytalePropertiesPatch, HytaleServerId, HytaleServerPropertiesFile, HytaleServerSettings,
        HytaleServerSummary,
    },
    hytale_character::{HytaleAccountState, HytaleCharacter},
    import::{ImportFromOtherLauncherJob, OtherLauncher},
    install::ContentInstall,
    instance::{
        ContentFolder, InstanceContentID, InstanceContentSummary, InstanceID, InstancePlaytime,
        InstanceScreenshotSummary, InstanceServerSummary, InstanceStatus, InstanceWorldSummary,
    },
    java_runtime::JavaRuntimeEntry,
    manual_download::ManualCurseforgeDownloadRequest,
    meta::{MetadataRequest, MetadataResult},
    modal_action::ModalAction,
    notify_signal::KeepAliveNotifySignalHandle,
    server_sync::ServerSyncPlan,
    storage::{Download, StorageUsage},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportFormat {
    Zip,
    Modrinth,
    Curseforge,
}

#[derive(Debug, Clone)]
pub struct ExportModrinthOptions {
    pub name: Arc<str>,
    pub version: Arc<str>,
    pub summary: Option<Arc<str>>,
}

#[derive(Debug, Clone)]
pub struct ExportCurseforgeOptions {
    pub name: Arc<str>,
    pub version: Arc<str>,
    pub author: Option<Arc<str>>,
    pub recommended_ram: Option<u32>,
}

#[derive(Debug, Clone)]
pub struct ExportOptions {
    pub include_saves: bool,
    pub include_mods: bool,
    pub include_resourcepacks: bool,
    pub include_shaders: bool,
    pub include_configs: bool,
    pub include_screenshots: bool,
    pub include_backups: bool,
    pub include_logs: bool,
    pub include_cache: bool,
    pub include_synced: bool,
    pub modrinth: ExportModrinthOptions,
    pub curseforge: ExportCurseforgeOptions,
}

pub enum MessageToBackend {
    RequestMetadata {
        request: MetadataRequest,
        force_reload: bool,
    },
    CreateInstance {
        name: Ustr,
        version: Ustr,
        loader: Loader,
        icon: Option<EmbeddedOrRaw>,
        group: Option<Arc<str>>,
    },
    DeleteInstance {
        id: InstanceID,
    },
    DuplicateInstance {
        id: InstanceID,
        name: Ustr,
        /// Minecraft version to move the copy to, swapping its content for builds made for that
        /// version. `None` keeps the version of the original.
        version: Option<Ustr>,
        modal_action: ModalAction,
    },
    ExportInstance {
        id: InstanceID,
        format: ExportFormat,
        options: ExportOptions,
        output: PathBuf,
        modal_action: ModalAction,
    },
    /// The same for a Horizon instance, which is known by its folder. Always a zip.
    ExportHorizon {
        home: PathBuf,
        options: ExportOptions,
        output: PathBuf,
        modal_action: ModalAction,
    },
    RenameInstance {
        id: InstanceID,
        name: Ustr,
    },
    SetInstanceMinecraftVersion {
        id: InstanceID,
        version: Ustr,
    },
    SetInstanceLoader {
        id: InstanceID,
        loader: Loader,
    },
    SetInstanceUpdateChannel {
        id: InstanceID,
        update_channel: UpdateChannel,
    },
    SetInstancePreferredAccount {
        id: InstanceID,
        account: Option<Uuid>,
    },
    SetInstancePreferredLoaderVersion {
        id: InstanceID,
        loader_version: Option<&'static str>,
    },
    SetInstanceDisableFileSyncing {
        id: InstanceID,
        disable_file_syncing: bool,
    },
    SetInstanceSandboxing {
        id: InstanceID,
        sandbox: bool,
    },
    SetInstanceSandboxNetworkAccess {
        id: InstanceID,
        sandbox_network_access: bool,
    },
    SetInstanceJarMods {
        id: InstanceID,
        enabled: bool,
    },
    SetInstanceOldSkins {
        id: InstanceID,
        old_skins: bool,
    },
    SetInstanceSkipIntegrityChecks {
        id: InstanceID,
        skip_integrity_checks: bool,
    },
    SetInstanceMemory {
        id: InstanceID,
        memory: InstanceMemoryConfiguration,
    },
    SetInstanceWrapperCommand {
        id: InstanceID,
        wrapper_command: InstanceWrapperCommandConfiguration,
    },
    SetInstanceLaunchHooks {
        id: InstanceID,
        pre_launch: InstanceWrapperCommandConfiguration,
        post_exit: InstanceWrapperCommandConfiguration,
    },
    SetInstanceJvmFlags {
        id: InstanceID,
        jvm_flags: InstanceJvmFlagsConfiguration,
    },
    SetInstanceJvmBinary {
        id: InstanceID,
        jvm_binary: InstanceJvmBinaryConfiguration,
    },
    SetInstanceJavaRuntime {
        id: InstanceID,
        java_runtime: InstanceJavaRuntimeConfiguration,
    },
    SetInstanceLinuxWrapper {
        id: InstanceID,
        linux_wrapper: InstanceLinuxWrapperConfiguration,
    },
    SetInstanceSystemLibraries {
        id: InstanceID,
        system_libraries: InstanceSystemLibrariesConfiguration,
    },
    SetInstanceIcon {
        id: InstanceID,
        icon: Option<EmbeddedOrRaw>,
    },
    KillInstance {
        id: InstanceID,
    },
    StartInstanceByName {
        name: String,
        quick_play: Option<QuickPlayLaunch>,
    },
    StartInstance {
        id: InstanceID,
        quick_play: Option<QuickPlayLaunch>,
        live_game_output: Option<tokio::sync::oneshot::Sender<tokio::sync::mpsc::UnboundedReceiver<GameOutputMsg>>>,
        modal_action: ModalAction,
    },
    /// Sets up the Vanilla, Performance and Expanded instances in the Pandora group, carrying the
    /// old hidden quickplay instance over as whichever preset it was last switched to.
    ///
    /// Answers whether they were set up, so the frontend can try again on a later start when the
    /// version manifest couldn't be fetched.
    CreatePresetInstances {
        legacy_preset: QuickplayPreset,
        result: tokio::sync::oneshot::Sender<bool>,
    },
    RequestLoadWorlds {
        id: InstanceID,
    },
    /// Reads a file dropped onto the launcher: what it is, and the project it's a build of.
    InspectDroppedFile {
        path: Arc<Path>,
        channel: tokio::sync::oneshot::Sender<Result<crate::dropped::DroppedFileInfo, Arc<str>>>,
    },
    /// Looks up a project from what someone typed: a Modrinth or CurseForge page URL, a Modrinth
    /// slug or ID, or a CurseForge project ID.
    ResolveProject {
        input: Arc<str>,
        channel: tokio::sync::oneshot::Sender<Result<crate::dropped::ResolvedProject, Arc<str>>>,
    },
    /// Searches Modrinth and CurseForge for projects matching a name, link, or project ID.
    SearchProjects {
        query: Arc<str>,
        channel: tokio::sync::oneshot::Sender<Result<Arc<[crate::dropped::ResolvedProject]>, Arc<str>>>,
    },
    /// Installs dropped files, making the instance or server first if they're going into a new one.
    InstallDroppedFiles {
        files: Arc<[crate::dropped::DroppedFile]>,
        target: crate::dropped::DropTarget,
        modal_action: ModalAction,
    },
    /// Records content added by hand as coming from a project, so it gets that project's icon and
    /// update checks.
    SetContentProject {
        id: InstanceID,
        content_folder: ContentFolder,
        hashes: Arc<[[u8; 20]]>,
        source: schema::content::ContentSource,
    },
    /// Copies a datapack from a client instance's datapacks folder into one of its worlds.
    AddDatapackToWorld {
        id: InstanceID,
        datapack: Arc<Path>,
        world: Arc<Path>,
    },
    RequestLoadServers {
        id: InstanceID,
    },
    RequestLoadScreenshots {
        id: InstanceID,
    },
    DeleteScreenshots {
        id: InstanceID,
        path: Arc<Path>,
    },
    ReorderServers {
        id: InstanceID,
        from_index: usize,
        to_index: usize,
    },
    RequestLoadContentFolder {
        id: InstanceID,
        content_folder: ContentFolder,
    },
    SetContentEnabled {
        id: InstanceID,
        content_ids: Vec<InstanceContentID>,
        enabled: bool,
    },
    SetContentChildEnabled {
        id: InstanceID,
        content_id: InstanceContentID,
        child_id: Option<Arc<str>>,
        child_name: Option<Arc<str>>,
        child_filename: Arc<str>,
        disabled_default: bool,
        enabled: bool,
    },
    DownloadContentChildren {
        id: InstanceID,
        content_id: InstanceContentID,
        modal_action: ModalAction,
    },
    DeleteContent {
        id: InstanceID,
        content_ids: Vec<InstanceContentID>,
    },
    /// Changes the category or highlight colour of some content. Only ever touches the content's
    /// auxiliary file, so it is allowed while the instance is running.
    SetContentLabel {
        id: InstanceID,
        content_ids: Vec<InstanceContentID>,
        edit: ContentLabelEdit,
    },
    /// As [`MessageToBackend::SetContentLabel`], for one of a modpack's own files. `child_keys` are
    /// from [`schema::content_label::child_label_keys`].
    SetContentChildLabel {
        id: InstanceID,
        content_id: InstanceContentID,
        child_keys: Arc<[Arc<str>]>,
        edit: ContentLabelEdit,
    },
    InstallContent {
        content: ContentInstall,
        modal_action: ModalAction,
    },
    CreateInstanceFromFile {
        file: PathBuf,
        modal_action: ModalAction,
    },
    DownloadAllMetadata,
    UpdateCheck {
        instance: InstanceID,
        modal_action: ModalAction,
    },
    UpdateContent {
        instance: InstanceID,
        content_ids: Vec<InstanceContentID>,
        modal_action: ModalAction,
    },
    UnzipModpack {
        id: InstanceID,
        content_id: InstanceContentID,
        modal_action: ModalAction,
    },
    AssociateSource {
        instance_id: InstanceID,
        ids: Vec<InstanceContentID>,
        origin: ContentSourceOrigin,
    },
    Sleep5s,
    ReadLog {
        source: LogSource,
        path: Arc<Path>,
        send: tokio::sync::mpsc::Sender<Arc<str>>,
    },
    GetLogFiles {
        source: LogSource,
        channel: tokio::sync::oneshot::Sender<LogFiles>,
    },
    GetImportFromOtherLauncherJob {
        channel: tokio::sync::oneshot::Sender<Option<ImportFromOtherLauncherJob>>,
        launcher: OtherLauncher,
        path: Arc<Path>,
    },
    GetSyncState {
        channel: tokio::sync::oneshot::Sender<SyncState>,
    },
    GetBackendConfiguration {
        channel: tokio::sync::oneshot::Sender<BackendConfig>,
    },
    SetLaunchDefaults {
        memory: Option<InstanceMemoryConfiguration>,
        jvm_flags: Option<InstanceJvmFlagsConfiguration>,
        jvm_binary: Option<InstanceJvmBinaryConfiguration>,
        java_runtime: Option<InstanceJavaRuntimeConfiguration>,
    },
    /// Replaces the players and settings every new server starts with.
    SetServerDefaults {
        defaults: ServerDefaults,
    },
    /// Whether mods may be added, removed and toggled while an instance is running. Changes made
    /// outside the launcher (straight into the live mods folder) are still wiped when it stops.
    SetAllowModifyWhileRunning {
        value: bool,
    },
    /// Whether new instances start with the sandbox enabled.
    SetSandboxByDefault {
        value: bool,
    },
    /// Commands run around every instance that doesn't have its own.
    SetLaunchHooks {
        hooks: LaunchHooks,
    },
    SetResourceLimits {
        limits: ResourceLimits,
    },
    GetStorageUsage {
        channel: tokio::sync::oneshot::Sender<StorageUsage>,
    },
    /// Lists the content the launcher keeps a copy of, and which instances use it.
    GetDownloads {
        channel: tokio::sync::oneshot::Sender<Arc<[Download]>>,
    },
    /// Deletes one download, unless an instance uses it. Answers with how many bytes that freed.
    DeleteDownload {
        hash: [u8; 20],
        channel: tokio::sync::oneshot::Sender<Result<u64, Arc<str>>>,
    },
    /// Deletes the downloads that no instance uses. Answers with how many bytes that freed.
    ClearUnusedContent {
        channel: tokio::sync::oneshot::Sender<Result<u64, Arc<str>>>,
    },
    /// Deletes what is only kept to save downloading it again. Answers with how many bytes that freed.
    ClearCache {
        channel: tokio::sync::oneshot::Sender<u64>,
    },
    /// Copies the launcher's own files into the backups folder.
    BackUpAppData {
        /// Answers with the backup if the user asked for one. Without it, this is the one made as
        /// the launcher starts, which is skipped if there's no need for it.
        channel: Option<tokio::sync::oneshot::Sender<Result<Arc<Path>, Arc<str>>>>,
    },
    /// Writes a ZIP file for whoever looks into a problem.
    ExportDebugInfo {
        output: PathBuf,
        channel: tokio::sync::oneshot::Sender<Result<(), Arc<str>>>,
    },
    /// The Java runtimes Mojang publishes for this platform, for the runtime override
    /// picker. Answers with every runtime rather than an error, since having none is not
    /// a failure worth reporting.
    GetJavaRuntimes {
        channel: tokio::sync::oneshot::Sender<Vec<JavaRuntimeEntry>>,
    },
    /// Looks for a launcher update now, as the launcher was brought up. Skipped if one was looked
    /// for within the last minute.
    CheckForUpdates,
    /// The notes of every release, newest first.
    GetReleaseNotes {
        channel: tokio::sync::oneshot::Sender<Result<Arc<[ReleaseNotes]>, Arc<str>>>,
    },
    SetSyncing {
        target: Arc<str>,
        is_file: bool,
        value: bool,
    },
    // Servers
    CreateServerInstance {
        name: Ustr,
        version: Ustr,
        platform: ServerPlatform,
        eula_accepted: bool,
        group: Option<Arc<str>>,
        /// Client instance to generate the server from, if any.
        generate_from: Option<InstanceID>,
        /// A jar to run instead of downloading one for the platform. Copied into the server.
        custom_jar: Option<PathBuf>,
        modal_action: ModalAction,
    },
    StartServer {
        id: InstanceID,
        modal_action: ModalAction,
    },
    StopServer {
        id: InstanceID,
    },
    RestartServer {
        id: InstanceID,
        modal_action: ModalAction,
    },
    SendServerCommand {
        id: InstanceID,
        command: Arc<str>,
    },
    /// What a running server's `help` says, about the start of a command or with nothing about all of
    /// them. It doesn't show in the console.
    AskServerHelp {
        id: InstanceID,
        about: Arc<str>,
        channel: tokio::sync::oneshot::Sender<Vec<String>>,
    },
    /// The names a server's commands take, for completing them.
    GetServerNames {
        source: LogSource,
        channel: tokio::sync::oneshot::Sender<ServerNames>,
    },
    SubscribeServerConsole {
        id: InstanceID,
        channel:
            tokio::sync::oneshot::Sender<(Vec<GameOutputMsg>, tokio::sync::mpsc::UnboundedReceiver<GameOutputMsg>)>,
    },
    GetServerProperties {
        id: InstanceID,
        channel: tokio::sync::oneshot::Sender<Vec<ServerProperty>>,
    },
    /// The entries of one of a server's own list files, read fresh. The file is created if
    /// it isn't there yet, so a server that has never run can still be listed and edited.
    GetServerList {
        id: InstanceID,
        file: ServerListFile,
        channel: tokio::sync::oneshot::Sender<Arc<[ServerListEntry]>>,
    },
    /// Adds players to one of a server's own list files. Names that no account resolves are
    /// dropped rather than written blind, since a server matches bans on the UUID.
    AddServerListEntries {
        id: InstanceID,
        file: ServerListFile,
        names: Arc<[Arc<str>]>,
        reason: Option<Arc<str>>,
        channel: tokio::sync::oneshot::Sender<ServerListAddOutcome>,
    },
    /// Takes one entry back out, matched on the name or UUID the entry was added under.
    RemoveServerListEntry {
        id: InstanceID,
        file: ServerListFile,
        name: Arc<str>,
        uuid: Option<Uuid>,
        /// Answered once the entry is gone from the file.
        channel: tokio::sync::oneshot::Sender<()>,
    },
    /// Reads a list file exactly as it is on disk, for the raw view.
    GetServerListRaw {
        id: InstanceID,
        file: ServerListFile,
        channel: tokio::sync::oneshot::Sender<Arc<str>>,
    },
    /// Writes a list file back exactly as given, for the raw view. Replaces the file whole.
    SetServerListRaw {
        id: InstanceID,
        file: ServerListFile,
        contents: Arc<str>,
    },
    /// Resolves player names to the UUIDs a server matches them on. Names that no account
    /// answers for come back unresolved rather than failing the whole batch, since one
    /// typo shouldn't lose the rest of the list.
    ResolvePlayerNames {
        names: Arc<[Arc<str>]>,
        channel: tokio::sync::oneshot::Sender<Arc<[Option<Uuid>]>>,
    },
    /// As above, but reported per name so a name that could not be looked up is told
    /// apart from one Mojang says doesn't exist. Used when filling in a list of players
    /// where saying "no such account" about a real one would be a lie.
    ResolvePlayerNamesDetailed {
        names: Arc<[Arc<str>]>,
        channel: tokio::sync::oneshot::Sender<Arc<[PlayerLookupResult]>>,
    },
    SetServerProperties {
        id: InstanceID,
        properties: Arc<[ServerProperty]>,
    },
    SetServerEulaAccepted {
        id: InstanceID,
        accepted: bool,
    },
    SetServerAutoRestart {
        id: InstanceID,
        auto_restart: bool,
    },
    /// Copies a jar into the server and runs it from then on instead of the platform's own.
    SetServerCustomJar {
        id: InstanceID,
        jar: PathBuf,
    },
    /// Switches between the picked custom jar and the platform's own, keeping the pick.
    SetServerCustomJarEnabled {
        id: InstanceID,
        enabled: bool,
    },
    /// The Minecraft releases a server platform has builds for, newest first. If the platform's
    /// own list can't be fetched every release is offered and the switch itself finds out. `None`
    /// only when the Minecraft version list itself is unavailable.
    GetServerPlatformVersions {
        platform: ServerPlatform,
        channel: tokio::sync::oneshot::Sender<Option<Arc<[Ustr]>>>,
    },
    /// Moves a stopped server to another platform and/or Minecraft version. The new server is
    /// downloaded (and for Forge and NeoForge, installed) first, and the server is only changed
    /// once that worked, so a version the platform doesn't offer leaves it as it was. Turns a
    /// custom jar off, since that would otherwise keep running instead of the new software.
    SetServerSoftware {
        id: InstanceID,
        platform: ServerPlatform,
        version: Ustr,
        modal_action: ModalAction,
    },
    Horizon {
        launcher: Option<PathBuf>,
        request: crate::horizon::Request,
        modal_action: ModalAction,
        channel: tokio::sync::oneshot::Sender<Result<crate::horizon::Response, String>>,
    },
    /// Reads or changes files in a Horizon instance's folder, without its launcher.
    HorizonFolder {
        home: Arc<Path>,
        request: crate::horizon::FolderRequest,
        modal_action: ModalAction,
        channel: tokio::sync::oneshot::Sender<Result<crate::horizon::FolderResponse, String>>,
    },
    /// The official Hytale installs on this computer. They hold server files too, so they're also
    /// offered as a source when adding a Hytale server.
    FindHytaleInstalls {
        channel: tokio::sync::oneshot::Sender<Vec<crate::hytale::HytaleInstall>>,
    },
    /// Whether the official Hytale launcher, or the game it starts, is open.
    IsHytaleOpen {
        channel: tokio::sync::oneshot::Sender<bool>,
    },
    /// Asks Hytale's game to close, and its launcher after it. Answers whether both are closed, once
    /// they are or it has taken too long.
    CloseHytale {
        channel: tokio::sync::oneshot::Sender<bool>,
    },
    /// Copies the official Hytale server files at `source` into a new server called `name`.
    /// `source` is a folder holding `Server/HytaleServer.jar` and `Assets.zip`, or the `Server`
    /// folder itself.
    ImportHytaleServer {
        name: Arc<str>,
        source: PathBuf,
        modal_action: ModalAction,
    },
    HytaleJavaOptions {
        id: HytaleServerId,
        channel: tokio::sync::oneshot::Sender<(u32, Vec<(u32, PathBuf)>)>,
    },
    ManageHytaleBackup {
        id: HytaleServerId,
        operation: crate::hytale::ServerBackup,
        modal_action: ModalAction,
    },
    ProvisionHytaleServer {
        package: crate::hytale::ServerPackage,
        modal_action: ModalAction,
    },
    StartHytaleServer {
        id: HytaleServerId,
        modal_action: ModalAction,
    },
    /// Asks the server to save and shut down, and ends it if it hasn't after a while.
    StopHytaleServer {
        id: HytaleServerId,
    },
    /// Only cancel the indicated countdown. A stale click must never stop a new process.
    CancelHytaleAutoRestart {
        id: HytaleServerId,
        retry_at: std::time::Instant,
    },
    RestartHytaleServer {
        id: HytaleServerId,
        modal_action: ModalAction,
    },
    SendHytaleServerCommand {
        id: HytaleServerId,
        command: Arc<str>,
    },
    SubscribeHytaleServerConsole {
        id: HytaleServerId,
        channel:
            tokio::sync::oneshot::Sender<(Vec<GameOutputMsg>, tokio::sync::mpsc::UnboundedReceiver<GameOutputMsg>)>,
    },
    /// Saves a Hytale server's settings, renaming its folder when the name changed. Renaming needs
    /// the server stopped; the other settings take effect the next time it starts.
    SaveHytaleServerSettings {
        id: HytaleServerId,
        settings: HytaleServerSettings,
        modal_action: ModalAction,
    },
    SetHytaleServerIcon {
        id: HytaleServerId,
        icon: EmbeddedOrRaw,
    },
    /// Reads the public details from a Hytale server's own `config.json`, fresh from disk.
    GetHytaleServerProperties {
        id: HytaleServerId,
        channel: tokio::sync::oneshot::Sender<Result<HytaleServerPropertiesFile, Arc<str>>>,
    },
    /// Changes some of those details and keeps the rest of the file as it was. Needs the server
    /// stopped, since it rewrites the file when it stops, and the file as it was at `revision`.
    /// Answers with the file as saved.
    SaveHytaleServerProperties {
        id: HytaleServerId,
        revision: HytaleConfigRevision,
        patch: HytalePropertiesPatch,
        channel: tokio::sync::oneshot::Sender<Result<HytaleServerPropertiesFile, Arc<str>>>,
    },
    /// Lists the plugins and asset packs in a Hytale server's `mods` folder, fresh from disk.
    GetHytaleMods {
        id: HytaleServerId,
        channel: tokio::sync::oneshot::Sender<Result<HytaleModList, Arc<str>>>,
    },
    /// Changes a stopped Hytale server's mods. Answers with the list as it is afterwards.
    ChangeHytaleMods {
        id: HytaleServerId,
        change: HytaleModChange,
        channel: tokio::sync::oneshot::Sender<Result<HytaleModList, Arc<str>>>,
    },
    /// Searches CurseForge or Modtale for Hytale mods.
    SearchHytaleContent {
        query: HytaleContentQuery,
        channel: tokio::sync::oneshot::Sender<Result<HytaleContentResults, Arc<str>>>,
    },
    /// Looks for newer files of a Hytale server's mods that suit its version: on CurseForge by
    /// fingerprint, and on Modtale for the mods Pandora installed from there.
    CheckHytaleModUpdates {
        id: HytaleServerId,
        channel: tokio::sync::oneshot::Sender<Result<Arc<[HytaleModUpdate]>, Arc<str>>>,
    },
    /// Removes a stopped server, with its saves and files.
    DeleteHytaleServer {
        id: HytaleServerId,
    },
    /// Starts linking a Hytale player, cancelling an attempt already under way: through Hytale
    /// Connect if this build is registered there, otherwise with the last player on this computer
    /// or a username. How it goes arrives as [`MessageToFrontend::HytaleAccountUpdated`].
    StartHytaleSignIn,
    /// Links the player in [`HytaleSignIn::Found`](crate::hytale_character::HytaleSignIn::Found).
    LinkFoundHytalePlayer,
    /// Looks up a username and links that player.
    LinkHytaleName {
        username: Arc<str>,
    },
    /// Stops linking, leaving whoever was linked before.
    CancelHytaleSignIn,
    SignOutHytale,
    /// The signed-in player's model, or the default player's when nobody is signed in or skins
    /// are hidden. `None` when there are no Hytale assets to draw one from: no official install
    /// and no Hytale server.
    GetHytaleCharacter {
        default: bool,
        channel: tokio::sync::oneshot::Sender<Option<Arc<HytaleCharacter>>>,
    },
    CreateMatchingClient {
        server_id: InstanceID,
        modal_action: ModalAction,
    },
    PlanServerSync {
        server_id: InstanceID,
        client_id: InstanceID,
        channel: tokio::sync::oneshot::Sender<Option<ServerSyncPlan>>,
    },
    ApplyServerSync {
        plan: ServerSyncPlan,
        modal_action: ModalAction,
    },
    CleanupOldLogFiles {
        source: LogSource,
    },
    UploadLogFile {
        path: Arc<Path>,
        modal_action: ModalAction,
    },
    AddNewAccount {
        modal_action: ModalAction,
    },
    AddOfflineAccount {
        name: Arc<str>,
        uuid: Uuid,
    },
    SelectAccount {
        uuid: Uuid,
    },
    DeleteAccount {
        uuid: Uuid,
    },
    ReorderAccounts {
        from_index: usize,
        delta: isize,
    },
    SetProxyConfiguration {
        config: ProxyConfig,
    },
    SetProxyPassword {
        password: String,
    },
    CreateHorizonShortcut {
        id: String,
        name: String,
        path: PathBuf,
    },
    CreateInstanceShortcut {
        id: InstanceID,
        path: PathBuf,
    },
    RelocateInstance {
        id: InstanceID,
        path: PathBuf,
    },
    InstallUpdate {
        update: UpdatePrompt,
        modal_action: ModalAction,
    },
    ImportFromOtherLauncher {
        launcher: OtherLauncher,
        import_job: ImportFromOtherLauncherJob,
        modal_action: ModalAction,
    },
    GetAccountSkin {
        account: Uuid,
        result: tokio::sync::oneshot::Sender<AccountSkinResult>,
    },
    SetOfflineSkin {
        account: Uuid,
        skin: Option<crate::account::OfflineSkin>,
    },
    SetAccountSkin {
        account: Uuid,
        skin: UniqueBytes,
        variant: SkinVariant,
    },
    GetAccountCapes {
        account: Uuid,
        result: tokio::sync::oneshot::Sender<AccountCapesResult>,
    },
    SetAccountCape {
        account: Uuid,
        cape: Option<Uuid>,
    },
    RequestSkinLibrary,
    RemoveFromSkinLibrary {
        skin: UniqueBytes,
    },
    AddToSkinLibrary {
        source: UrlOrFile,
    },
    /// Saves a skin made in the skin editor. The result is the name of the file it's in.
    SaveToSkinLibrary {
        skin: UniqueBytes,
        destination: SkinDestination,
        result: tokio::sync::oneshot::Sender<Result<Arc<str>, Arc<str>>>,
    },
    /// Gets a cape from another website.
    FetchCape {
        source: CapeSource,
        result: tokio::sync::oneshot::Sender<Result<CapeFile, CapeFileError>>,
    },
    GetMinecraftCapesOutfit {
        account: Uuid,
        result: tokio::sync::oneshot::Sender<Result<crate::capes::MinecraftCapesOutfit, CapeFileError>>,
    },
    ChangeMinecraftCapes {
        account: Uuid,
        change: crate::capes::MinecraftCapesChange,
        result: tokio::sync::oneshot::Sender<Result<(), crate::capes::MinecraftCapesError>>,
    },
    GetCommunityCapes {
        search: CapeSearch,
        result: CapesResult<CommunityCapes>,
    },
    /// Shows a cape to everyone, by the account's name.
    PublishCape {
        account: Uuid,
        name: Arc<str>,
        cape: UniqueBytes,
        result: CapesResult<CommunityCape>,
    },
    /// Takes back a cape the account has published.
    UnpublishCape {
        account: Uuid,
        cape: Arc<str>,
        result: CapesResult<()>,
    },
    ReportCape {
        account: Uuid,
        cape: Arc<str>,
        reason: ReportReason,
        details: Arc<str>,
        result: CapesResult<()>,
    },
    CopyPlayerSkin {
        username: Arc<str>,
    },
    OpenOptifineCapeEditor {
        account: Uuid,
    },
    Login {
        account: Uuid,
        modal_action: ModalAction,
    },
    Quit,
    MoveInstanceToGroup {
        instance_id: InstanceID,
        group: Arc<str>,
    },
    SetLauncherRootFolder(std::path::PathBuf),
}

#[derive(Debug)]
pub enum MessageToFrontend {
    InstanceAdded {
        id: InstanceID,
        name: Ustr,
        icon: Option<UniqueBytes>,
        root_path: Arc<Path>,
        dot_minecraft_folder: Arc<Path>,
        configuration: InstanceConfiguration,
        playtime: InstancePlaytime,
        worlds_state: BridgeDataLoadState,
        servers_state: BridgeDataLoadState,
        screenshots_state: BridgeDataLoadState,
        content_states: enum_map::EnumMap<ContentFolder, BridgeDataLoadState>,
    },
    InstanceDeletionStarted {
        name: Ustr,
        action: ModalAction,
    },
    /// A watcher can temporarily unregister an instance while its metadata is unavailable.
    InstanceRemoved {
        id: InstanceID,
    },
    /// Launcher deletion has detached the instance folder, so its name can be reused.
    InstanceDeleted {
        id: InstanceID,
    },
    InstanceModified {
        id: InstanceID,
        name: Ustr,
        icon: Option<UniqueBytes>,
        root_path: Arc<Path>,
        dot_minecraft_folder: Arc<Path>,
        configuration: InstanceConfiguration,
        playtime: InstancePlaytime,
        status: InstanceStatus,
    },
    InstancePlaytimeUpdated {
        id: InstanceID,
        playtime: InstancePlaytime,
    },
    InstanceWorldsUpdated {
        id: InstanceID,
        worlds: Arc<[InstanceWorldSummary]>,
    },
    InstanceServersUpdated {
        id: InstanceID,
        servers: Arc<[InstanceServerSummary]>,
    },
    /// Every Hytale server, sent whole whenever one is added, removed, started or stopped.
    HytaleServersUpdated {
        servers: Arc<[HytaleServerSummary]>,
    },
    /// The Hytale account, sent whole when it or a sign-in changes.
    HytaleAccountUpdated {
        state: HytaleAccountState,
    },
    InstanceScreenshotsUpdated {
        id: InstanceID,
        screenshots: Arc<[InstanceScreenshotSummary]>,
    },
    InstanceContentUpdated {
        id: InstanceID,
        content_folder: ContentFolder,
        content: Arc<[InstanceContentSummary]>,
    },
    /// Every project tag known so far. Sent at start-up and whenever more are looked up.
    ContentTagsUpdated {
        tags: Arc<crate::content_label::ContentTags>,
    },
    AddNotification {
        notification_type: BridgeNotificationType,
        message: Arc<str>,
    },
    AccountsUpdated {
        accounts: Arc<[Account]>,
        selected_account: Option<Uuid>,
    },
    Refresh,
    Quit,
    CloseModal,
    MoveInstanceToTop {
        id: InstanceID,
    },
    MetadataResult {
        request: MetadataRequest,
        result: Result<MetadataResult, Arc<str>>,
        keep_alive_handle: Option<KeepAliveNotifySignalHandle>,
    },
    SkinLibraryUpdated {
        skin_library: SkinLibrary,
    },
    UpdateAvailable {
        update: UpdatePrompt,
    },
    /// The update is in place and takes effect once the launcher is started again from `relaunch`.
    UpdateInstalled {
        version: Arc<str>,
        relaunch: PathBuf,
    },
    OpenOrFocusMainWindow,
    ManualCurseforgeDownloadsRequired {
        request: ManualCurseforgeDownloadRequest,
    },
    /// Plays a Horizon instance, by its ID, once its launcher has said which there are.
    PlayHorizon {
        id: String,
    },
    OpenUrl {
        url: Arc<str>,
    },
    /// Show newly dropped content in its destination tab, scrolled into view and highlighted.
    RevealInstalledContent {
        id: InstanceID,
        content_folder: ContentFolder,
        filenames: Arc<[Arc<str>]>,
    },
    RootFolderChanged {
        new_path: Arc<Path>,
    },
}

#[derive(Debug, Default)]
pub struct LogFiles {
    pub paths: Vec<Arc<Path>>,
    pub total_gzipped_size: usize,
}

#[derive(Debug)]
pub struct SyncTargetState {
    pub enabled: bool,
    pub is_file: bool,
    pub sync_count: usize,
    pub cannot_sync_count: usize,
    pub cannot_sync_instances: Vec<Arc<str>>,
}

#[derive(Debug)]
pub struct SyncState {
    pub sync_folder: Arc<Path>,
    pub targets: BTreeMap<Arc<str>, SyncTargetState>,
    pub total_count: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BridgeNotificationType {
    Success,
    Info,
    Error,
    Warning,
}

#[derive(Clone, Debug)]
pub struct BridgeDataLoadState(Arc<AtomicU8>);

impl Default for BridgeDataLoadState {
    fn default() -> Self {
        Self(Arc::new(AtomicU8::new(BridgeDataLoadState::UNLOADED)))
    }
}

impl BridgeDataLoadState {
    const LOADING: u8 = 1;
    const OBSERVED: u8 = 2;
    const DIRTY: u8 = 4;
    const UNLOADED: u8 = !Self::LOADING;

    pub fn should_load(&self) -> bool {
        // Must be observed and dirty, but not loading
        let value = self.0.load(std::sync::atomic::Ordering::Acquire);
        (value == Self::OBSERVED | Self::DIRTY) || (value == Self::UNLOADED)
    }

    pub fn is_not_unloaded(&self) -> bool {
        self.0.load(std::sync::atomic::Ordering::Acquire) != Self::UNLOADED
    }

    pub fn set_observed(&self) {
        self.0.fetch_or(Self::OBSERVED, std::sync::atomic::Ordering::AcqRel);
    }

    pub fn set_dirty(&self) {
        self.0.fetch_or(Self::DIRTY, std::sync::atomic::Ordering::AcqRel);
    }

    pub fn load_started(&self) {
        self.0.store(Self::LOADING, std::sync::atomic::Ordering::Release);
    }

    pub fn load_finished(&self) {
        self.0.fetch_and(!Self::LOADING, std::sync::atomic::Ordering::AcqRel);
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QuickPlayLaunch {
    Singleplayer(OsString),
    Multiplayer(OsString),
    Realms(OsString),
}

/// The players a server knows, and the IDs of what its version and its mods have.
#[derive(Debug, Default, Clone)]
pub struct ServerNames {
    pub players: Vec<String>,
    pub items: Vec<String>,
    pub blocks: Vec<String>,
    pub entities: Vec<String>,
    pub effects: Vec<String>,
    pub enchantments: Vec<String>,
    pub biomes: Vec<String>,
}

/// Whose logs to look at.
#[derive(Debug, Clone)]
pub enum LogSource {
    Instance(InstanceID),
    /// The game folder of something that isn't one of Pandora's instances.
    Folder(Arc<Path>),
}

#[derive(Debug, Clone)]
pub enum EmbeddedOrRaw {
    Embedded(Arc<str>),
    Raw(UniqueBytes),
}

#[derive(Debug, Clone)]
pub enum AccountSkinResult {
    Success {
        skin: Option<UniqueBytes>,
        variant: SkinVariant,
    },
    NeedsLogin,
    UnableToLoadSkin,
}

#[derive(Debug, Clone)]
pub enum AccountCapesResult {
    Success {
        capes: Vec<MinecraftProfileCape>,
    },
    NeedsLogin,
}

#[derive(Clone, Debug)]
pub struct SkinLibrary {
    pub state: BridgeDataLoadState,
    pub skins: Arc<[UniqueBytes]>,
    pub folder: Arc<Path>,
}

pub enum SkinDestination {
    /// A new file, with a number after the name if that's taken.
    New { name: Arc<str> },
    /// The file in the skin library that has this skin now.
    Replace { skin: UniqueBytes },
    /// A file an earlier save made, whether or not it's still there.
    File { name: Arc<str> },
}

pub enum UrlOrFile {
    Url { url: Arc<str> },
    File { path: PathBuf },
}

#[derive(Clone)]
pub struct GameOutputMsg {
    pub time: i64,
    pub level: GameOutputLogLevel,
    pub text: Arc<[Arc<str>]>,
}

/// What came of looking one name up against the Mojang API.
///
/// The last case is the one worth being careful about. Mojang answers 429 when it is rate
/// limiting, which says nothing about whether the account exists, and treating that as
/// "no such account" is how someone gets told their own username isn't real.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum PlayerLookupResult {
    Found(Uuid),
    /// Mojang answered, and there is no account by that name.
    NoSuchPlayer,
    /// The API could not be asked, or would not answer. Nothing was learned.
    Unavailable,
}
