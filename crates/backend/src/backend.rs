use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant, SystemTime},
};

use auth::{
    authenticator::{Authenticator, MsaAuthorizationError, XboxAuthenticateError},
    credentials::{AUTH_STAGE_COUNT, AccountCredentials},
    models::MinecraftAccessToken,
    secret::{PlatformSecretStorage, SecretStorageError},
    serve_redirect::{self, ProcessAuthorizationError},
};
use bridge::{
    handle::{BackendHandle, BackendReceiver, FrontendHandle},
    install::{ContentDownload, ContentInstall, ContentInstallFile, ContentInstallPath},
    instance::{
        ContentFolder, ContentType, InstanceContentSummary, InstanceID, InstancePath, ModpackFile, ModpackFileSource,
    },
    manual_download::ManualCurseforgeDownload,
    message::{EmbeddedOrRaw, MessageToFrontend},
    modal_action::{ModalAction, ModalActionVisitUrl, ProgressTracker, ProgressTrackerFinishType},
    quit::QuitCoordinator,
    safe_path::SafePath,
};
use indexmap::IndexSet;
use parking_lot::{Mutex, RwLock};
use reqwest::{StatusCode, redirect::Policy};
use rustc_hash::{FxBuildHasher, FxHashMap, FxHashSet};
use schema::{
    auxiliary::AuxiliaryContentMeta,
    backend_config::{BackendConfig, ProxyConfig, SyncTargets},
    content::{ContentInstallReason, ContentSource},
    curseforge::{CachedCurseforgeFileInfo, CurseforgeGetFilesRequest, CurseforgeHashAlgo},
    instance::InstanceConfiguration,
    loader::Loader,
    minecraft_profile::MinecraftProfileResponse,
};
use strum::IntoEnumIterator;
use tokio::sync::{OnceCell, Semaphore, mpsc::Receiver};
use ustr::Ustr;
use uuid::Uuid;

use crate::{
    account::{BackendAccountInfo, MinecraftLoginInfo},
    curseforge_manual_download::ManualCurseforgeDownloadSession,
    directories::LauncherDirectories,
    id_slab::IdSlab,
    instance::{Instance, InstanceContentDirectories},
    launch::Launcher,
    metadata::{
        items::{CurseforgeGetFilesMetadataItem, CurseforgeProjectItem, MinecraftVersionManifestMetadataItem},
        manager::MetadataManager,
    },
    mod_metadata::ModMetadataManager,
    persistent::Persistent,
    server_list_pinger::ServerListPinger,
    skin_manager::SkinManager,
};

// Preserve errors for unreadable metadata and dangling symlinks.
fn missing_instance_metadata(path: &Path) -> bool {
    path.join("info_v1.json").symlink_metadata().is_err_and(|err| err.kind() == std::io::ErrorKind::NotFound)
}

#[derive(Clone)]
pub struct HttpClientProvider {
    client: Arc<RwLock<reqwest::Client>>,
    redirecting: Arc<RwLock<reqwest::Client>>,
}

impl HttpClientProvider {
    pub fn create(user_agent: &str, proxy_config: &ProxyConfig, proxy_password: Option<&str>) -> Self {
        let (client, redirecting) = Self::build(user_agent, proxy_config, proxy_password);

        Self {
            client: Arc::new(RwLock::new(client)),
            redirecting: Arc::new(RwLock::new(redirecting)),
        }
    }

    pub fn update(&self, user_agent: &str, proxy_config: &ProxyConfig, proxy_password: Option<&str>) {
        let (client, redirecting) = Self::build(user_agent, proxy_config, proxy_password);

        *self.client.write() = client;
        *self.redirecting.write() = redirecting;
    }

    pub fn build(
        user_agent: &str,
        proxy_config: &ProxyConfig,
        proxy_password: Option<&str>,
    ) -> (reqwest::Client, reqwest::Client) {
        let proxy_url = proxy_config.to_url(proxy_password);

        let base = || {
            reqwest::ClientBuilder::new()
                .connect_timeout(Duration::from_secs(15))
                .read_timeout(Duration::from_secs(15))
                .use_rustls_tls()
                .user_agent(user_agent)
        };

        const MAX_REDIRECT_COUNT: usize = 5;

        let mut redirecting_builder = (base)().redirect(Policy::limited(MAX_REDIRECT_COUNT));
        let mut http_builder = (base)().redirect(Policy::custom(|attempt| {
            if attempt.previous().len() > MAX_REDIRECT_COUNT {
                return attempt.error("Too many redirects");
            }

            if let Some(last) = attempt.previous().last() {
                // Hytale Connect token and profile requests must not be redirected.
                if last.host_str() == Some("connect.accounts.hytale.com") {
                    return attempt.error("Unexpected Hytale Connect redirect");
                }
                if (last.host_str() == Some("sessionserver.mojang.com") && last.path() == "/session/minecraft/join")
                    || (last.host_str() == Some("api.minecraftcapes.net") && last.path().starts_with("/api/account/"))
                {
                    return attempt.error("Unexpected redirect during Minecraft profile verification or upload");
                }
                let from = attempt.url().host_str().unwrap_or(attempt.url().as_str());
                let to = last.host_str().unwrap_or(last.as_str());
                if from != to {
                    let error_message = format!("Cross-origin redirect not allowed ({} to {})", from, to);
                    return attempt.error(error_message);
                }
            }

            attempt.follow()
        }));

        if let Some(proxy_url) = &proxy_url {
            if let Ok(proxy) = reqwest::Proxy::all(proxy_url) {
                let proxy = proxy.no_proxy(reqwest::NoProxy::from_env());
                http_builder = http_builder.proxy(proxy.clone());
                redirecting_builder = redirecting_builder.proxy(proxy);
                log::info!(
                    "Proxy configured: {}://{}:{}",
                    proxy_config.protocol.scheme(),
                    proxy_config.host,
                    proxy_config.port
                );
            } else {
                log::warn!("Failed to parse proxy URL, proceeding without proxy");
            }
        }

        let http_client = http_builder.build().expect("Failed to build HTTP client");
        let redirecting_http_client = redirecting_builder.build().expect("Failed to build redirecting HTTP client");

        (http_client, redirecting_http_client)
    }

    pub fn client(&self) -> reqwest::Client {
        self.client.read().clone()
    }

    pub fn redirecting(&self) -> reqwest::Client {
        self.redirecting.read().clone()
    }
}

pub fn start(
    runtime: tokio::runtime::Runtime,
    launcher_dir: Arc<Path>,
    send: FrontendHandle,
    self_handle: BackendHandle,
    recv: BackendReceiver,
    quit_handler: QuitCoordinator,
) {
    let directories = Arc::new(LauncherDirectories::new(launcher_dir));
    let secret_storage = Arc::new(OnceCell::new());

    let mut config: Persistent<BackendConfig> = Persistent::load(directories.config_json.clone());
    let proxy_config = config.get().proxy.clone();
    let proxy_password: Option<String> = if proxy_config.enabled && proxy_config.auth_enabled {
        runtime.block_on(async {
            match secret_storage.get_or_init(PlatformSecretStorage::new).await {
                Ok(storage) => match storage.read_proxy_password().await {
                    Ok(password) => password,
                    Err(e) => {
                        log::warn!("Failed to read proxy password from keyring: {:?}", e);
                        None
                    },
                },
                Err(e) => {
                    log::warn!("Failed to initialize secret storage: {:?}", e);
                    None
                },
            }
        })
    } else {
        None
    };

    crate::limits::apply(&config.get().resources);

    let http_client_provider =
        HttpClientProvider::create(&*schema::USER_AGENT, &proxy_config, proxy_password.as_deref());

    let meta = Arc::new(MetadataManager::new(http_client_provider.clone(), directories.metadata_dir.clone()));

    let (watcher_tx, watcher_rx) = tokio::sync::mpsc::channel::<notify_debouncer_full::DebounceEventResult>(64);
    let watcher = notify_debouncer_full::new_debouncer(Duration::from_millis(100), None, move |event| {
        let _ = watcher_tx.blocking_send(event);
    })
    .unwrap();

    let mod_metadata_manager =
        ModMetadataManager::load(directories.content_meta_dir.clone(), directories.content_library_dir.clone());
    let content_tags = crate::content_tags::ContentTagStore::load(&directories.content_meta_dir);

    let state_instances = BackendStateInstances {
        instances: IdSlab::default(),
        instances_generation: 0,
    };

    let mut state_file_watching = BackendStateFileWatching {
        watcher,
        watching: HashMap::new(),
        watch_target_to_path: HashMap::new(),
        symlink_src_to_links: Default::default(),
        symlink_link_to_src: Default::default(),
    };

    // Create initial directories
    let _ = std::fs::create_dir_all(&directories.instances_dir);
    let _ = std::fs::create_dir_all(&directories.servers_dir);
    state_file_watching.watch_filesystem(directories.root_launcher_dir.clone(), WatchTarget::RootDir);

    // Load accounts
    let account_info = Persistent::load(directories.accounts_json.clone());

    let state = BackendState {
        self_handle,
        send: send.clone(),
        http_client_provider,
        meta: Arc::clone(&meta),
        instance_state: Arc::new(RwLock::new(state_instances)),
        file_watching: Arc::new(RwLock::new(state_file_watching)),
        directories: Arc::clone(&directories),
        launcher: Launcher::new(meta, directories, send),
        mod_metadata_manager: Arc::new(mod_metadata_manager),
        content_tags: Arc::new(content_tags),
        account_info: Arc::new(RwLock::new(account_info)),
        config: Arc::new(Mutex::new(config)),
        secret_storage,
        login_semaphore: Arc::new(Semaphore::new(1)),
        cached_minecraft_profiles: Default::default(),
        skin_manager: Default::default(),
        capes: Default::default(),
        minecraft_capes: Default::default(),
        server_list_pinger: Arc::new(ServerListPinger::new()),
        quit_coordinator: quit_handler,
        should_quit: AtomicBool::new(false),
        active_instance_deletions: Default::default(),
        content_library_in_use: Default::default(),
        servers: Default::default(),
        hytale: Default::default(),
        manual_curseforge_downloads: ManualCurseforgeDownloadSession::default(),
    };

    log::debug!("Doing initial backend load");

    runtime.block_on(async {
        state.send.send(state.account_info.write().get().create_update_message());
        state.send.send(MessageToFrontend::ContentTagsUpdated {
            tags: state.content_tags.snapshot(),
        });
        state.load_all_instances().await;
        state.load_hytale_servers();
        state.load_hytale_account();
    });

    runtime.spawn(state.start(recv, watcher_rx));

    std::mem::forget(runtime);
}

#[derive(Debug, Clone, Copy, Hash, PartialEq, Eq)]
pub enum WatchTarget {
    RootDir,
    InstancesDir,
    ServersDir,
    InvalidInstanceDir,
    InstanceDir {
        id: InstanceID,
    },
    InstanceDotMinecraftDir {
        id: InstanceID,
    },
    InstanceWorldDir {
        id: InstanceID,
    },
    InstanceSavesDir {
        id: InstanceID,
    },
    InstanceScreenshotsDir {
        id: InstanceID,
    },
    InstanceContentDir {
        id: InstanceID,
        folder: ContentFolder,
    },
    SkinLibraryDir,
    ManualCurseForgeDownloadDirectory {
        session_id: usize,
    },
}

pub struct BackendStateInstances {
    pub instances: IdSlab<Instance>,
    pub instances_generation: usize,
}

impl BackendStateInstances {
    /// Whether an instance other than `except` goes by `name`, either as its name or as its
    /// folder's. The two differ while a rename waits for the instance to stop, and until then
    /// the old folder is just as much in use.
    pub fn is_name_taken(&self, name: &str, except: Option<InstanceID>, is_server: bool) -> bool {
        self.instances.iter().any(|instance| {
            let instance_is_server = instance.configuration.get_ref().server.is_some();
            instance_is_server == is_server
                && Some(instance.id) != except
                && (instance.name == name || instance.folder_name() == Some(name))
        })
    }
}

pub struct BackendStateFileWatching {
    watcher: notify_debouncer_full::Debouncer<notify::RecommendedWatcher, notify_debouncer_full::RecommendedCache>,
    watching: HashMap<Arc<Path>, WatchTarget>,
    watch_target_to_path: HashMap<WatchTarget, Arc<Path>>,
    symlink_src_to_links: HashMap<Arc<Path>, IndexSet<Arc<Path>>>,
    symlink_link_to_src: HashMap<Arc<Path>, Arc<Path>>,
}

pub struct BackendState {
    pub self_handle: BackendHandle,
    pub send: FrontendHandle,
    pub http_client_provider: HttpClientProvider,
    pub meta: Arc<MetadataManager>,
    pub instance_state: Arc<RwLock<BackendStateInstances>>,
    pub file_watching: Arc<RwLock<BackendStateFileWatching>>,
    pub directories: Arc<LauncherDirectories>,
    pub launcher: Launcher,
    pub mod_metadata_manager: Arc<ModMetadataManager>,
    pub content_tags: Arc<crate::content_tags::ContentTagStore>,
    pub account_info: Arc<RwLock<Persistent<BackendAccountInfo>>>,
    pub config: Arc<Mutex<Persistent<BackendConfig>>>,
    pub secret_storage: Arc<OnceCell<Result<PlatformSecretStorage, SecretStorageError>>>,
    pub login_semaphore: Arc<Semaphore>,
    pub cached_minecraft_profiles: Arc<RwLock<FxHashMap<Uuid, CachedMinecraftProfile>>>,
    pub skin_manager: Arc<RwLock<SkinManager>>,
    pub capes: crate::community_capes::CapesService,
    pub(crate) minecraft_capes: crate::minecraft_capes::Sessions,
    pub server_list_pinger: Arc<ServerListPinger>,
    pub quit_coordinator: QuitCoordinator,
    pub should_quit: AtomicBool,
    pub(crate) active_instance_deletions: std::sync::atomic::AtomicUsize,
    /// Read by anything that relies on files staying in the content library, and written to clear
    /// it. Only ever tried for writing: readers nest, and would wait for each other behind a writer.
    pub(crate) content_library_in_use: tokio::sync::RwLock<()>,
    pub servers: crate::ServerRegistry,
    pub hytale: crate::hytale::HytaleServers,
    pub manual_curseforge_downloads: ManualCurseforgeDownloadSession,
}

pub struct CachedMinecraftProfile {
    pub profile: MinecraftProfileResponse,
    pub not_before: Instant,
    pub not_after: Instant,
}

impl CachedMinecraftProfile {
    pub fn new(profile: MinecraftProfileResponse) -> Self {
        let now = Instant::now();
        Self {
            profile,
            not_before: now,
            not_after: now + Duration::from_mins(5),
        }
    }

    pub fn is_valid(&self, now: Instant) -> bool {
        now >= self.not_before && now < self.not_after
    }
}

impl BackendState {
    pub async fn create_manual_curseforge_download_session(&self, files: Vec<ManualCurseforgeDownload>) {
        self.manual_curseforge_downloads.start(files, self).await;
    }

    async fn start(self, recv: BackendReceiver, watcher_rx: Receiver<notify_debouncer_full::DebounceEventResult>) {
        log::info!("Starting backend");

        tokio::task::spawn(crate::update::check_for_updates_periodically(
            self.http_client_provider.clone(),
            self.send.clone(),
        ));

        // AppImageLauncher integrates the AppImage again after we replace it during an update, and
        // it does so asynchronously, so the duplicate entries it leaves behind can only be cleaned
        // up on the next start
        tokio::task::spawn_blocking(|| crate::update::cleanup_appimage_desktop_entries(None));
        tokio::task::spawn_blocking(crate::update::cleanup_previous_update);

        // Pre-fetch version manifest
        self.meta.preload(MinecraftVersionManifestMetadataItem);

        let backend = Arc::new(self);
        tokio::task::spawn({
            let backend = backend.clone();
            async move {
                // It reads through every instance, which can wait until the launcher is up
                tokio::time::sleep(Duration::from_secs(30)).await;
                backend.enforce_unused_content_limit().await;
            }
        });
        backend.handle(recv, watcher_rx).await;
    }

    pub fn migrate_servers_if_needed(&self) {
        let instances_dir = &self.directories.instances_dir;
        let servers_dir = &self.directories.servers_dir;
        let _ = std::fs::create_dir_all(servers_dir);

        let Ok(entries) = std::fs::read_dir(instances_dir) else {
            return;
        };

        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let Some(file_name) = path.file_name() else {
                continue;
            };
            if file_name.as_encoded_bytes().first() == Some(&b'.') {
                continue;
            }

            let info_path = path.join("info_v1.json");
            if let Ok(content) = std::fs::read_to_string(&info_path)
                && let Ok(config) = serde_json::from_str::<InstanceConfiguration>(&content)
                && config.is_for(schema::game::GameId::Minecraft, schema::game::InstanceKind::DedicatedServer)
            {
                let dest = servers_dir.join(file_name);
                if !dest.exists() {
                    log::info!("Migrating server from {:?} to {:?}", path, dest);
                    if let Err(err) = std::fs::rename(&path, &dest) {
                        log::error!("Failed to migrate server {:?}: {err}", file_name);
                    }
                }
            }
        }
    }

    pub async fn load_all_instances(&self) {
        log::info!("Loading all instances");
        self.migrate_servers_if_needed();

        let mut paths_with_time = Vec::new();

        self.file_watching
            .write()
            .watch_filesystem(self.directories.instances_dir.clone(), WatchTarget::InstancesDir);
        self.file_watching
            .write()
            .watch_filesystem(self.directories.servers_dir.clone(), WatchTarget::ServersDir);

        for dir in [&self.directories.instances_dir, &self.directories.servers_dir] {
            let Ok(entries) = std::fs::read_dir(dir) else {
                continue;
            };
            for entry in entries {
                let Ok(entry) = entry else {
                    log::warn!("Error reading directory in instances folder: {:?}", entry.unwrap_err());
                    continue;
                };

                let path = entry.path();

                let Some(file_name) = path.file_name() else {
                    continue;
                };
                if file_name.as_encoded_bytes()[0] == b'.' {
                    continue;
                }

                let mut time = SystemTime::UNIX_EPOCH;
                if let Ok(metadata) = entry.metadata() {
                    if metadata.is_file() {
                        continue;
                    }
                    if let Ok(created) = metadata.created() {
                        time = time.max(created);
                    }
                    if let Ok(modified) = metadata.modified() {
                        time = time.max(modified);
                    }
                }

                // options.txt exists in every minecraft version, so we use its
                // modified time to determine the latest instance as well
                let mut options_txt = path.join(".minecraft");
                options_txt.push("options.txt");
                if let Ok(metadata) = options_txt.metadata() {
                    if let Ok(created) = metadata.created() {
                        time = time.max(created);
                    }
                    if let Ok(modified) = metadata.modified() {
                        time = time.max(modified);
                    }
                }

                paths_with_time.push((path, time));
            }
        }

        paths_with_time.sort_by_key(|(_, time)| *time);
        for (path, _) in paths_with_time {
            // Other launchers' folders can still be imported. Silence missing metadata only
            // during discovery, never when loading an instance we expect to exist.
            let instance = self.load_instance_from_path(&path, !missing_instance_metadata(&path), false);
            if instance.is_none() {
                self.file_watching.write().watch_filesystem(path.into(), WatchTarget::InvalidInstanceDir);
            }
        }
    }

    pub fn remove_instance(&self, id: InstanceID) {
        log::info!("Removing instance {id:?}");

        let mut instance_state = self.instance_state.write();

        if let Some(instance) = instance_state.instances.remove(id) {
            self.send.send(MessageToFrontend::InstanceRemoved { id });
            if let Some(action) = instance.delete_when_stopped {
                if std::fs::symlink_metadata(&instance.root_path)
                    .is_err_and(|err| err.kind() == std::io::ErrorKind::NotFound)
                {
                    action.set_finished();
                } else {
                    action.set_finished_with_error("The instance changed while it was waiting to stop.".into());
                }
            } else if instance.should_send_notifications() {
                self.send.send_info(format!("Instance '{}' removed", instance.name));
            }
        }
    }

    pub fn load_instance_from_path(
        &self,
        path: &Path,
        mut show_errors: bool,
        show_success: bool,
    ) -> Option<InstanceID> {
        let instance = Instance::load_from_folder(&path);

        let instance_id = {
            let mut instance_state_guard = self.instance_state.write();
            let instance_state = &mut *instance_state_guard;

            let Ok(mut instance) = instance else {
                instance_state.instances.retain_mut(|existing| {
                    if &*existing.root_path == path {
                        self.send.send(MessageToFrontend::InstanceRemoved { id: existing.id });
                        show_errors = true;
                        false
                    } else {
                        true
                    }
                });

                if show_errors {
                    let error = instance.unwrap_err();
                    self.send.send_error(format!("Unable to load instance from {:?}:\n{}", &path, &error));
                    log::error!("Error loading instance: {:?}", &error);
                }

                return None;
            };

            for existing in instance_state.instances.iter_mut() {
                if &*existing.root_path != path {
                    continue;
                }

                existing.copy_basic_attributes_from(instance);
                existing.rewatch_directories(&mut self.file_watching.write());

                let _ = self.send.send(existing.create_modify_message());

                if show_success && existing.should_send_notifications() {
                    self.send.send_info(format!("Instance '{}' updated", existing.name));
                }

                return Some(existing.id);
            }

            let generation = instance_state.instances_generation;
            instance_state.instances_generation = instance_state.instances_generation.wrapping_add(1);

            let instance = instance_state.instances.insert(move |index| {
                let instance_id = InstanceID { index, generation };
                instance.id = instance_id;
                instance
            });

            self.restore_mods_folder_if_stopped(instance);

            if show_success && instance.should_send_notifications() {
                let kind = if instance.configuration.get_ref().server.is_some() {
                    "Server"
                } else {
                    "Instance"
                };
                self.send.send_success(format!("{kind} '{}' created", instance.name));
            }
            let message = MessageToFrontend::InstanceAdded {
                id: instance.id,
                name: instance.name,
                icon: instance.icon.clone(),
                root_path: instance.resolve_real_root_path(),
                dot_minecraft_folder: instance.dot_minecraft_path.clone(),
                configuration: instance.configuration.get().clone(),
                playtime: instance.playtime(),
                worlds_state: instance.worlds_state.clone(),
                servers_state: instance.servers_state.clone(),
                screenshots_state: instance.screenshots_state.clone(),
                content_states: enum_map::EnumMap::from_fn(|folder| instance.content_state[folder].load_state.clone()),
            };
            self.send.send(message);

            instance.id
        };

        self.file_watching
            .write()
            .watch_filesystem(path.into(), WatchTarget::InstanceDir { id: instance_id });
        Some(instance_id)
    }

    async fn handle(
        self: Arc<Self>,
        mut backend_recv: BackendReceiver,
        mut watcher_rx: Receiver<notify_debouncer_full::DebounceEventResult>,
    ) {
        let mut interval = tokio::time::interval(Duration::from_millis(1000));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        tokio::pin!(interval);

        #[cfg(unix)]
        let mut signal = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::child()).unwrap();

        loop {
            #[cfg(unix)]
            let signal_recv = signal.recv();
            #[cfg(not(unix))]
            let signal_recv = std::future::pending::<Option<()>>();

            tokio::select! {
                message = backend_recv.recv() => {
                    if let Some(message) = message {
                        self.handle_message(message).await;
                    } else {
                        log::info!("Backend receiver has shut down");
                        break;
                    }
                },
                event = watcher_rx.recv() => {
                    if let Some(event) = event {
                        self.handle_filesystem(event).await;
                    } else {
                        log::info!("Backend filesystem has shut down");
                        break;
                    }
                },
                _ = signal_recv => {
                    self.check_child_processes();
                },
                _ = interval.tick() => {
                    self.retry_due_hytale_server().await;
                    self.handle_tick();
                }
            }

            if self.should_quit.load(Ordering::Relaxed) {
                while let Some(message) = backend_recv.try_recv() {
                    self.handle_message(message).await;
                }
                self.handle_tick();
                break;
            }
        }

        self.send.send(MessageToFrontend::Quit);
    }

    fn handle_tick(self: &Arc<Self>) {
        self.meta.expire();
        self.mod_metadata_manager.write_changes();
        self.check_child_processes();
    }

    fn check_child_processes(self: &Arc<Self>) {
        let mut any_process_alive = false;
        let mut deferred_changes = Vec::new();
        let mut post_exit_hooks = Vec::new();

        let mut instance_state = self.instance_state.write();
        for instance in instance_state.instances.iter_mut() {
            // Deleted while it was still launching, so it's only now got something to stop
            if instance.delete_when_stopped.is_some() && !instance.processes.is_empty() {
                self.kill_instance(instance);
            }

            let mut killed = false;

            instance.processes.retain_mut(|process| match process.try_wait() {
                Ok(None) => true,
                Ok(Some(status)) => {
                    log::info!("Child process {} is no longer alive: {}", process.id(), status);
                    killed = true;
                    false
                },
                Err(err) => {
                    log::error!("An error occured while waiting for process {}: {:?}", process.id(), err);
                    killed = true;
                    false
                },
            });
            instance.closing_processes.retain_mut(|(process, _)| match process.try_wait() {
                Ok(None) => true,
                Ok(Some(status)) => {
                    log::info!("Child process {} closed: {}", process.id(), status);
                    killed = true;
                    false
                },
                Err(err) => {
                    log::error!("An error occured while waiting for closing process {}: {:?}", process.id(), err);
                    killed = true;
                    false
                },
            });

            let now = Instant::now();
            let to_kill = instance.closing_processes.extract_if(.., |(_, deadline)| now > *deadline);
            for (process, _) in to_kill {
                log::info!("Force killed process {}", process.id());
                let result = process.kill();
                killed = true;
                if let Err(err) = result {
                    self.send.send_error("Failed to kill instance");
                    log::error!("Failed to kill instance: {err:?}");
                }
            }

            if killed {
                instance.update_session();
                self.send.send(instance.create_modify_message());
            } else if let Some(launch_keepalive) = &instance.launch_keepalive
                && !launch_keepalive.is_alive()
            {
                self.send.send(instance.create_modify_message());
            } else if instance.has_active_session() {
                self.send.send(MessageToFrontend::InstancePlaytimeUpdated {
                    id: instance.id,
                    playtime: instance.playtime(),
                });
            }

            self.restore_mods_folder_if_stopped(instance);
            if !instance.local_skins.is_empty() && instance.is_stopped() {
                instance.local_skins.clear();
            }
            if (instance.rename_folder_when_stopped || instance.delete_when_stopped.is_some()) && instance.is_stopped() {
                deferred_changes.push(instance.id);
            }
            if instance.post_exit_hook.is_some() && instance.is_stopped() {
                let hook = instance.post_exit_hook.take();
                if instance.delete_when_stopped.is_none() {
                    post_exit_hooks.extend(hook.map(|hook| (instance.id, hook)));
                }
            }
            any_process_alive |= !instance.processes.is_empty() || !instance.closing_processes.is_empty();
        }

        for id in deferred_changes {
            self.apply_deferred_changes(&mut instance_state, id);
        }
        drop(instance_state);

        // The instance is where it's going to stay by now, with its own mods back in place
        for (id, hook) in post_exit_hooks {
            self.run_post_exit_hook(id, hook);
        }

        any_process_alive |= self.check_hytale_processes();
        self.quit_coordinator.set_can_quit(!any_process_alive && self.active_instance_deletions.load(Ordering::Relaxed) == 0);
    }

    pub async fn update_http_clients(&self) {
        let proxy_config = self.config.lock().get().proxy.clone();
        let proxy_password: Option<String> = if proxy_config.enabled && proxy_config.auth_enabled {
            match self.secret_storage.get_or_init(PlatformSecretStorage::new).await {
                Ok(storage) => match storage.read_proxy_password().await {
                    Ok(password) => password,
                    Err(e) => {
                        log::warn!("Failed to read proxy password from keyring: {:?}", e);
                        None
                    },
                },
                Err(e) => {
                    log::warn!("Failed to initialize secret storage: {:?}", e);
                    None
                },
            }
        } else {
            None
        };

        self.http_client_provider
            .update(&*schema::USER_AGENT, &proxy_config, proxy_password.as_deref());
        self.meta.clear();
    }

    pub async fn login(
        &self,
        credentials: &mut AccountCredentials,
        login_tracker: Option<&ProgressTracker>,
        modal_action: Option<&ModalAction>,
    ) -> Result<(MinecraftProfileResponse, MinecraftAccessToken), LoginError> {
        log::info!("Starting login");

        let mut authenticator = Authenticator::new(self.http_client_provider.client());

        if let Some(login_tracker) = login_tracker {
            login_tracker.set_total(AUTH_STAGE_COUNT as usize + 1);
        }

        let mut last_auth_stage = None;
        let mut allow_backwards = true;
        loop {
            if let Some(modal_action) = modal_action
                && modal_action.has_requested_cancel()
            {
                return Err(LoginError::CancelledByUser);
            }

            let stage_with_data = credentials.stage();
            let stage = stage_with_data.stage();

            if let Some(login_tracker) = login_tracker {
                login_tracker.set_count(stage as usize + 1);
            }

            if let Some(last_stage) = last_auth_stage {
                if stage > last_stage {
                    allow_backwards = false;
                } else if stage < last_stage && !allow_backwards {
                    log::error!(
                        "Stage {:?} went backwards from {:?} when going backwards isn't allowed. This is most likely a bug with the auth flow!",
                        stage,
                        last_stage
                    );
                    return Err(LoginError::LoginStageErrorBackwards);
                } else if stage == last_stage {
                    log::error!("Stage {:?} didn't change. This is most likely a bug with the auth flow!", stage);
                    return Err(LoginError::LoginStageErrorDidntChange);
                }
            }
            last_auth_stage = Some(stage);

            match credentials.stage() {
                auth::credentials::AuthStageWithData::Initial => {
                    log::debug!("Auth Flow: Initial");

                    let Some(modal_action) = modal_action else {
                        return Err(LoginError::NeedsUserInteraction);
                    };

                    let pending = authenticator.create_authorization();
                    modal_action.set_visit_url(ModalActionVisitUrl {
                        message: "Login with Microsoft".into(),
                        url: pending.url.as_str().into(),
                        prevent_auto_finish: false,
                        copy_on_open: None,
                    });
                    self.send.send(MessageToFrontend::Refresh);

                    log::debug!("Starting serve_redirect server");
                    let finished = tokio::select! {
                        finished = serve_redirect::start_server(pending) => finished?,
                        _ = modal_action.request_cancel.cancelled() => {
                            return Err(LoginError::CancelledByUser);
                        }
                    };

                    log::debug!("serve_redirect handled successfully");

                    modal_action.unset_visit_url();
                    self.send.send(MessageToFrontend::Refresh);

                    log::debug!("Finishing authorization, getting msa tokens");
                    let msa_tokens = authenticator.finish_authorization(finished).await?;

                    credentials.msa_access = Some(msa_tokens.access);
                    credentials.msa_refresh = msa_tokens.refresh;
                    credentials.msa_refresh_force_client_id = None;
                },
                auth::credentials::AuthStageWithData::MsaRefresh(refresh) => {
                    log::debug!("Auth Flow: MsaRefresh");

                    match authenticator.refresh_msa(&refresh, &credentials.msa_refresh_force_client_id).await {
                        Ok(Some(msa_tokens)) => {
                            credentials.msa_access = Some(msa_tokens.access);
                            credentials.msa_refresh = msa_tokens.refresh;
                        },
                        Ok(None) => {
                            if !allow_backwards {
                                return Err(MsaAuthorizationError::InvalidGrant.into());
                            }
                            credentials.msa_refresh = None;
                            credentials.msa_refresh_force_client_id = None;
                        },
                        Err(error) => {
                            if !allow_backwards || error.is_connection_error() {
                                return Err(error.into());
                            }
                            if !matches!(error, MsaAuthorizationError::InvalidGrant) {
                                log::warn!("Error using msa refresh to get msa access: {:?}", error);
                            }
                            credentials.msa_refresh = None;
                            credentials.msa_refresh_force_client_id = None;
                        },
                    }
                },
                auth::credentials::AuthStageWithData::MsaAccess(access) => {
                    log::debug!("Auth Flow: MsaAccess");

                    match authenticator.authenticate_xbox(&access).await {
                        Ok(xbl) => {
                            credentials.xbl = Some(xbl);
                        },
                        Err(error) => {
                            if !allow_backwards || error.is_connection_error() {
                                return Err(error.into());
                            }
                            if !matches!(error, XboxAuthenticateError::NonOkHttpStatus(StatusCode::UNAUTHORIZED)) {
                                log::warn!("Error using msa access to get xbl token: {:?}", error);
                            }
                            credentials.msa_access = None;
                        },
                    }
                },
                auth::credentials::AuthStageWithData::XboxLive(xbl) => {
                    log::debug!("Auth Flow: XboxLive");

                    match authenticator.obtain_xsts(&xbl).await {
                        Ok(xsts) => {
                            credentials.xsts = Some(xsts);
                        },
                        Err(error) => {
                            if !allow_backwards || error.is_connection_error() {
                                return Err(error.into());
                            }
                            if !matches!(error, XboxAuthenticateError::NonOkHttpStatus(StatusCode::UNAUTHORIZED)) {
                                log::warn!("Error using xbl to get xsts: {:?}", error);
                            }
                            credentials.xbl = None;
                        },
                    }
                },
                auth::credentials::AuthStageWithData::XboxSecure { xsts, userhash } => {
                    log::debug!("Auth Flow: XboxSecure");

                    match authenticator.authenticate_minecraft(&xsts, &userhash).await {
                        Ok(token) => {
                            credentials.access_token = Some(token);
                        },
                        Err(error) => {
                            if !allow_backwards || error.is_connection_error() {
                                return Err(error.into());
                            }
                            if !matches!(error, XboxAuthenticateError::NonOkHttpStatus(StatusCode::UNAUTHORIZED)) {
                                log::warn!("Error using xsts to get minecraft access token: {:?}", error);
                            }
                            credentials.xsts = None;
                        },
                    }
                },
                auth::credentials::AuthStageWithData::AccessToken(access_token) => {
                    log::debug!("Auth Flow: AccessToken");

                    match authenticator.get_minecraft_profile(&access_token).await {
                        Ok(profile) => {
                            if let Some(login_tracker) = login_tracker {
                                login_tracker.set_count(AUTH_STAGE_COUNT as usize + 1);
                            }

                            return Ok((profile, access_token));
                        },
                        Err(error) => {
                            if !allow_backwards || error.is_connection_error() {
                                return Err(error.into());
                            }
                            if !matches!(error, XboxAuthenticateError::NonOkHttpStatus(StatusCode::UNAUTHORIZED)) {
                                log::warn!("Error using access token to get profile: {:?}", error);
                            }
                            credentials.access_token = None;
                        },
                    }
                },
            }
        }
    }

    pub async fn prelaunch(self: &Arc<Self>, id: InstanceID, modal_action: &ModalAction) {
        let _in_use = self.content_library_in_use.read().await;
        self.apply_syncing_to_instance(id);
        self.prelaunch_setup_mods(id, modal_action).await
    }

    pub fn apply_syncing_to_instance(&self, id: InstanceID) {
        let mut instances = self.instance_state.write();

        let (disable, path) = if let Some(instance) = instances.instances.get_mut(id) {
            (instance.configuration.get().disable_file_syncing, instance.dot_minecraft_path.clone())
        } else {
            return;
        };

        if disable {
            crate::syncing::apply_to_instance(&SyncTargets::default(), &self.directories, path, &mut instances);
        } else {
            crate::syncing::apply_to_instance(
                &self.config.lock().get().sync_targets,
                &self.directories,
                path,
                &mut instances,
            );
        }
    }

    pub fn restore_mods_folder_if_stopped(&self, instance: &mut Instance) {
        if !instance.is_stopped() {
            return;
        }

        let original_mods_dir = instance.root_path.join("original_mods");
        if !original_mods_dir.exists() {
            instance.frozen_mods_folder = false;
            return;
        }

        let mod_dir = instance.content_state[ContentFolder::Mods].path.clone();

        // Copy sinytra connector cache
        if !instance.configuration.get().sandbox {
            let connector = mod_dir.join(".connector");
            if connector.exists() {
                let original_connector = original_mods_dir.join(".connector");
                _ = std::fs::create_dir_all(&original_connector);
                _ = crate::fs::copy_content_recursive(&connector, &original_connector, false, &|_, _| true);
            }
        }

        _ = std::fs::remove_dir_all(&mod_dir);
        if let Err(err) = std::fs::rename(&original_mods_dir, &mod_dir) {
            self.send.send_error(format!("Unable to restore mods directory: {}", err));
            log::error!("Unable to restore mods directory: {err:?}");
        }

        instance.frozen_mods_folder = false;
    }

    pub async fn prelaunch_setup_mods(self: &Arc<Self>, id: InstanceID, modal_action: &ModalAction) {
        let (loader, minecraft_version, root_dir, directories) =
            if let Some(instance) = self.instance_state.write().instances.get_mut(id) {
                if !instance.processes.is_empty() {
                    return;
                }

                let configuration = instance.configuration.get();
                (
                    configuration.loader,
                    configuration.minecraft_version,
                    instance.root_path.clone(),
                    instance.get_active_content_directories(),
                )
            } else {
                return;
            };

        let mods_dir = directories.content_folders[ContentFolder::Mods].clone();
        if !mods_dir.is_dir() {
            return;
        }

        let Some(mods) = Instance::load_content(self.clone(), id, ContentFolder::Mods).await else {
            return;
        };

        let mut known_files: FxHashSet<SafePath> = FxHashSet::with_capacity_and_hasher(mods.len() * 2, FxBuildHasher);
        for content in mods.iter() {
            known_files.insert(content.relative_path.clone());
            if let Some(aux) = crate::fs::pandora_relative_aux_path_for_content(&content) {
                known_files.insert(aux);
            }
        }

        let mut other_files = Vec::new();
        if let Ok(read_dir) = std::fs::read_dir(&mods_dir) {
            for entry in read_dir {
                let Ok(entry) = entry else {
                    continue;
                };
                let path = entry.path();

                // Remove .pandora.filename mods (todo: get rid of this)
                if let Some(file_name) = path.file_name() {
                    let file_name = file_name.as_encoded_bytes();
                    if file_name.starts_with(b".pandora.") {
                        log::trace!("Removing temporary mod file {:?}", &file_name);
                        _ = std::fs::remove_file(entry.path());
                        continue;
                    }
                }

                let Ok(relative) = path.strip_prefix(&mods_dir) else {
                    continue;
                };

                if let Some(safe) = SafePath::from_std_path(relative)
                    && known_files.contains(&safe)
                {
                    continue;
                }

                other_files.push(relative.to_path_buf());
            }
        }

        let mod_copies = self
            .apply_modpack_and_collect_mods(loader, minecraft_version, &mods, &directories, modal_action)
            .await;

        if let Some(instance) = self.instance_state.write().instances.get_mut(id) {
            instance.frozen_mods_folder = true;
        }

        let original_mods_dir = root_dir.join("original_mods");
        if let Err(err) = std::fs::rename(&mods_dir, &original_mods_dir) {
            log::error!("Unable to move mods dir ({:?}) to {:?}:\n{:?}", &mods_dir, &original_mods_dir, err);
            return;
        }

        _ = std::fs::create_dir_all(&mods_dir);

        let copy_tracker = modal_action.push_tracker("Copying immutable mods directory".into());
        self.apply_copies_to_mods_dir(mod_copies, &mods_dir, &copy_tracker);
        copy_tracker.set_finished(ProgressTrackerFinishType::Normal);

        // Copy any additional files which aren't mods
        if !other_files.is_empty() {
            let tracker = modal_action.push_tracker("Copying extra files into mods directory".into());
            tracker.set_total(other_files.len());

            for other_file in other_files {
                let from = original_mods_dir.join(&other_file);
                let to = mods_dir.join(&other_file);

                if from.is_dir() {
                    let name = other_file.file_name().map(|s| s.to_string_lossy()).unwrap_or_default();
                    let inner = modal_action.push_tracker(format!("Copying '{}' folder", name).into());

                    _ = std::fs::create_dir_all(&to);
                    let res = crate::fs::copy_content_recursive(&from, &to, false, &|count, total| {
                        inner.set_count(count as usize);
                        inner.set_total(total as usize);
                        true
                    });

                    if let Err(err) = res {
                        log::error!("Unable to copy folder {:?} to {:?}: {}", from, to, err);
                        inner.set_finished(ProgressTrackerFinishType::Error);
                    } else {
                        inner.set_finished(ProgressTrackerFinishType::Normal);
                    }
                } else {
                    let res = crate::fs::fastcopy(&from, &to, true, false);
                    if let Err(err) = res {
                        log::error!("Unable to copy file {:?} to {:?}: {}", from, to, err);
                    }
                }

                tracker.add_count(1);
            }

            tracker.set_finished(ProgressTrackerFinishType::Normal);
        }
    }

    pub async fn apply_modpack_and_collect_mods(
        self: &Arc<Self>,
        loader: Loader,
        minecraft_version: Ustr,
        mods: &[InstanceContentSummary],
        directories: &InstanceContentDirectories,
        modal_action: &ModalAction,
    ) -> Vec<PrelaunchModCopy> {
        let mut mod_copies = Vec::new();

        struct ModpackInstall {
            aux_path: Option<PathBuf>,
            files: Vec<ModpackFile>,
        }

        let mut modpack_installs = Vec::new();
        let content_library_dir = self.directories.content_library_dir.clone();

        for summary in &*mods {
            if !summary.enabled {
                continue;
            }

            let content_summary =
                if self.download_modpack_children(summary, loader, minecraft_version, modal_action).await {
                    self.mod_metadata_manager.get_path(&directories.resolve(summary.instance_path()))
                } else {
                    summary.content_summary.clone()
                };

            let modpack = match &content_summary.extra {
                ContentType::ModrinthModpack { files, .. } => Some(files),
                ContentType::CurseforgeModpack {
                    unknown_files, files, ..
                } => {
                    if !unknown_files.is_empty() {
                        log::warn!("Unable to resolve some curseforge files, mods might be missing from modpack");
                    }
                    Some(files)
                },
                _ => {
                    let path = &summary.relative_path;

                    let extension = path.extension();
                    let content_library_path = crate::fs::create_content_library_path(
                        &content_library_dir,
                        summary.content_summary.hash,
                        extension,
                    );

                    if content_library_path.exists() {
                        mod_copies.push(PrelaunchModCopy {
                            path: path.clone(),
                            source: PrelaunchModCopySource::FromContentLibrary {
                                hash: summary.content_summary.hash,
                            },
                        });
                    } else if let Ok(file) = std::fs::read(&directories.resolve(summary.instance_path())) {
                        mod_copies.push(PrelaunchModCopy {
                            path: path.clone(),
                            source: PrelaunchModCopySource::FromBytes { bytes: file.into() },
                        });
                    }

                    None
                },
            };

            if let Some(files) = modpack {
                let filtered_files = files
                    .iter()
                    .filter(|dl| {
                        let mut id = None;
                        let mut name = None;

                        if let Some(content_summary) = &dl.summary {
                            id = content_summary.id.as_ref().map(|s| &**s);
                            name = content_summary.name.as_ref().map(|s| &**s);
                        }

                        summary.disabled_children.is_enabled(dl.default_disabled, id, name, dl.path.as_str())
                    })
                    .cloned()
                    .collect::<Vec<_>>();

                modpack_installs.push(ModpackInstall {
                    aux_path: crate::fs::pandora_aux_path_for_content(directories, &summary),
                    files: filtered_files,
                });
            }
        }

        for modpack_install in modpack_installs {
            let content_library_dir = &self.directories.content_library_dir.clone();
            let mut aux: Option<AuxiliaryContentMeta> = if let Some(aux_path) = &modpack_install.aux_path {
                Some(crate::fs::read_json(&aux_path).unwrap_or_default())
            } else {
                None
            };

            fn should_override_file(
                path: &str,
                dest: &Path,
                new_sha1: [u8; 20],
                aux: &Option<AuxiliaryContentMeta>,
            ) -> bool {
                let Some(aux) = aux else {
                    return true;
                };
                let Some(old_sha1) = aux.applied_overrides.filename_to_hash.get(path) else {
                    return true;
                };

                // Always try to override config/yosbr/ files
                if path.starts_with("config/yosbr/") {
                    return !crate::fs::check_sha1_hash(dest, new_sha1).unwrap_or(false);
                }

                let mut old_hash = [0u8; 20];
                let Ok(_) = hex::decode_to_slice(&**old_sha1, &mut old_hash) else {
                    return true;
                };

                if let Ok(matches) = crate::fs::check_sha1_hash(dest, old_hash) {
                    // Override the file if the hash on disk matches the old hash, and the override has changed
                    // This makes it so that if the file wasn't modified, it'll override with the new version
                    // But if the file was modified by the user, it'll avoid overriding
                    matches && old_hash != new_sha1
                } else {
                    // File doesn't exist, override it
                    true
                }
            }

            if !modpack_install.files.is_empty() {
                let tracker = modal_action.push_tracker("Copying modpack files".into());
                tracker.set_total(modpack_install.files.len());

                let mut aux_changed = false;

                for file in modpack_install.files {
                    let Some(rel_path) = file.instance_path() else {
                        log::warn!("Skipping mod {:?} because path cannot be determined", file.path);
                        continue;
                    };

                    if let ModpackFileSource::Builtin { bytes } = file.source {
                        if let InstancePath::InContentFolder {
                            folder: ContentFolder::Mods,
                            path,
                        } = rel_path
                        {
                            mod_copies.push(PrelaunchModCopy {
                                path,
                                source: PrelaunchModCopySource::FromBytes { bytes: bytes.clone() },
                            });
                        } else {
                            let dest_path = directories.resolve(rel_path);

                            if should_override_file(file.path.as_str(), &dest_path, file.hash, &aux) {
                                if let Some(aux) = &mut aux {
                                    let sha1 = hex::encode(file.hash);
                                    aux.applied_overrides
                                        .filename_to_hash
                                        .insert(file.path.as_str().into(), sha1.into());
                                    aux_changed = true;
                                }

                                _ = crate::fs::write_safe(&dest_path, &bytes);
                            }
                        }
                    } else {
                        if let InstancePath::InContentFolder {
                            folder: ContentFolder::Mods,
                            path,
                        } = rel_path
                        {
                            mod_copies.push(PrelaunchModCopy {
                                path,
                                source: PrelaunchModCopySource::FromContentLibrary { hash: file.hash },
                            });
                        } else {
                            let content_path = crate::fs::create_content_library_path(
                                content_library_dir,
                                file.hash,
                                rel_path.extension(),
                            );
                            let dest_path = directories.resolve(rel_path);

                            if should_override_file(file.path.as_str(), &dest_path, file.hash, &aux) {
                                if let Some(aux) = &mut aux {
                                    let sha1 = hex::encode(file.hash);
                                    aux.applied_overrides
                                        .filename_to_hash
                                        .insert(file.path.as_str().into(), sha1.into());
                                    aux_changed = true;
                                }

                                _ = std::fs::create_dir_all(dest_path.parent().unwrap());
                                _ = crate::fs::fastcopy(&content_path, &dest_path, true, false);
                            }
                        }
                    }

                    tracker.add_count(1);
                }

                if let Some(aux_path) = &modpack_install.aux_path
                    && aux_changed
                {
                    if let Ok(bytes) = serde_json::to_vec(aux.as_ref().unwrap()) {
                        _ = crate::fs::write_safe(&aux_path, &bytes);
                    }
                }

                tracker.set_finished(ProgressTrackerFinishType::Normal);
            }
        }

        mod_copies
    }

    pub fn apply_copies_to_mods_dir(
        &self,
        mod_copies: Vec<PrelaunchModCopy>,
        mods_dir: &Path,
        tracker: &ProgressTracker,
    ) {
        tracker.set_total(mod_copies.len());

        let content_library_dir = &self.directories.content_library_dir.clone();

        for mod_copy in mod_copies {
            let target_path = mod_copy.path.to_path(mods_dir);
            if let Some(parent) = target_path.parent() {
                _ = std::fs::create_dir_all(parent);
            }
            match mod_copy.source {
                PrelaunchModCopySource::FromContentLibrary { hash } => {
                    let extension = mod_copy.path.extension();
                    let path = crate::fs::create_content_library_path(&content_library_dir, hash, extension);

                    if !path.exists() {
                        log::error!("Unable to copy from content library because path doesn't exist: {:?}", path);
                    } else if let Err(err) = crate::fs::fastcopy(&path, &target_path, true, false) {
                        log::error!("Error copying mod from {:?} to {:?}:\n{:?}", path, target_path, err);
                    }
                },
                PrelaunchModCopySource::FromBytes { bytes } => {
                    if let Err(err) = std::fs::write(&target_path, &bytes) {
                        log::error!("Error writing mod to {:?}:\n{:?}", target_path, err);
                    }
                },
            }
            tracker.add_count(1);
        }
    }

    pub async fn download_modpack_children(
        self: &Arc<Self>,
        summary: &InstanceContentSummary,
        loader: Loader,
        minecraft_version: Ustr,
        modal_action: &ModalAction,
    ) -> bool {
        let mut curseforge_file_ids = Vec::new();

        let (files, fallback_source) =
            if let ContentType::ModrinthModpack { files, .. } = &summary.content_summary.extra {
                (files.to_vec(), ContentSource::ModrinthUnknown)
            } else if let ContentType::CurseforgeModpack {
                unknown_files, files, ..
            } = &summary.content_summary.extra
            {
                for unknown_file in unknown_files.iter() {
                    curseforge_file_ids.push(unknown_file.file_id);
                }

                (files.to_vec(), ContentSource::Manual)
            } else {
                return false;
            };

        let mut content_install_files = Vec::new();
        let mut manual_downloads = Vec::new();
        for file in files.iter() {
            if let Some(summary) = &file.summary
                && summary.hash == file.hash
            {
                continue;
            }

            match &file.source {
                ModpackFileSource::DownloadUrl { url, size } => {
                    content_install_files.push(ContentInstallFile {
                        replace_old: None,
                        path: file.path.as_content_install_path(),
                        download: ContentDownload::Url {
                            url: url.clone(),
                            sha1: file.hash,
                            size: *size,
                        },
                        content_source: fallback_source.clone(),
                        reason: ContentInstallReason::Modpack,
                    });
                },
                ModpackFileSource::DownloadCurseforge { file_id } => {
                    curseforge_file_ids.push(*file_id);
                },
                ModpackFileSource::Builtin { .. } => {},
            }
        }

        if !curseforge_file_ids.is_empty() {
            let tracker = modal_action.push_tracker("Requesting download URLs from CurseForge".into());
            tracker.set_total(1);

            let files_result = self
                .meta
                .fetch(CurseforgeGetFilesMetadataItem(&CurseforgeGetFilesRequest {
                    file_ids: curseforge_file_ids,
                }))
                .await;

            tracker.set_count(1);
            tracker.set_finished(ProgressTrackerFinishType::from_err(files_result.is_err()));

            let mut manual_download_files = Vec::new();
            let mut manual_download_tasks = Vec::new();

            if let Ok(files) = files_result {
                for file in files.data.iter() {
                    let sha1 = file
                        .hashes
                        .iter()
                        .find(|hash| hash.algo == CurseforgeHashAlgo::Sha1)
                        .map(|hash| &hash.value);
                    let Some(sha1) = sha1 else {
                        continue;
                    };

                    let mut hash = [0u8; 20];
                    let Ok(_) = hex::decode_to_slice(&**sha1, &mut hash) else {
                        log::warn!("File {} has invalid sha1: {}", file.file_name, sha1);
                        continue;
                    };

                    self.mod_metadata_manager.set_cached_curseforge_info(
                        file.id,
                        CachedCurseforgeFileInfo {
                            hash,
                            filename: file.file_name.clone(),
                            disabled_third_party_downloads: file.download_url.is_none(),
                        },
                    );

                    let Some(filename) = SafePath::new(&file.file_name) else {
                        log::warn!("Skipping file because of invalid filename: {}", file.file_name);
                        continue;
                    };

                    if let Some(download_url) = &file.download_url {
                        content_install_files.push(ContentInstallFile {
                            replace_old: None,
                            path: ContentInstallPath::InContentFolder {
                                folder: None,
                                path: Some(filename),
                            },
                            download: ContentDownload::Url {
                                url: download_url.clone(),
                                sha1: hash,
                                size: file.file_length as usize,
                            },
                            content_source: ContentSource::CurseforgeProject {
                                project_id: file.mod_id,
                            },
                            reason: ContentInstallReason::Modpack,
                        });
                    } else {
                        manual_download_files.push((file.clone(), hash));
                        manual_download_tasks.push(self.meta.fetch(CurseforgeProjectItem {
                            project_id: file.mod_id,
                        }));
                    }
                }
            }

            if !manual_download_tasks.is_empty() {
                let curseforge_projects = futures::future::join_all(manual_download_tasks).await;

                let zipped = curseforge_projects.into_iter().zip(manual_download_files.into_iter());
                for (project, (file, hash)) in zipped {
                    let Ok(project) = project else {
                        continue;
                    };

                    manual_downloads.push(ManualCurseforgeDownload::new(&file, &project, hash));
                }
            }
        }

        if !content_install_files.is_empty() {
            let content_install = ContentInstall {
                target: bridge::install::InstallTarget::Library,
                loader,
                minecraft_version,
                files: content_install_files.into(),
            };

            if !manual_downloads.is_empty() {
                // Unstall content & show manual downloads
                let tracker = modal_action.push_tracker("Waiting for manual downloads".into());
                tracker.add_total(1);
                _ = futures::join! {
                    self.install_content(content_install, modal_action.clone()),
                    async move {
                        self.create_manual_curseforge_download_session(manual_downloads.clone()).await;
                        tracker.add_count(1);
                        tracker.set_finished(ProgressTrackerFinishType::Normal);
                    },
                };
            } else {
                // Install content
                self.install_content(content_install, modal_action.clone()).await;
            }
            true
        } else if !manual_downloads.is_empty() {
            // Show manual downloads
            let tracker = modal_action.push_tracker("Waiting for manual downloads".into());
            tracker.add_total(1);
            self.create_manual_curseforge_download_session(manual_downloads.clone()).await;
            tracker.add_count(1);
            tracker.set_finished(ProgressTrackerFinishType::Normal);

            true
        } else {
            false
        }
    }

    pub fn create_instance_sanitized(
        &self,
        name: &str,
        version: &str,
        loader: Loader,
        loader_version: Option<ustr::Ustr>,
        icon: Option<EmbeddedOrRaw>,
        group: Option<Arc<str>>,
    ) -> Option<PathBuf> {
        let mut name = sanitize_filename::sanitize_with_options(
            name,
            sanitize_filename::Options {
                windows: true,
                ..Default::default()
            },
        );

        let name_taken = |name: &str| {
            self.instance_state.read().instances.iter().any(|i| i.name == name)
                || self.directories.instances_dir.join(name).symlink_metadata().is_ok()
        };
        if name_taken(&name) {
            let original_name = name.clone();
            for i in 1..32 {
                let new_name = format!("{original_name} ({i})");
                if !name_taken(&new_name) {
                    name = new_name;
                    break;
                }
            }
        }

        self.create_instance_configured(&name, version, loader, icon, |configuration| {
            configuration.group = group;
            configuration.preferred_loader_version = loader_version;
        })
    }

    pub fn create_instance(
        &self,
        name: &str,
        version: &str,
        loader: Loader,
        icon: Option<EmbeddedOrRaw>,
        group: Option<Arc<str>>,
    ) -> Option<PathBuf> {
        self.create_instance_configured(name, version, loader, icon, |configuration| configuration.group = group)
    }

    /// Creates an instance, letting the caller fill in the rest of its configuration before it is
    /// first written. Writing it all at once matters because the filesystem watcher loads new
    /// instance folders on its own, and would otherwise see a half-configured instance.
    pub fn create_instance_configured(
        &self,
        name: &str,
        version: &str,
        loader: Loader,
        icon: Option<EmbeddedOrRaw>,
        configure: impl FnOnce(&mut InstanceConfiguration),
    ) -> Option<PathBuf> {
        self.create_instance_configured_inner(
            &self.directories.instances_dir,
            name,
            version,
            loader,
            icon,
            false,
            configure,
        )
    }

    pub fn create_instance_configured_inner(
        &self,
        parent_dir: &Path,
        name: &str,
        version: &str,
        loader: Loader,
        icon: Option<EmbeddedOrRaw>,
        is_server: bool,
        configure: impl FnOnce(&mut InstanceConfiguration),
    ) -> Option<PathBuf> {
        let kind = if is_server { "server" } else { "instance" };
        log::info!("Creating {kind} {name}");
        if !crate::fs::is_single_component_path_str(&name) {
            self.send
                .send_warning(format!("Unable to create {kind}, name must not be a path: {}", name));
            return None;
        }
        if !sanitize_filename::is_sanitized_with_options(
            &*name,
            sanitize_filename::OptionsForCheck {
                windows: true,
                ..Default::default()
            },
        ) {
            self.send.send_warning(format!("Unable to create {kind}, name is invalid: {}", name));
            return None;
        }
        if self.instance_state.read().is_name_taken(name, None, is_server) {
            self.send.send_warning(format!("Unable to create {kind}, name is already used"));
            return None;
        }

        let instance_dir = parent_dir.join(name);
        let info_path = instance_dir.join("info_v1.json");
        let mut instance_info = InstanceConfiguration::new(version.into(), loader);
        if !is_server {
            instance_info.sandbox = self.config.lock().get().sandbox_by_default;
        }
        configure(&mut instance_info);
        if instance_info.game != schema::game::GameId::Minecraft {
            self.send.send_error(format!("Unable to create {kind} in the Minecraft registry"));
            return None;
        }

        let watch_target = if is_server {
            WatchTarget::ServersDir
        } else {
            WatchTarget::InstancesDir
        };
        self.file_watching
            .write()
            .watch_filesystem(parent_dir.to_path_buf().into(), watch_target);

        // Reserve a new directory even if an existing folder is absent from the live registry.
        if let Err(error) = std::fs::create_dir_all(parent_dir).and_then(|()| std::fs::create_dir(&instance_dir)) {
            self.send.send_error(format!("Unable to create {kind} folder for {name}: {error}"));
            return None;
        }

        match icon {
            Some(EmbeddedOrRaw::Embedded(e)) => {
                instance_info.instance_fallback_icon = Some(e.into());
            },
            Some(EmbeddedOrRaw::Raw(image_bytes)) => {
                let Some(format) = crate::instance::IconFormat::from_bytes(&image_bytes) else {
                    self.send.send_error("Unable to apply icon: only png and gif are supported");
                    return None;
                };

                format.clear_others(&instance_dir);
                if crate::fs::write_safe(&instance_dir.join(format.file_name()), &*image_bytes).is_err() {
                    self.send.send_error("Unable to save instance icon");
                }
            },
            None => {},
        }

        crate::fs::write_safe(&info_path, serde_json::to_string(&instance_info).unwrap().as_bytes()).unwrap();

        Some(instance_dir.clone())
    }

    pub async fn rename_instance(self: &Arc<Self>, id: InstanceID, name: &str) {
        if !crate::fs::is_single_component_path_str(&name) {
            self.send
                .send_warning(format!("Unable to rename instance, name must not be a path: {}", name));
            return;
        }
        if !sanitize_filename::is_sanitized_with_options(
            &*name,
            sanitize_filename::OptionsForCheck {
                windows: true,
                ..Default::default()
            },
        ) {
            self.send.send_warning(format!("Unable to rename instance, name is invalid: {}", name));
            return;
        }
        let mut instance_state = self.instance_state.write();
        let is_server = instance_state.instances.get(id).map_or(false, |inst| inst.configuration.get_ref().server.is_some());
        if instance_state.is_name_taken(name, Some(id), is_server) {
            let kind = if is_server { "server" } else { "instance" };
            self.send.send_warning(format!("Unable to rename {kind}, name is already used"));
            return;
        }
        let Some(instance) = instance_state.instances.get_mut(id) else {
            return;
        };

        if instance.folder_name() == Some(name) {
            // Back to the name its folder still has, which calls off a rename waiting for it to stop
            if instance.name != name {
                let old_name = std::mem::replace(&mut instance.name, name.into());
                instance.rename_folder_when_stopped = false;
                self.send.send(instance.create_modify_message());
                self.follow_instance_rename(&mut instance_state, id, &old_name, name);
            }
            return;
        }

        if !instance.is_stopped() {
            // The game was given its folder by path, so moving the folder now would pull it out
            // from under the game, which then finds its server list and worlds gone and writes
            // its settings into a folder that no longer exists. The new name shows straight
            // away, and the folder follows once the game stops
            let old_name = std::mem::replace(&mut instance.name, name.into());
            instance.rename_folder_when_stopped = true;
            self.send.send(instance.create_modify_message());
            self.follow_instance_rename(&mut instance_state, id, &old_name, name);
            return;
        }

        self.move_instance_folder(&mut instance_state, id, name);
    }

    /// Renames the folder of the instance `id` to `name`. The filesystem watcher sees the rename
    /// and updates the instance from it.
    fn move_instance_folder(self: &Arc<Self>, instance_state: &mut BackendStateInstances, id: InstanceID, name: &str) {
        let Some(instance) = instance_state.instances.get_mut(id) else {
            return;
        };
        instance.rename_folder_when_stopped = false;

        if cfg!(windows) {
            self.file_watching.write().unwatch_subdirectories_of_instance(id);
            instance.mark_all_dirty(self, false);
        }

        let is_server = instance.configuration.get_ref().server.is_some();
        let parent_dir = if is_server {
            &self.directories.servers_dir
        } else {
            &self.directories.instances_dir
        };
        let new_instance_dir = parent_dir.join(name);
        let Err(err) = std::fs::rename(&instance.root_path, new_instance_dir) else {
            return;
        };

        self.send.send_error(format!("Unable to rename instance folder: {}", err));
        if cfg!(windows) {
            instance.rewatch_directories(&mut self.file_watching.write());
        }

        // A rename that waited for the instance to stop has already given it the new name
        if let Some(folder_name) = instance.folder_name().map(Ustr::from)
            && instance.name != folder_name
        {
            let old_name = std::mem::replace(&mut instance.name, folder_name);
            self.send.send(instance.create_modify_message());
            self.follow_instance_rename(instance_state, id, &old_name, &folder_name);
        }
    }

    /// Carries out what had to wait for the instance `id` to stop: deleting it, or renaming its
    /// folder to the name it was given while it ran.
    fn apply_deferred_changes(self: &Arc<Self>, instance_state: &mut BackendStateInstances, id: InstanceID) {
        let Some(instance) = instance_state.instances.get_mut(id) else {
            return;
        };
        if !instance.is_stopped() {
            return;
        }

        if let Some(action) = instance.delete_when_stopped.take() {
            instance.rename_folder_when_stopped = false;
            self.begin_instance_deletion(instance_state, id, action);
        } else if instance.rename_folder_when_stopped {
            let name = instance.name;
            self.move_instance_folder(instance_state, id, &name);
        }
    }

    /// Updates what refers to the instance `id` by name once it's renamed: the servers made from
    /// it, and the shortcuts made to launch it.
    pub fn follow_instance_rename(
        &self,
        instance_state: &mut BackendStateInstances,
        id: InstanceID,
        old_name: &str,
        new_name: &str,
    ) {
        if old_name == new_name {
            return;
        }

        for instance in instance_state.instances.iter_mut() {
            let is_linked = instance
                .configuration
                .get()
                .server
                .as_ref()
                .is_some_and(|server| server.linked_instance.as_deref() == Some(old_name));
            if !is_linked {
                continue;
            }
            instance.configuration.modify(|configuration| {
                if let Some(server) = &mut configuration.server {
                    server.linked_instance = Some(new_name.into());
                }
            });
            self.send.send(instance.create_modify_message());
        }

        // Shortcuts start the instance by name, so they'd stop working
        let Some(instance) = instance_state.instances.get_mut(id) else {
            return;
        };
        if instance.configuration.get().created_shortcuts.is_empty() {
            return;
        }
        let (executable, args) = bridge::launcher::shortcut_command(&["--run-instance", new_name]);
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let shortcuts: Vec<Arc<str>> = instance
            .configuration
            .get()
            .created_shortcuts
            .iter()
            .map(|path| PathBuf::from(&**path))
            .filter(|path| path.exists())
            .filter_map(|path| crate::shortcut::update_shortcut(path, old_name, new_name, &executable, &args))
            .map(|path| path.to_string_lossy().into())
            .collect();
        instance.configuration.modify(|configuration| configuration.created_shortcuts = shortcuts);
    }

    /// Asks the instance's processes to close, and kills them if they haven't within 3 seconds.
    pub fn kill_instance(&self, instance: &mut Instance) {
        self.servers.mark_stopping(instance.id);

        for (process, _) in instance.closing_processes.drain(..) {
            let result = process.kill();

            if let Err(err) = result {
                self.send.send_error("Failed to kill instance");
                log::error!("Failed to kill instance: {err:?}");
            }
        }

        let now = Instant::now();
        for mut process in instance.processes.drain(..) {
            let mut result = process.close();
            if result.is_err() {
                result = process.kill();
            } else {
                instance.closing_processes.push((process, now + Duration::from_secs(3)));
            }

            if let Err(err) = result {
                self.send.send_error("Failed to kill instance");
                log::error!("Failed to kill instance: {err:?}");
            }
        }

        instance.update_session();
        self.send.send(instance.create_modify_message());
        self.restore_mods_folder_if_stopped(instance);
    }

    pub fn relocate_folder(&self, from: &Path, to: &Path) {
        if self.active_instance_deletions.load(Ordering::Relaxed) != 0 {
            self.send.send_warning("Wait for instance deletion to finish before moving the launcher folder");
            return;
        }
        let Ok(canonical_from) = from.canonicalize() else {
            return;
        };

        if canonical_from == to {
            return;
        }
        if from.starts_with(to) {
            self.send.send_warning("Unable to relocate to parent of source folder");
            return;
        }
        if to.starts_with(&canonical_from) {
            self.send.send_warning("Unable to relocate to child of source folder");
            return;
        }
        if to != from && to.starts_with(&from) {
            self.send.send_warning("Unable to relocate to child of default folder");
            return;
        }

        let instance_state = self.instance_state.write();
        if instance_state.instances.iter().any(|instance| {
            instance.root_path.starts_with(from) && (!instance.is_stopped() || instance.delete_when_stopped.is_some())
        }) {
            self.send.send_warning("Cannot relocate folder while instance is running");
            return;
        }

        if to != from && let Err(err) = std::fs::remove_dir(&to) && err.kind() != std::io::ErrorKind::NotFound {
            self.send.send_warning(format!("Cannot relocate folder: {err}"));
            return;
        }

        let mut file_watching = self.file_watching.write();
        let watch_guard = file_watching.disable_watching(from);

        #[cfg(windows)]
        if let Ok(target) = junction::get_target(from) {
            if to == from {
                _ = junction::delete(to);
            }

            if let Err(err) = crate::fs::rename_with_fallback_across_devices(&target, to) {
                log::error!("Unable to move files from {target:?} to {to:?}: {err:?}");
                self.send.send_error(format!("Unable to move files: {err}"));
                return;
            }

            if to != from {
                _ = junction::delete(from);
                if let Err(err) = junction::create(to, from) {
                    log::error!("Error while creating junction to moved folder: {err:?}");
                    self.send.send_error(format!("Error while creating junction to moved folder: {err}"));
                    return;
                }
            }
        };

        if let Ok(target) = std::fs::read_link(from) {
            if to == from {
                _ = std::fs::remove_file(from);
            }

            if let Err(err) = crate::fs::rename_with_fallback_across_devices(&target, to) {
                log::error!("Unable to move folder from {target:?} to {to:?}: {err:?}");
                self.send.send_error(format!("Unable to move folder: {err}"));
                return;
            }

            if to != from {
                _ = std::fs::remove_file(from);

                #[cfg(unix)]
                if let Err(err) = std::os::unix::fs::symlink(to, from) {
                    log::error!("Error while linking to moved folder: {err:?}");
                    self.send.send_error(format!("Error while linking to moved folder: {err}"));
                    return;
                }
                #[cfg(windows)]
                if let Err(err) = std::os::windows::fs::symlink_dir(to, from) {
                    log::error!("Error while linking to moved folder: {err:?}");
                    if let Err(err) = junction::create(to, from) {
                        log::error!("Error while creating junction to moved folder: {err:?}");
                        self.send.send_error(format!("Error while creating junction to moved folder: {err}"));
                        return;
                    }
                }
                #[cfg(not(any(unix, windows)))]
                compile_error!("Unsupported platform");
            }

            return;
        }

        if to != from {
            if let Err(err) = crate::fs::rename_with_fallback_across_devices(from, to) {
                log::error!("Unable to move folder: {err:?}");
                self.send.send_error(format!("Unable to move folder: {err}"));
                return;
            }

            #[cfg(unix)]
            if let Err(err) = std::os::unix::fs::symlink(to, from) {
                log::error!("Error while linking to moved folder: {err:?}");
                self.send.send_error(format!("Error while linking to moved folder: {err}"));
                return;
            }
            #[cfg(windows)]
            if let Err(err) = junction::create(to, from) {
                log::error!("Error while creating junction to moved folder: {err:?}");
                self.send.send_error(format!("Error while creating junction to moved folder: {err}"));
                return;
            }
            #[cfg(not(any(unix, windows)))]
            compile_error!("Unsupported platform");
        }

        drop(watch_guard);
    }

    pub async fn get_login_info(
        &self,
        modal_action: &ModalAction,
        instance_account: Option<Uuid>,
    ) -> Option<MinecraftLoginInfo> {
        let selected_account_with_name = {
            let mut account_info = self.account_info.write();
            let account_info = account_info.get();

            if let Some(uuid) = instance_account.or(account_info.selected_account) {
                if let Some(account) = account_info.accounts.get(&uuid) {
                    if account.offline {
                        return Some(MinecraftLoginInfo {
                            uuid,
                            username: account.username.clone(),
                            access_token: None,
                            offline_skin: account.offline_skin.clone(),
                        });
                    }
                    Some((uuid, account.username.clone()))
                } else {
                    None
                }
            } else {
                None
            }
        };

        let selected_account = selected_account_with_name.as_ref().map(|v| v.0);
        let Some((profile, access_token)) = self.login_flow(modal_action, selected_account).await else {
            if let Some((uuid, username)) = selected_account_with_name {
                self.send.send_error("Unable to log into Minecraft account, using offline mode...");
                return Some(MinecraftLoginInfo {
                    uuid,
                    username,
                    access_token: None,
                    offline_skin: None,
                });
            }

            return None;
        };

        Some(MinecraftLoginInfo {
            uuid: profile.id,
            username: profile.name.clone(),
            access_token: Some(access_token),
            offline_skin: None,
        })
    }
}

#[cfg(test)]
mod discovery_tests {
    use super::*;

    #[test]
    fn only_missing_metadata_is_quiet_during_discovery() {
        let dir = std::env::temp_dir().join(format!("pandora-discovery-{}", Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        let _cleanup = scopeguard::guard(&dir, |path| {
            _ = std::fs::remove_dir_all(path);
        });
        let info = dir.join("info_v1.json");
        assert!(missing_instance_metadata(&dir));
        std::fs::write(&info, b"broken").unwrap();
        assert!(!missing_instance_metadata(&dir));
        assert!(Instance::load_from_folder(&dir).is_err());
        #[cfg(unix)]
        {
            std::fs::remove_file(&info).unwrap();
            std::os::unix::fs::symlink(dir.join("missing"), &info).unwrap();
            assert!(!missing_instance_metadata(&dir));
        }
    }
}

pub struct WatchDisableState<'a> {
    file_watching: &'a mut BackendStateFileWatching,
    paths: Vec<Arc<Path>>,
}

impl<'a> Drop for WatchDisableState<'a> {
    fn drop(&mut self) {
        for path in self.paths.drain(..) {
            if let Err(err) = self.file_watching.watcher.watch(&path, notify::RecursiveMode::NonRecursive) {
                log::error!("Unable to watch filesystem: {:?}", err);
            }
        }
    }
}

impl BackendStateFileWatching {
    pub fn watch_filesystem(&mut self, path: Arc<Path>, target: WatchTarget) {
        let Ok(canonical) = path.canonicalize() else {
            return;
        };

        let canonical: Arc<Path> = if canonical == &*path {
            path.clone()
        } else {
            let is_just_long_path_prefixed = if cfg!(windows) {
                let canonical_bytes = canonical.as_os_str().as_encoded_bytes();
                let path_bytes = path.as_os_str().as_encoded_bytes();
                canonical_bytes.len() == path_bytes.len() + 4
                    && &canonical_bytes[..4] == b"\\\\?\\"
                    && &canonical_bytes[4..] == path_bytes
            } else {
                false
            };
            if is_just_long_path_prefixed {
                path.clone()
            } else {
                canonical.into()
            }
        };

        if let Some(old_path) = self.watch_target_to_path.get(&target)
            && old_path == &path
        {
            let old_canonical = self.symlink_link_to_src.get(old_path).cloned().unwrap_or(old_path.clone());
            if old_canonical == canonical {
                return;
            }
        }

        if path == canonical {
            log::debug!("Watching {:?} as {:?}", path, target);
        } else {
            log::debug!("Watching {:?} (real path {:?}) as {:?}", path, canonical, target);
        }

        if let Err(err) = self.watcher.watch(&path, notify::RecursiveMode::NonRecursive) {
            log::error!("Unable to watch filesystem: {:?}", err);
            return;
        }

        if let Some(old_path) = self.watch_target_to_path.get(&target) {
            self.remove(&old_path.clone());
        }

        self.watching.insert(path.clone(), target);
        self.watch_target_to_path.insert(target, path.clone());

        if canonical != path {
            self.symlink_src_to_links.entry(canonical.clone()).or_default().insert(path.clone());
            self.symlink_link_to_src.insert(path, canonical);
        }
    }

    pub fn disable_watching<'a>(&'a mut self, path: &Path) -> WatchDisableState<'a> {
        let mut paths = Vec::new();

        for watching in self.watching.keys() {
            if watching.starts_with(path) && self.watcher.unwatch(watching).is_ok() {
                paths.push(watching.clone());
            }
        }

        WatchDisableState {
            file_watching: self,
            paths,
        }
    }

    pub fn get_target(&self, path: &Path) -> Option<&WatchTarget> {
        self.watching.get(path)
    }

    pub fn remove(&mut self, path: &Path) -> Option<WatchTarget> {
        if let Some(src) = self.symlink_link_to_src.remove(path) {
            if let Some(links) = self.symlink_src_to_links.get_mut(&src) {
                links.shift_remove(path);
                if links.is_empty() {
                    self.symlink_src_to_links.remove(&src);
                }
            }
        }
        if let Some(target) = self.watching.remove(path) {
            self.watch_target_to_path.remove(&target);
            Some(target)
        } else {
            None
        }
    }

    pub(crate) fn unwatch_instance(&mut self, id: InstanceID, root: &Path) {
        self.unwatch_subdirectories_of_instance(id);
        if self.remove(root).is_some() {
            _ = self.watcher.unwatch(root);
        }
    }

    pub fn unwatch_subdirectories_of_instance(&mut self, id: InstanceID) {
        let targets = [
            WatchTarget::InstanceDotMinecraftDir { id },
            WatchTarget::InstanceWorldDir { id },
            WatchTarget::InstanceSavesDir { id },
            WatchTarget::InstanceScreenshotsDir { id },
        ];
        let content_folder_targets = ContentFolder::iter().map(|folder| WatchTarget::InstanceContentDir { id, folder });
        for target in targets.into_iter().chain(content_folder_targets) {
            if let Some(path) = self.watch_target_to_path.remove(&target) {
                self.remove(&path);
                _ = self.watcher.unwatch(&path);
            };
        }
    }

    pub fn all_paths(&self, path: Arc<Path>) -> Vec<Arc<Path>> {
        let mut paths = Vec::new();

        if self.watching.contains_key(&path) {
            paths.push(path.clone());
        } else if let Some(parent) = path.parent()
            && self.watching.contains_key(parent)
        {
            paths.push(path.clone());
        }

        if let Some(links) = self.symlink_src_to_links.get(&path) {
            for link in links {
                if self.watching.contains_key(link) {
                    paths.push(link.clone());
                } else if let Some(link_parent) = link.parent()
                    && self.watching.contains_key(link_parent)
                {
                    paths.push(link.clone());
                }
            }
        }

        if let Some(parent) = path.parent()
            && let Some(filename) = path.file_name()
        {
            if let Some(links) = self.symlink_src_to_links.get(parent) {
                for link_parent in links {
                    let child_link: Arc<Path> = link_parent.join(filename).into();
                    if self.watching.contains_key(&child_link) {
                        paths.push(child_link.clone());
                    } else if self.watching.contains_key(link_parent) {
                        paths.push(child_link.clone());
                    }
                }
            }
        }

        paths
    }
}

#[derive(thiserror::Error, Debug)]
pub enum LoginError {
    #[error("Login stage error: Backwards")]
    LoginStageErrorBackwards,
    #[error("Login stage error: Didn't change")]
    LoginStageErrorDidntChange,
    #[error("Process authorization error: {0}")]
    ProcessAuthorizationError(#[from] ProcessAuthorizationError),
    #[error("Microsoft authorization error: {0}")]
    MsaAuthorizationError(#[from] MsaAuthorizationError),
    #[error("XboxLive authentication error: {0}")]
    XboxAuthenticateError(#[from] XboxAuthenticateError),
    #[error("Needs user interaction")]
    NeedsUserInteraction,
    #[error("Cancelled by user")]
    CancelledByUser,
}

pub struct PrelaunchModCopy {
    path: SafePath,
    source: PrelaunchModCopySource,
}

enum PrelaunchModCopySource {
    FromContentLibrary { hash: [u8; 20] },
    FromBytes { bytes: Arc<[u8]> },
}
