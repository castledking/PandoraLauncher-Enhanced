use std::{
    collections::HashSet,
    hash::{DefaultHasher, Hash, Hasher},
    io::Read,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Instant, SystemTime, UNIX_EPOCH},
};

use anyhow::Context;
use base64::Engine;
use bridge::{
    instance::{
        ContentFolder, ContentSummary, ContentUpdateContext, ContentUpdateStatus, InstanceContentID, InstanceContentSummary, InstanceID, InstancePath, InstancePlaytime, InstanceScreenshotSummary, InstanceServerSummary, InstanceStatus, InstanceWorldSummary
    }, keep_alive::KeepAliveHandle, message::{BridgeDataLoadState, MessageToFrontend}, notify_signal::{KeepAliveNotifySignal, KeepAliveNotifySignalHandle}, safe_path::SafePath,
};
use command::PandoraProcess;
use enum_map::EnumMap;
use futures::FutureExt;
use rustc_hash::FxHashSet;
use schema::{
    auxiliary::AuxiliaryContentMeta, instance::InstanceConfiguration, loader::Loader, unique_bytes::UniqueBytes,
};
use serde::{Deserialize, Serialize};
use strum::IntoEnumIterator;
use thiserror::Error;

use ustr::Ustr;

use crate::{
    BackendState, BackendStateFileWatching, WatchTarget,
    fs::{FolderChanges, IoOrSerializationError},
    id_slab::{GetId, Id},
    launcher_import,
    mod_metadata::{ContentUpdateAction, ContentUpdateKey, ModMetadataManager},
    persistent::Persistent,
    server_list_pinger::{PingResult, ServerListPinger},
};

#[derive(Debug)]
pub struct Instance {
    pub id: InstanceID,
    pub root_path: Arc<Path>,
    pub dot_minecraft_path: Arc<Path>,
    pub server_dat_path: Arc<Path>,
    pub saves_path: Arc<Path>,
    pub name: Ustr,
    pub icon: Option<UniqueBytes>,
    pub configuration: Persistent<InstanceConfiguration>,
    pub stats: Persistent<InstanceStats>,

    pub launch_keepalive: Option<KeepAliveHandle>,
    /// Keep the local files until all games using this instance have exited.
    pub(crate) local_skins: Vec<crate::launch::offline_skin::LocalSkin>,
    pub processes: Vec<PandoraProcess>,
    pub closing_processes: Vec<(PandoraProcess, Instant)>,
    session_started_at: Option<Instant>,

    pub worlds_state: BridgeDataLoadState,
    dirty_worlds: FolderChanges,
    pending_worlds_load: Option<KeepAliveNotifySignalHandle>,
    worlds: Option<Arc<[InstanceWorldSummary]>>,

    pub servers_state: BridgeDataLoadState,
    dirty_servers: bool,
    pending_servers_load: Option<KeepAliveNotifySignalHandle>,
    servers: Option<Arc<[InstanceServerSummary]>>,

    pub screenshots_path: Arc<Path>,
    pub screenshots_state: BridgeDataLoadState,
    dirty_screenshots: bool,
    pending_screenshots_load: Option<KeepAliveNotifySignalHandle>,
    screenshots: Option<Arc<[InstanceScreenshotSummary]>>,

    content_generation: usize,

    pub frozen_mods_folder: bool,
    pub content_state: enum_map::EnumMap<ContentFolder, ContentFolderState>,

    /// Set when the instance was renamed while running. `name` already has the new name, and the
    /// folder is renamed to match once it stops, since the game has its folder open by path.
    pub rename_folder_when_stopped: bool,
    /// Set when the instance was deleted while running. It's stopped, then deleted once it has.
    pub delete_when_stopped: Option<bridge::modal_action::ModalAction>,
    /// Set while the game is running, for when it closes.
    pub post_exit_hook: Option<crate::launch::hooks::PostExitHook>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct InstanceStats {
    pub total_playtime_secs: u64,
    pub session_count: u64,
    #[serde(default)]
    pub last_played_unix_ms: Option<i64>,
}

#[derive(Debug)]
pub struct ContentFolderState {
    pub path: Arc<Path>,
    pub load_state: BridgeDataLoadState,
    dirty_paths: FolderChanges,
    generation: usize,
    pending_load: Option<KeepAliveNotifySignalHandle>,
    pub(crate) summaries: Option<Arc<[InstanceContentSummary]>>,
}

impl ContentFolderState {
    pub fn new(path: Arc<Path>) -> Self {
        Self {
            path,
            load_state: BridgeDataLoadState::default(),
            dirty_paths: FolderChanges::all_dirty(),
            generation: 0,
            pending_load: None,
            summaries: None,
        }
    }
}

impl Id for InstanceID {
    fn get_index(&self) -> usize {
        self.index
    }
}

impl GetId for Instance {
    type Id = InstanceID;

    fn get_id(&self) -> Self::Id {
        self.id
    }
}

#[derive(Error, Debug)]
pub enum InstanceLoadError {
    #[error("This game has no installed instance provider: {0}")]
    UnsupportedGame(&'static str),
    #[error("Not a directory")]
    NotADirectory,
    #[error("An I/O error occured while trying to read the instance")]
    IoError(#[from] std::io::Error),
    #[error("A serialization error occured while trying to read the instance")]
    SerdeError(#[from] serde_json::Error),
}

impl From<IoOrSerializationError> for InstanceLoadError {
    fn from(value: IoOrSerializationError) -> Self {
        match value {
            IoOrSerializationError::Io(error) => Self::IoError(error),
            IoOrSerializationError::Serialization(error) => Self::SerdeError(error),
        }
    }
}

pub struct InstanceContentDirectories {
    pub dot_minecraft: Arc<Path>,
    pub content_folders: EnumMap<ContentFolder, Arc<Path>>,
}

impl InstanceContentDirectories {
    pub fn resolve(&self, instance_path: InstancePath) -> PathBuf {
        match instance_path {
            InstancePath::InDotMinecraft(safe_path) => safe_path.to_path(&self.dot_minecraft),
            InstancePath::InContentFolder { folder, path } => path.to_path(&self.content_folders[folder]),
        }
    }
}

impl Instance {
    pub fn should_send_notifications(&self) -> bool {
        return self.name != schema::quickplay::INSTANCE_NAME;
    }

    pub fn on_root_renamed(&mut self, backend: &Arc<BackendState>, path: &Path) {
        log::info!("Instance {:?} has been moved to {:?}", self.root_path, path);

        self.name = path.file_name().unwrap().to_string_lossy().into_owned().into();
        self.root_path = path.into();
        // Whatever moved it, the name now matches the folder again
        self.rename_folder_when_stopped = false;
        self.configuration = Persistent::load_or(path.join("info_v1.json").into(), self.configuration.get().clone());
        self.stats = Persistent::load_or(path.join("stats_v1.json").into(), self.stats.get().clone());

        let mut dot_minecraft_path = path.to_owned();
        dot_minecraft_path.push(".minecraft");

        let is_server = self.configuration.get().server.is_some();
        for content_folder in ContentFolder::iter() {
            self.content_state[content_folder].path =
                content_folder_path(&dot_minecraft_path, content_folder, is_server).into();
            self.mark_content_dirty(backend, content_folder, FolderChanges::all_dirty(), true);
        }

        self.server_dat_path = dot_minecraft_path.join("servers.dat").into();
        self.mark_servers_dirty(backend, true);

        self.saves_path = dot_minecraft_path.join("saves").into();
        self.mark_world_dirty(backend, FolderChanges::all_dirty(), true);

        self.screenshots_path = dot_minecraft_path.join("screenshots").into();
        self.mark_screenshots_dirty(backend, true);

        self.dot_minecraft_path = dot_minecraft_path.into();
    }

    pub fn rewatch_directories(&mut self, file_watching: &mut BackendStateFileWatching) {
        let mut watch_dot_minecraft = false;

        if self.servers_state.is_not_unloaded() {
            watch_dot_minecraft = true;
        }

        if self.worlds_state.is_not_unloaded() {
            file_watching.watch_filesystem(self.saves_path.clone(), WatchTarget::InstanceSavesDir { id: self.id });
            watch_dot_minecraft = true;
        }

        if self.screenshots_state.is_not_unloaded() {
            file_watching.watch_filesystem(self.screenshots_path.clone(), WatchTarget::InstanceScreenshotsDir { id: self.id });
            watch_dot_minecraft = true;
        }

        for folder in ContentFolder::iter() {
            if self.content_state[folder].load_state.is_not_unloaded() {
                file_watching.watch_filesystem(
                    self.content_state[folder].path.clone(),
                    WatchTarget::InstanceContentDir { id: self.id, folder },
                );
                watch_dot_minecraft = true;
            }
        }

        if watch_dot_minecraft {
            file_watching.watch_filesystem(
                self.dot_minecraft_path.clone(),
                WatchTarget::InstanceDotMinecraftDir { id: self.id },
            );
        }
    }

    pub fn mark_all_dirty(&mut self, backend: &Arc<BackendState>, reload: bool) {
        for content_folder in ContentFolder::iter() {
            self.mark_content_dirty(backend, content_folder, FolderChanges::all_dirty(), reload);
        }
        self.mark_servers_dirty(backend, reload);
        self.mark_world_dirty(backend, FolderChanges::all_dirty(), reload);
        self.mark_screenshots_dirty(backend, reload);
    }

    // todo: we can remove the second return argument because the content folder is now stored on the instancecontentsummary
    pub fn try_get_content(&self, id: InstanceContentID) -> Option<(&InstanceContentSummary, ContentFolder)> {
        for (folder, state) in &self.content_state {
            if state.generation == id.generation {
                let summaries = state.summaries.as_ref()?;
                let content = summaries.get(id.index)?;
                return Some((content, folder));
            }
        }
        None
    }

    pub fn get_active_content_directories(&self) -> InstanceContentDirectories {
        let content_folders = EnumMap::from_fn(|folder| {
            if folder == ContentFolder::Mods && self.frozen_mods_folder {
                self.root_path.join("original_mods").into()
            } else {
                self.content_state[folder].path.clone()
            }
        });
        InstanceContentDirectories {
            dot_minecraft: self.dot_minecraft_path.clone(),
            content_folders,
        }
    }

    pub async fn load_worlds(backend: Arc<BackendState>, id: InstanceID) -> Option<Arc<[InstanceWorldSummary]>> {
        Self::load_worlds_inner(backend, id).await
    }

    fn load_worlds_inner(
        backend: Arc<BackendState>,
        id: InstanceID,
    ) -> futures::future::BoxFuture<'static, Option<Arc<[InstanceWorldSummary]>>> {
        async move {
            let mut await_pending: Option<KeepAliveNotifySignalHandle> = None;

            let (future, keep_alive) = loop {
                if let Some(pending) = await_pending {
                    pending.await_notification().await;
                }

                let mut guard = backend.instance_state.write();
                let this = guard.instances.get_mut(id)?;

                if let Some(pending) = &this.pending_worlds_load
                    && !pending.is_notified()
                {
                    await_pending = Some(pending.clone());
                    continue;
                }

                let mut file_watching = backend.file_watching.write();
                file_watching.watch_filesystem(
                    this.dot_minecraft_path.clone(),
                    WatchTarget::InstanceDotMinecraftDir { id: this.id },
                );
                file_watching.watch_filesystem(this.saves_path.clone(), WatchTarget::InstanceSavesDir { id: this.id });

                let (all_dirty, dirty_paths) = this.dirty_worlds.take();
                let saves_path = this.saves_path.clone();
                let future = if let Some(last) = &this.worlds
                    && !all_dirty
                {
                    if !dirty_paths.is_empty() {
                        let last = last.clone();
                        tokio::task::spawn_blocking(move || Self::load_worlds_dirty(&saves_path, dirty_paths, last))
                    } else {
                        return Some(last.clone());
                    }
                } else {
                    tokio::task::spawn_blocking(move || Self::load_worlds_all(&saves_path))
                };

                let keep_alive = KeepAliveNotifySignal::new();
                this.pending_worlds_load = Some(keep_alive.create_handle());
                this.worlds_state.load_started();

                break (future, keep_alive);
            };

            let worlds = future.await.unwrap();

            let mut guard = backend.instance_state.write();
            let this = guard.instances.get_mut(id)?;

            let saves_path = this.saves_path.clone();
            this.worlds = Some(worlds.clone());
            this.worlds_state.load_finished();
            let should_load = this.worlds_state.should_load();
            drop(guard);

            backend.send.send(MessageToFrontend::InstanceWorldsUpdated {
                id,
                worlds: Arc::clone(&worlds),
            });

            let mut file_watching = backend.file_watching.write();
            for summary in worlds.iter() {
                let path = summary.path(&saves_path);
                file_watching.watch_filesystem(path.into(), WatchTarget::InstanceWorldDir { id });
            }
            drop(file_watching);

            keep_alive.notify();
            if should_load {
                tokio::task::spawn(Self::load_worlds_inner(backend.clone(), id));
            }
            Some(worlds)
        }
        .boxed()
    }

    pub(crate) fn load_worlds_all(saves_path: &Path) -> Arc<[InstanceWorldSummary]> {
        log::info!("Loading all worlds in {:?}", saves_path);

        let Ok(directory) = std::fs::read_dir(&saves_path) else {
            return [].into();
        };

        let mut count = 0;
        let mut summaries = Vec::with_capacity(64);

        for entry in directory {
            if count >= 64 {
                break;
            }

            let Ok(entry) = entry else {
                log::error!("Error reading directory in saves folder: {:?}", entry.unwrap_err());
                continue;
            };
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }

            let file_name = entry.file_name();
            let Some(file_name) = file_name.to_str() else {
                continue;
            };
            let Some(relative_path) = SafePath::new(file_name) else {
                continue;
            };

            count += 1;

            match load_world_summary(saves_path, relative_path) {
                Ok(summary) => {
                    summaries.push(summary);
                },
                Err(err) => {
                    log::error!("Error loading world summary: {:?}", err);
                },
            }
        }

        summaries.sort_by_key(|s| -s.last_played);

        summaries.into()
    }

    fn load_worlds_dirty(
        folder: &Path,
        dirty: FxHashSet<SafePath>,
        last: Arc<[InstanceWorldSummary]>,
    ) -> Arc<[InstanceWorldSummary]> {
        log::debug!("Loading changed worlds");
        log::trace!("Changed worlds: {:?}", dirty);

        let mut summaries = Vec::with_capacity(64);

        let mut count = 0;

        for path in dirty.iter() {
            if count >= 64 {
                break;
            }

            if !path.to_path(folder).is_dir() {
                continue;
            }

            count += 1;

            match load_world_summary(folder, path.clone()) {
                Ok(summary) => {
                    summaries.push(summary);
                },
                Err(err) => {
                    log::error!("Error loading world summary: {:?}", err);
                },
            }
        }

        for old_summary in &*last {
            if !dirty.contains(&old_summary.relative_path) && old_summary.path(folder).exists() {
                summaries.push(old_summary.clone());
            }
        }

        summaries.sort_by_key(|s| -s.last_played);

        if summaries.len() > 64 {
            summaries.truncate(64);
        }

        summaries.into()
    }

    pub async fn load_servers(backend: Arc<BackendState>, id: InstanceID) -> Option<Arc<[InstanceServerSummary]>> {
        Self::load_servers_inner(backend, id).await
    }

    pub async fn reorder_servers(backend: Arc<BackendState>, id: InstanceID, from_index: usize, to_index: usize) {
        let server_dat_path = {
            let guard = backend.instance_state.read();
            let Some(instance) = guard.instances.get(id) else {
                return;
            };
            instance.server_dat_path.clone()
        };

        if let Err(error) = move_server(&server_dat_path, from_index, to_index) {
            log::error!("{error}");
            backend.send.send_error(error.as_str());
        }
    }

    fn load_servers_inner(
        backend: Arc<BackendState>,
        id: InstanceID,
    ) -> futures::future::BoxFuture<'static, Option<Arc<[InstanceServerSummary]>>> {
        async move {
            let mut await_pending: Option<KeepAliveNotifySignalHandle> = None;

            let (future, keep_alive) = loop {
                if let Some(pending) = await_pending {
                    pending.await_notification().await;
                }

                let mut guard = backend.instance_state.write();
                let this = guard.instances.get_mut(id)?;

                if let Some(pending) = &this.pending_servers_load
                    && !pending.is_notified()
                {
                    await_pending = Some(pending.clone());
                    continue;
                }

                let mut file_watching = backend.file_watching.write();
                file_watching.watch_filesystem(
                    this.dot_minecraft_path.clone(),
                    WatchTarget::InstanceDotMinecraftDir { id: this.id },
                );

                let future = if let Some(last) = &this.servers
                    && !this.dirty_servers
                {
                    return Some(last.clone());
                } else {
                    let server_dat_path = this.server_dat_path.clone();
                    let backend = backend.clone();
                    let instance_id = this.id;
                    let version = this.configuration.get().minecraft_version;
                    tokio::task::spawn_blocking(move || {
                        Self::load_servers_all(&server_dat_path, &backend, version, instance_id)
                    })
                };

                let keep_alive = KeepAliveNotifySignal::new();
                this.pending_servers_load = Some(keep_alive.create_handle());
                this.servers_state.load_started();

                this.dirty_servers = false;

                break (future, keep_alive);
            };

            let servers = future.await.unwrap();

            let mut guard = backend.instance_state.write();
            let this = guard.instances.get_mut(id)?;

            this.servers = Some(servers.clone());
            this.servers_state.load_finished();
            let should_load = this.servers_state.should_load();
            drop(guard);

            backend.send.send(MessageToFrontend::InstanceServersUpdated {
                id,
                servers: Arc::clone(&servers),
            });

            keep_alive.notify();
            if should_load {
                tokio::task::spawn(Self::load_servers_inner(backend, id));
            }
            Some(servers)
        }
        .boxed()
    }

    pub(crate) fn load_servers_all(
        server_dat_path: &Path,
        backend: &Arc<BackendState>,
        version: Ustr,
        instance: InstanceID,
    ) -> Arc<[InstanceServerSummary]> {
        log::info!("Loading servers from {:?}", server_dat_path);

        if !server_dat_path.is_file() {
            return Arc::from([]);
        }

        let result = match load_servers_summary(&server_dat_path, backend, version, instance) {
            Ok(summaries) => summaries.into(),
            Err(err) => {
                log::error!("Error loading servers: {:?}", err);
                Arc::from([])
            },
        };

        result
    }

    pub async fn load_screenshots(
        backend: Arc<BackendState>,
        id: InstanceID,
    ) -> Option<Arc<[InstanceScreenshotSummary]>> {
        Self::load_screenshots_inner(backend, id).await
    }

    fn load_screenshots_inner(
        backend: Arc<BackendState>,
        id: InstanceID,
    ) -> futures::future::BoxFuture<'static, Option<Arc<[InstanceScreenshotSummary]>>> {
        async move {
            let mut await_pending: Option<KeepAliveNotifySignalHandle> = None;

            let (future, keep_alive) = loop {
                if let Some(pending) = await_pending {
                    pending.await_notification().await;
                }

                let mut guard = backend.instance_state.write();
                let this = guard.instances.get_mut(id)?;

                if let Some(pending) = &this.pending_screenshots_load && !pending.is_notified() {
                    await_pending = Some(pending.clone());
                    continue;
                }

                let mut file_watching = backend.file_watching.write();
                file_watching.watch_filesystem(this.dot_minecraft_path.clone(), WatchTarget::InstanceDotMinecraftDir {
                    id: this.id,
                });
                file_watching.watch_filesystem(this.screenshots_path.clone(), WatchTarget::InstanceScreenshotsDir {
                    id: this.id,
                });

                let future = if let Some(last) = &this.screenshots && !this.dirty_screenshots {
                    return Some(last.clone());
                } else {
                    let screenshots_path = this.screenshots_path.clone();
                    tokio::task::spawn_blocking(move || {
                        Self::load_screenshots_all(&screenshots_path)
                    })
                };

                let keep_alive = KeepAliveNotifySignal::new();
                this.pending_screenshots_load = Some(keep_alive.create_handle());
                this.screenshots_state.load_started();

                this.dirty_screenshots = false;

                break (future, keep_alive);
            };

            let screenshots = future.await.unwrap();

            let mut guard = backend.instance_state.write();
            let this = guard.instances.get_mut(id)?;

            this.screenshots = Some(screenshots.clone());
            this.screenshots_state.load_finished();
            let should_load = this.screenshots_state.should_load();
            drop(guard);

            backend.send.send(MessageToFrontend::InstanceScreenshotsUpdated {
                id,
                screenshots: Arc::clone(&screenshots)
            });

            keep_alive.notify();
            if should_load {
                tokio::task::spawn(Self::load_screenshots_inner(backend, id));
            }
            Some(screenshots)
        }.boxed()
    }

    // Screenshots are cheap to list, so any change just rescans the folder
    pub(crate) fn load_screenshots_all(screenshots_path: &Path) -> Arc<[InstanceScreenshotSummary]> {
        log::debug!("Loading screenshots from {:?}", screenshots_path);

        let Ok(directory) = std::fs::read_dir(screenshots_path) else {
            return Arc::from([]);
        };

        let mut screenshots = Vec::new();
        for entry in directory.flatten() {
            let path = entry.path();
            let Some(filename) = path.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            let is_image = path.extension().and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("png") || ext.eq_ignore_ascii_case("jpg") || ext.eq_ignore_ascii_case("jpeg"));
            if !is_image {
                continue;
            }
            let Ok(metadata) = entry.metadata() else {
                continue;
            };
            if !metadata.is_file() {
                continue;
            }

            let time = metadata.modified().or_else(|_| metadata.created()).unwrap_or(SystemTime::UNIX_EPOCH);
            let modified_unix_ms = time.duration_since(SystemTime::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis()
                .min(u64::MAX as u128) as u64;

            screenshots.push(InstanceScreenshotSummary {
                filename: filename.into(),
                path: path.into(),
                modified_unix_ms,
                size_in_bytes: metadata.len(),
            });
        }

        screenshots.sort_by(|a, b| {
            b.modified_unix_ms.cmp(&a.modified_unix_ms)
                .then_with(|| a.filename.cmp(&b.filename))
        });

        screenshots.into()
    }

    pub async fn load_content(
        backend: Arc<BackendState>,
        id: InstanceID,
        content_folder: ContentFolder,
    ) -> Option<Arc<[InstanceContentSummary]>> {
        Self::load_content_inner(backend, id, content_folder).await
    }

    fn load_content_inner(
        backend: Arc<BackendState>,
        id: InstanceID,
        content_folder: ContentFolder,
    ) -> futures::future::BoxFuture<'static, Option<Arc<[InstanceContentSummary]>>> {
        async move {
            let mut await_pending: Option<KeepAliveNotifySignalHandle> = None;

            let (future, keep_alive) = loop {
                if let Some(pending) = await_pending {
                    pending.await_notification().await;
                }

                let mut guard = backend.instance_state.write();
                let this = guard.instances.get_mut(id)?;
                let state = &mut this.content_state[content_folder];

                if let Some(pending) = &state.pending_load
                    && !pending.is_notified()
                {
                    await_pending = Some(pending.clone());
                    continue;
                }

                let mut file_watching = backend.file_watching.write();
                file_watching.watch_filesystem(
                    this.dot_minecraft_path.clone(),
                    WatchTarget::InstanceDotMinecraftDir { id: this.id },
                );
                file_watching.watch_filesystem(
                    state.path.clone(),
                    WatchTarget::InstanceContentDir {
                        id: this.id,
                        folder: content_folder,
                    },
                );

                let (all_dirty, dirty_paths) = state.dirty_paths.take();
                let folder = if content_folder == ContentFolder::Mods && this.frozen_mods_folder {
                    this.root_path.join("original_mods").into()
                } else {
                    state.path.clone()
                };

                let future = if let Some(last) = &state.summaries
                    && !all_dirty
                {
                    if !dirty_paths.is_empty() {
                        let mod_metadata_manager = backend.mod_metadata_manager.clone();
                        let last = last.clone();
                        let config = this.configuration.get();
                        let for_loader = config.loader;
                        let for_version = config.minecraft_version;
                        tokio::task::spawn_blocking(move || {
                            Self::load_content_dirty(
                                &folder,
                                content_folder,
                                dirty_paths,
                                mod_metadata_manager,
                                last,
                                for_loader,
                                for_version,
                            )
                        })
                    } else {
                        return Some(last.clone());
                    }
                } else {
                    let mod_metadata_manager = backend.mod_metadata_manager.clone();
                    let config = this.configuration.get();
                    let for_loader = config.loader;
                    let for_version = config.minecraft_version;
                    tokio::task::spawn_blocking(move || {
                        Self::load_content_all(&folder, content_folder, mod_metadata_manager, for_loader, for_version)
                    })
                };

                let keep_alive = KeepAliveNotifySignal::new();
                state.pending_load = Some(keep_alive.create_handle());
                state.load_state.load_started();

                break (future, keep_alive);
            };

            let mut result = future.await.unwrap();

            let mut guard = backend.instance_state.write();
            let this = guard.instances.get_mut(id)?;
            let state = &mut this.content_state[content_folder];

            this.content_generation = this.content_generation.wrapping_add(1);
            state.generation = this.content_generation;
            for (index, summary) in result.iter_mut().enumerate() {
                summary.id = InstanceContentID {
                    index,
                    generation: state.generation,
                };
            }

            if content_folder == ContentFolder::Shaders
                && !result.is_empty()
                && !this.configuration.get().show_shader_tab
            {
                this.configuration.modify(|config| {
                    config.show_shader_tab = true;
                });
            } else if content_folder == ContentFolder::Mods && !this.configuration.get().show_shader_tab {
                let mut has_shader_mod = false;
                'out: for summary in &result {
                    if let Some(id) = summary.content_summary.id.as_deref() {
                        if crate::KNOWN_SHADER_MODS.contains(&id) {
                            has_shader_mod = true;
                            break 'out;
                        }
                    }
                    if let Some(modpack_files) = summary.content_summary.extra.modpack_files() {
                        for modpack_file in modpack_files.iter() {
                            if let Some(summary) = &modpack_file.summary {
                                if let Some(id) = summary.id.as_deref() {
                                    if crate::KNOWN_SHADER_MODS.contains(&id) {
                                        has_shader_mod = true;
                                        break 'out;
                                    }
                                }
                            }
                        }
                    }
                }
                if has_shader_mod {
                    this.configuration.modify(|config| {
                        config.show_shader_tab = true;
                    });
                }
            }

            let result: Arc<[InstanceContentSummary]> = result.into();
            state.summaries = Some(result.clone());
            state.pending_load = None;
            state.load_state.load_finished();
            let should_load = state.load_state.should_load();
            drop(guard);

            backend.send.send(MessageToFrontend::InstanceContentUpdated {
                id,
                content_folder,
                content: Arc::clone(&result),
            });

            crate::content_links::after_content_loaded(&backend, id, content_folder, &result);
            crate::content_tags::after_content_loaded(&backend, &result);

            keep_alive.notify();
            if should_load {
                tokio::task::spawn(Self::load_content_inner(backend, id, content_folder));
            }
            Some(result)
        }
        .boxed()
    }

    pub(crate) fn load_content_all(
        folder: &Path,
        content_folder: ContentFolder,
        mod_metadata_manager: Arc<ModMetadataManager>,
        for_loader: Loader,
        for_version: Ustr,
    ) -> Vec<InstanceContentSummary> {
        log::info!("Loading all content from {:?}", folder);

        let Ok(directory) = std::fs::read_dir(folder) else {
            return Vec::new();
        };

        let mut summaries = Vec::with_capacity(32);

        // todo: multithread?

        for entry in directory {
            let Ok(entry) = entry else {
                log::error!("Error reading file in content folder: {:?}", entry.unwrap_err());
                continue;
            };

            let file_name = entry.file_name();
            let Some(file_name) = file_name.to_str() else {
                continue;
            };
            let Some(relative_path) = SafePath::new(file_name) else {
                continue;
            };

            if let Some(summary) = create_instance_content_summary(
                folder,
                content_folder,
                relative_path,
                &mod_metadata_manager,
                for_loader,
                for_version,
            ) {
                summaries.push(summary);
            }
        }

        summaries.sort_by(|a, b| {
            a.content_summary
                .id
                .cmp(&b.content_summary.id)
                .then_with(|| lexical_sort::natural_lexical_cmp(&a.filename, &b.filename))
        });

        summaries
    }

    fn load_content_dirty(
        folder: &Path,
        content_folder: ContentFolder,
        dirty: FxHashSet<SafePath>,
        mod_metadata_manager: Arc<ModMetadataManager>,
        last: Arc<[InstanceContentSummary]>,
        for_loader: Loader,
        for_version: Ustr,
    ) -> Vec<InstanceContentSummary> {
        log::debug!("Loading changed content");
        log::trace!("Changed content: {:?}", dirty);

        let mut summaries = Vec::with_capacity(last.len() + 8);

        let mut alternative_dirty = HashSet::new();

        for path in dirty.iter() {
            let alternate_path = path.with_toggled_extension("disabled");

            if let Some(summary) = create_instance_content_summary(
                folder,
                content_folder,
                path.clone(),
                &mod_metadata_manager,
                for_loader,
                for_version,
            ) {
                summaries.push(summary);
            } else if !dirty.contains(&alternate_path) {
                if let Some(summary) = create_instance_content_summary(
                    folder,
                    content_folder,
                    alternate_path.clone(),
                    &mod_metadata_manager,
                    for_loader,
                    for_version,
                ) {
                    summaries.push(summary);
                }
            }

            alternative_dirty.insert(alternate_path);
        }

        for old_summary in &*last {
            if !dirty.contains(&old_summary.relative_path) && !alternative_dirty.contains(&old_summary.relative_path) {
                if old_summary.content_folder == content_folder && old_summary.relative_path.to_path(folder).exists() {
                    summaries.push(old_summary.clone());
                }
            }
        }

        summaries.sort_by(|a, b| {
            a.content_summary
                .id
                .cmp(&b.content_summary.id)
                .then_with(|| lexical_sort::natural_lexical_cmp(&a.filename, &b.filename))
        });

        summaries
    }

    pub(crate) fn read_game(info_path: &Path) -> Result<schema::game::GameId, InstanceLoadError> {
        #[derive(Deserialize)]
        struct GameHeader {
            #[serde(default)]
            game: schema::game::GameId,
        }

        Ok(crate::fs::read_json::<GameHeader>(info_path)?.game)
    }

    pub fn load_from_folder(path: impl AsRef<Path>) -> Result<Self, InstanceLoadError> {
        let path = path.as_ref();
        log::info!("Loading instance from {:?}", path);

        if !path.is_dir() {
            return Err(InstanceLoadError::NotADirectory);
        }

        let info_path: Arc<Path> = path.join("info_v1.json").into();

        if info_path.exists() {
            let game = Self::read_game(&info_path)?;
            if game != schema::game::GameId::Minecraft {
                return Err(InstanceLoadError::UnsupportedGame(game.name()));
            }
        }

        let mut instance_info = if !info_path.exists()
            && let Some(fallback) = launcher_import::try_load_from_other_launcher_formats(&path)
        {
            Persistent::load_or(info_path.clone(), fallback)
        } else {
            Persistent::try_load(info_path.clone())?
        };
        let game = instance_info.get().game;
        if game != schema::game::GameId::Minecraft {
            return Err(InstanceLoadError::UnsupportedGame(game.name()));
        }
        let stats = Persistent::load(path.join("stats_v1.json").into());

        let mut dot_minecraft_path = path.to_owned();
        dot_minecraft_path.push(".minecraft");

        let saves_path = dot_minecraft_path.join("saves");
        let server_dat_path = dot_minecraft_path.join("servers.dat");
        let screenshots_path = dot_minecraft_path.join("screenshots");

        let is_server = instance_info.get().server.is_some();
        let content_state = enum_map::EnumMap::from_fn(|content_type: ContentFolder| {
            ContentFolderState::new(content_folder_path(&dot_minecraft_path, content_type, is_server).into())
        });

        let icon = read_icon(&path);

        Ok(Self {
            id: InstanceID::dangling(),
            root_path: path.into(),
            dot_minecraft_path: dot_minecraft_path.into(),
            server_dat_path: server_dat_path.into(),
            saves_path: saves_path.into(),
            screenshots_path: screenshots_path.into(),
            name: path.file_name().unwrap().to_string_lossy().into_owned().into(),
            icon,
            configuration: instance_info,
            stats,

            launch_keepalive: None,
            local_skins: Vec::new(),
            processes: Vec::new(),
            closing_processes: Vec::new(),
            session_started_at: None,

            worlds_state: BridgeDataLoadState::default(),
            dirty_worlds: FolderChanges::all_dirty(),
            pending_worlds_load: None,
            worlds: None,

            servers_state: BridgeDataLoadState::default(),
            dirty_servers: true,
            pending_servers_load: None,
            servers: None,

            screenshots_state: BridgeDataLoadState::default(),
            dirty_screenshots: true,
            pending_screenshots_load: None,
            screenshots: None,

            content_generation: 0,

            frozen_mods_folder: false,
            content_state,

            rename_folder_when_stopped: false,
            delete_when_stopped: None,
            post_exit_hook: None,
        })
    }

    pub fn mark_world_dirty(&mut self, backend: &Arc<BackendState>, changes: FolderChanges, reload: bool) {
        if changes.is_empty() {
            return;
        }

        changes.apply_to(&mut self.dirty_worlds);

        self.worlds_state.set_dirty();
        if reload && self.worlds_state.should_load() {
            tokio::task::spawn(Self::load_worlds_inner(backend.clone(), self.id));
        }
    }

    pub fn mark_servers_dirty(&mut self, backend: &Arc<BackendState>, reload: bool) {
        if self.dirty_servers {
            return;
        }
        self.dirty_servers = true;

        self.servers_state.set_dirty();
        if reload && self.servers_state.should_load() {
            tokio::task::spawn(Self::load_servers_inner(backend.clone(), self.id));
        }
    }

    pub fn mark_screenshots_dirty(&mut self, backend: &Arc<BackendState>, reload: bool) {
        if self.dirty_screenshots {
            return;
        }
        self.dirty_screenshots = true;

        self.screenshots_state.set_dirty();
        if reload && self.screenshots_state.should_load() {
            tokio::task::spawn(Self::load_screenshots_inner(backend.clone(), self.id));
        }
    }

    pub fn mark_content_dirty(
        &mut self,
        backend: &Arc<BackendState>,
        content_folder: ContentFolder,
        mut changes: FolderChanges,
        reload: bool,
    ) {
        if changes.is_empty() {
            return;
        }
        let state = &mut self.content_state[content_folder];

        if state.dirty_paths.is_all_dirty() {
            return;
        }

        let (all_dirty, paths) = changes.take();

        if all_dirty {
            state.dirty_paths.dirty_all();
        } else {
            let mut total_aux_paths = 0;
            for path in &paths {
                if let Some(filename) = path.file_name() {
                    if filename.ends_with(".aux.json") {
                        total_aux_paths += 1;
                        continue;
                    }
                }

                state.dirty_paths.dirty_path(path.clone());
            }

            if total_aux_paths > 0 {
                let mut used_aux_paths = FxHashSet::default();
                if let Some(summaries) = &state.summaries {
                    for summary in summaries.iter() {
                        let Some(aux_path) = crate::fs::pandora_relative_aux_path_for_content(&summary) else {
                            continue;
                        };
                        if paths.contains(&aux_path) {
                            used_aux_paths.insert(aux_path);
                            state.dirty_paths.dirty_path(summary.relative_path.clone());
                        }
                    }
                }
                if used_aux_paths.len() < total_aux_paths {
                    state.dirty_paths.dirty_all();
                }
            }
        }

        state.load_state.set_dirty();
        if reload && state.load_state.should_load() {
            tokio::task::spawn(Self::load_content_inner(backend.clone(), self.id, content_folder));
        }
    }

    pub fn copy_basic_attributes_from(&mut self, new: Self) {
        assert_eq!(new.id, InstanceID::dangling());

        self.root_path = new.root_path;
        self.name = new.name;
        self.configuration = new.configuration;
    }

    pub fn update_session(&mut self) {
        let running = !self.processes.is_empty();
        if running {
            if self.session_started_at.is_some() {
                return;
            }

            self.session_started_at = Some(Instant::now());
            let now = unix_time_ms_now();
            self.stats.modify(|stats| {
                stats.session_count = stats.session_count.saturating_add(1);
                stats.last_played_unix_ms = now;
            });
        } else {
            let Some(started_at) = self.session_started_at.take() else {
                return;
            };

            let elapsed = started_at.elapsed().as_secs();
            self.stats.modify(|stats| {
                stats.total_playtime_secs = stats.total_playtime_secs.saturating_add(elapsed);
            });
        }
    }

    pub fn playtime(&mut self) -> InstancePlaytime {
        let stats = self.stats.get().clone();
        let current_session_secs =
            self.session_started_at.map(|started_at| started_at.elapsed().as_secs()).unwrap_or(0);

        InstancePlaytime {
            total_secs: stats.total_playtime_secs.saturating_add(current_session_secs),
            current_session_secs,
            last_played_unix_ms: stats.last_played_unix_ms,
        }
    }

    pub fn has_active_session(&self) -> bool {
        self.session_started_at.is_some()
    }

    /// Whether nothing is running from the instance's folder, so it can be moved or swapped about.
    /// A launch in progress counts as running, since it's already working in the folder.
    pub fn is_stopped(&self) -> bool {
        self.processes.is_empty()
            && self.closing_processes.is_empty()
            && !self.launch_keepalive.as_ref().is_some_and(|keepalive| keepalive.is_alive())
    }

    /// The name of the instance's folder, which differs from `name` while a rename is waiting for
    /// the instance to stop.
    pub fn folder_name(&self) -> Option<&str> {
        self.root_path.file_name().and_then(|name| name.to_str())
    }

    pub fn status(&self) -> InstanceStatus {
        if !self.processes.is_empty() {
            InstanceStatus::Running
        } else if !self.closing_processes.is_empty() {
            InstanceStatus::Stopping
        } else if let Some(keepalive) = &self.launch_keepalive
            && keepalive.is_alive()
        {
            InstanceStatus::Launching
        } else {
            InstanceStatus::NotRunning
        }
    }

    pub fn create_modify_message(&mut self) -> MessageToFrontend {
        MessageToFrontend::InstanceModified {
            id: self.id,
            name: self.name,
            icon: self.icon.clone(),
            root_path: self.resolve_real_root_path(),
            dot_minecraft_folder: self.dot_minecraft_path.clone(),
            configuration: self.configuration.get().clone(),
            playtime: self.playtime(),
            status: self.status(),
        }
    }

    pub fn resolve_real_root_path(&self) -> Arc<Path> {
        #[cfg(windows)]
        if let Ok(target) = junction::get_target(&self.root_path) {
            return target.into();
        };

        if let Ok(target) = std::fs::read_link(&self.root_path) {
            target.into()
        } else {
            self.root_path.clone()
        }
    }



    /// Replaces the cached mods summaries after in-place edits made while the
    /// folder is frozen (instance running), bumping the generation, reassigning
    /// content ids, and notifying the frontend. While frozen the live folder is
    /// not re-read from disk, so edits must update the cache directly.
    fn refresh_frozen_mods_summaries(
        &mut self,
        backend: &Arc<BackendState>,
        mut summaries: Vec<InstanceContentSummary>,
    ) {
        self.content_generation = self.content_generation.wrapping_add(1);
        let generation = self.content_generation;
        for (index, summary) in summaries.iter_mut().enumerate() {
            summary.id = InstanceContentID { index, generation };
        }
        let summaries: Arc<[InstanceContentSummary]> = summaries.into();
        let state = &mut self.content_state[ContentFolder::Mods];
        state.generation = generation;
        state.summaries = Some(summaries.clone());
        backend.send.send(MessageToFrontend::InstanceContentUpdated {
            id: self.id,
            content_folder: ContentFolder::Mods,
            content: summaries,
        });
    }



    /// Re-reads what the auxiliary files say about the cached mods summaries, after some of them
    /// were edited while the instance is running. `aux_paths` are the files as the summaries name
    /// them in the active mods folder (`original_mods/` while frozen), which is where the content
    /// list reads from in that state.
    pub fn refresh_frozen_mods_aux(&mut self, backend: &Arc<BackendState>, aux_paths: &FxHashSet<PathBuf>) {
        let Some(summaries) = self.content_state[ContentFolder::Mods].summaries.as_ref() else {
            return;
        };
        let directories = self.get_active_content_directories();
        let mut summaries: Vec<InstanceContentSummary> = summaries.to_vec();
        for summary in &mut summaries {
            let Some(aux_path) = crate::fs::pandora_aux_path_for_content(&directories, summary) else {
                continue;
            };
            if !aux_paths.contains(&aux_path) {
                continue;
            }
            let aux: AuxiliaryContentMeta = crate::fs::read_json(&aux_path).unwrap_or_default();
            summary.disabled_children = Arc::new(aux.disabled_children);
            summary.label = aux.label;
            summary.child_labels = Arc::new(aux.child_labels);
        }
        self.refresh_frozen_mods_summaries(backend, summaries);
    }

}

/// The icon file names an instance folder may hold, in the order they win if
/// somehow both are present. A GIF is listed after PNG so an existing PNG keeps
/// being used until it is explicitly replaced.
pub const ICON_FILE_NAMES: &[&str] = &["icon.png", "icon.gif"];

/// The image formats an icon may be stored in.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum IconFormat {
    Png,
    Gif,
}

impl IconFormat {
    /// The file name this format is stored under, or `None` if the bytes are
    /// something we don't accept. Callers check this before writing anything, so
    /// an unsupported file is refused rather than saved as a broken icon.
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        match image::guess_format(bytes).ok()? {
            image::ImageFormat::Png => Some(Self::Png),
            image::ImageFormat::Gif => Some(Self::Gif),
            _ => None,
        }
    }

    pub fn file_name(self) -> &'static str {
        match self {
            Self::Png => "icon.png",
            Self::Gif => "icon.gif",
        }
    }

    /// Removes whichever icon files are present except the one being written, so
    /// a folder never carries two icons that disagree.
    pub fn clear_others(self, root: &Path) {
        for name in ICON_FILE_NAMES {
            if *name != self.file_name() {
                let path = root.join(name);
                if path.exists() {
                    let _ = std::fs::remove_file(path);
                }
            }
        }
    }
}

/// Reads an instance's icon, whichever format it was saved in.
pub fn read_icon(root: &Path) -> Option<UniqueBytes> {
    for name in ICON_FILE_NAMES {
        if let Ok(bytes) = std::fs::read(root.join(name)) {
            return Some(bytes.into());
        }
    }
    None
}

/// Removes every icon file from an instance folder.
pub fn clear_icon(root: &Path) {
    for name in ICON_FILE_NAMES {
        let path = root.join(name);
        if path.exists() {
            let _ = std::fs::remove_file(path);
        }
    }
}

fn unix_time_ms_now() -> Option<i64> {
    let duration = SystemTime::now().duration_since(UNIX_EPOCH).ok()?;
    i64::try_from(duration.as_millis()).ok()
}

fn create_instance_content_summary(
    folder: &Path,
    folder_type: ContentFolder,
    relative_path: SafePath,
    mod_metadata_manager: &Arc<ModMetadataManager>,
    for_loader: Loader,
    for_version: Ustr,
) -> Option<InstanceContentSummary> {
    let path = relative_path.to_path(folder);
    if !path.is_file() {
        // Special case for loading a resourcepack folder
        if let Ok(pack_mcmeta_bytes) = std::fs::read(path.join("pack.mcmeta")) {
            let pack_png_bytes = std::fs::read(path.join("pack.png")).ok();
            return try_load_resourcepack_folder(folder, &pack_mcmeta_bytes, pack_png_bytes.as_deref(), relative_path);
        }

        return None;
    }
    let Some(filename) = relative_path.file_name() else {
        return None;
    };
    if filename.starts_with(".pandora.") {
        return None;
    }
    let enabled = if filename.ends_with(".jar.disabled")
        || filename.ends_with(".mrpack.disabled")
        || filename.ends_with(".zip.disabled")
    {
        false
    } else if filename.ends_with(".jar") || filename.ends_with(".mrpack") || filename.ends_with(".zip") {
        true
    } else {
        log::trace!("Skipping content file {}, unknown extension", filename);
        return None;
    };
    let Ok(mut file) = std::fs::File::open(&path) else {
        return None;
    };

    let metadata = file.metadata().ok();
    let modified_unix_ms = if let Some(metadata) = &metadata {
        let mut time = SystemTime::UNIX_EPOCH;
        if let Ok(created) = metadata.created() {
            time = time.max(created);
        }
        if let Ok(modified) = metadata.modified() {
            time = time.max(modified);
        }
        time.duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis()
            .min(u64::MAX as u128) as u64
    } else {
        0
    };

    let summary = mod_metadata_manager.get_file(&mut file, metadata, path.extension());

    let filename_without_disabled = if !enabled {
        &filename[..filename.len() - ".disabled".len()]
    } else {
        filename
    };

    let filename: Arc<str> = filename.into();

    let mut hasher = DefaultHasher::new();
    filename_without_disabled.hash(&mut hasher);
    let filename_hash = hasher.finish();

    let content_source = mod_metadata_manager.read_content_sources().get(&summary.hash);
    let summary = mod_metadata_manager.with_remote_icon(summary, &content_source);

    let lowercase_search_keys = summary
        .id
        .as_ref()
        .map(lowercase_arc)
        .into_iter()
        .chain(summary.name.as_ref().map(lowercase_arc).into_iter())
        .chain(std::iter::once(lowercase_arc(&filename)))
        .collect();

    let aux = read_aux_for(folder, &summary, &relative_path).unwrap_or_default();

    let update_status = mod_metadata_manager
        .updates
        .read()
        .get(&ContentUpdateKey {
            hash: summary.hash,
            loader: for_loader,
            version: for_version,
        })
        .map(ContentUpdateAction::to_status)
        .unwrap_or(ContentUpdateStatus::Unknown);

    Some(InstanceContentSummary {
        content_summary: summary,
        id: InstanceContentID::dangling(),
        lowercase_search_keys,
        filename,
        filename_hash,
        modified_unix_ms,
        content_folder: folder_type,
        relative_path,
        can_toggle: true,
        enabled,
        content_source,
        update: ContentUpdateContext::new(update_status, for_loader, for_version.as_str()),
        disabled_children: Arc::new(aux.disabled_children),
        label: aux.label,
        child_labels: Arc::new(aux.child_labels),
    })
}

/// Where a content folder is inside an instance's `.minecraft`. A server reads datapacks from its
/// world, which `level-name` in server.properties names; everything else is a folder of its own.
pub(crate) fn content_folder_path(dot_minecraft: &Path, folder: ContentFolder, is_server: bool) -> PathBuf {
    match folder {
        ContentFolder::Datapacks if is_server => dot_minecraft.join(server_level_name(dot_minecraft)).join("datapacks"),
        folder => dot_minecraft.join(folder.folder_name()),
    }
}

/// The folder a server keeps its world in. Anything but a plain folder name is ignored, since the
/// server itself would put the world somewhere the launcher shouldn't be writing.
pub(crate) fn server_level_name(dot_minecraft: &Path) -> String {
    let contents = std::fs::read_to_string(dot_minecraft.join("server.properties")).unwrap_or_default();
    let level_name = schema::server::parse_server_properties(&contents)
        .into_iter()
        .find(|property| &*property.key == "level-name")
        .map(|property| property.value.trim().to_string());
    match level_name {
        Some(name)
            if !name.is_empty()
                && name != "."
                && name != ".."
                && !name.contains(['/', '\\'])
                && !name.contains(':') =>
        {
            name
        },
        _ => "world".into(),
    }
}

fn lowercase_arc(s: &Arc<str>) -> Arc<str> {
    let lowercase = s.to_lowercase();
    if lowercase == &**s {
        return s.clone();
    } else {
        return lowercase.into();
    }
}

fn try_load_resourcepack_folder(folder: &Path, pack_mcmeta_bytes: &[u8], pack_png_bytes: Option<&[u8]>, relative_path: SafePath) -> Option<InstanceContentSummary> {
    let Some(filename) = relative_path.file_name() else {
        return None;
    };

    let path = relative_path.to_path(folder);
    let summary = ModMetadataManager::create_resource_pack(
        pack_mcmeta_bytes,
        pack_png_bytes,
        path.join("assets").is_dir(),
        path.join("data").is_dir(),
    )?;
    let label = read_aux_for(folder, &summary, &relative_path).map(|aux| aux.label).unwrap_or_default();

    let mut hasher = DefaultHasher::new();
    filename.hash(&mut hasher);
    let filename_hash = hasher.finish();

    let filename: Arc<str> = filename.into();

    let lowercase_search_keys = summary
        .id
        .as_ref()
        .map(lowercase_arc)
        .into_iter()
        .chain(summary.name.as_ref().map(lowercase_arc).into_iter())
        .chain(std::iter::once(lowercase_arc(&filename)))
        .collect();

    return Some(InstanceContentSummary {
        content_summary: summary,
        id: InstanceContentID::dangling(),
        lowercase_search_keys,
        filename,
        filename_hash,
        modified_unix_ms: 0,
        content_folder: ContentFolder::ResourcePacks,
        relative_path,
        can_toggle: false,
        enabled: true,
        content_source: schema::content::ContentSource::Manual,
        update: ContentUpdateContext::new(ContentUpdateStatus::ManualInstall, Loader::Vanilla, ""),
        disabled_children: Default::default(),
        label,
        child_labels: Default::default(),
    });
}

fn read_aux_for(folder: &Path, summary: &ContentSummary, relative_path: &SafePath) -> Option<AuxiliaryContentMeta> {
    let aux_path = crate::fs::pandora_relative_aux_path(&summary.id, &summary.name, relative_path)?;
    crate::fs::read_json(&aux_path.to_path(folder)).ok()
}


fn listed_server_ip<'a>(server: &'a nbt::CompoundRef<'_>) -> Option<&'a str> {
    if server.find_byte("hidden").is_some_and(|hidden| *hidden != 0) {
        return None;
    }
    server.find_string("ip").map(String::as_str)
}

/// Moves an entry of a `servers.dat` to another place in it.
pub(crate) fn move_server(server_dat_path: &Path, from_index: usize, to_index: usize) -> Result<(), String> {
    if !server_dat_path.is_file() {
        return Err("servers.dat is not a file".into());
    }
    let raw = std::fs::read(server_dat_path).map_err(|err| format!("Error while reading servers.dat: {err}"))?;
    let mut nbt_data = raw.as_slice();
    let mut result =
        nbt::decode::read_named(&mut nbt_data).map_err(|err| format!("Error while decoding servers.dat: {err}"))?;
    let mut root = result.as_compound_mut().ok_or("Unable to get root compound")?;
    let mut servers =
        root.find_list_mut("servers", nbt::TAG_COMPOUND_ID).ok_or("Unable to get servers list")?;
    // The arrows use visible rows. Leave hidden and incomplete records in their original slots.
    let visible: Vec<_> = (0..servers.len())
        .filter(|&i| {
            servers
                .get(i)
                .and_then(|entry| entry.as_compound())
                .is_some_and(|server| listed_server_ip(&server).is_some())
        })
        .collect();
    if from_index >= visible.len() || to_index >= visible.len() {
        return Err("Server row is no longer available".into());
    }
    if from_index != to_index {
        let mut current = from_index;
        while current != to_index {
            let next = if current < to_index { current + 1 } else { current - 1 };
            servers.swap(visible[current], visible[next]);
            current = next;
        }
        let bytes = nbt::encode::write_named(&result);
        crate::fs::write_safe(server_dat_path, &bytes)
            .map_err(|err| format!("Error while writing servers.dat: {err}"))?;
    }
    Ok(())
}

fn load_world_summary(folder: &Path, relative_path: SafePath) -> anyhow::Result<InstanceWorldSummary> {
    let path = relative_path.to_path(folder);
    let level_dat_path = path.join("level.dat");
    if !level_dat_path.is_file() {
        anyhow::bail!("level.dat doesn't exist");
    }

    let compressed = std::fs::read(&level_dat_path)?;

    let mut decoder = flate2::bufread::GzDecoder::new(compressed.as_slice());

    let mut decompressed = Vec::new();
    decoder.read_to_end(&mut decompressed)?;

    let mut nbt_data = decompressed.as_slice();
    let result = nbt::decode::read_named(&mut nbt_data)?;

    let root = result.as_compound().context("Unable to get root compound")?;
    let data = root.find_compound("Data").context("Unable to get Data")?;
    let last_played: i64 = data.find_numeric("LastPlayed").context("Unable to get LastPlayed")?;
    let level_name = data.find_string("LevelName").cloned().unwrap_or_default();

    let folder = path.file_name().context("Unable to get filename")?.to_string_lossy();

    let subtitle = if let Some(date_time) = chrono::DateTime::from_timestamp_millis(last_played)
        && last_played > 0
    {
        let date_time = date_time.with_timezone(&chrono::Local);
        format!("{} ({})", folder, date_time.format("%d/%m/%Y %H:%M")).into()
    } else {
        format!("{}", folder).into()
    };

    let title = if level_name.is_empty() {
        folder.into_owned().into()
    } else {
        level_name.into()
    };

    let icon_path = path.join("icon.png");
    let icon = if icon_path.is_file() {
        std::fs::read(icon_path).map(UniqueBytes::from).ok()
    } else {
        None
    };

    Ok(InstanceWorldSummary {
        title,
        subtitle,
        relative_path,
        last_played,
        png_icon: icon,
    })
}

fn load_servers_summary(
    server_dat_path: &Path,
    backend: &Arc<BackendState>,
    version: Ustr,
    instance: InstanceID,
) -> anyhow::Result<Vec<InstanceServerSummary>> {
    let raw = std::fs::read(server_dat_path)?;

    let mut nbt_data = raw.as_slice();
    let result = nbt::decode::read_named(&mut nbt_data)?;

    let root = result.as_compound().context("Unable to get root compound")?;
    let servers = root.find_list("servers", nbt::TAG_COMPOUND_ID).context("Unable to get servers")?;

    let mut summaries = Vec::with_capacity(servers.len());

    for server in servers.iter() {
        let server = server.as_compound().unwrap();

        let Some(ip) = listed_server_ip(&server) else {
            continue;
        };

        let ip: Arc<str> = ip.into();
        let result = ServerListPinger::load_status(backend, ip.clone(), version, instance);
        let (pinging, status, ping) = match result {
            PingResult::Pinging => (true, None, None),
            PingResult::Loaded { status, ping } => (false, Some(status), ping),
            PingResult::Error => (false, None, None),
        };

        let name: Arc<str> = server
            .find_string("name")
            .map(|v| Arc::from(v.as_str()))
            .unwrap_or_else(|| Arc::from("<unnamed>"));

        let mut icon: Option<UniqueBytes> = if let Some(status) = &status
            && let Some(icon) = &status.favicon
            && let Some(base64) = icon.strip_prefix("data:image/png;base64,")
        {
            base64::engine::general_purpose::STANDARD
                .decode(base64.replace('\n', ""))
                .map(UniqueBytes::from)
                .ok()
        } else {
            None
        };

        if icon.is_none() {
            icon = server
                .find_string("icon")
                .and_then(|v| base64::engine::general_purpose::STANDARD.decode(v).map(UniqueBytes::from).ok());
        }

        summaries.push(InstanceServerSummary {
            name,
            ip,
            png_icon: icon,
            pinging,
            status,
            ping,
        });
    }

    Ok(summaries)
}

#[cfg(test)]
mod server_order_tests {
    use super::*;

    #[test]
    fn reorder_uses_visible_server_rows() {
        let path = std::env::temp_dir().join(format!("servers-{}.dat", uuid::Uuid::new_v4()));
        scopeguard::defer! { let _ = std::fs::remove_file(&path); }
        let fixture = |first: &str, last: &str| {
            let data = format!(
                r#"{{servers:[{{ip:"hidden",hidden:1b}},{{ip:"{first}"}},{{name:"missing address"}},{{ip:"{last}"}}]}}"#
            );
            nbt::stringified::from_snbt(&data).unwrap()
        };
        let read = || nbt::decode::read_named(&mut std::fs::read(&path).unwrap().as_slice()).unwrap();
        let original = fixture("a", "b");
        std::fs::write(&path, nbt::encode::write_named(&original)).unwrap();
        move_server(&path, 0, 1).unwrap();
        assert_eq!(read(), fixture("b", "a"));
        move_server(&path, 1, 0).unwrap();
        assert!(move_server(&path, 0, 2).is_err());
        assert_eq!(read(), original);
    }
}

#[cfg(test)]
mod installed_content_tests {
    use std::io::{Cursor, Write};

    use bridge::instance::ContentType;
    use schema::content::ContentSource;
    use sha1::{Digest, Sha1};

    use super::*;

    #[test]
    fn installed_paper_jars_keep_their_modrinth_source_after_reload() {
        let root = std::env::temp_dir().join(format!("pandora-installed-content-{}", uuid::Uuid::new_v4()));
        let plugins = root.join("plugins");
        std::fs::create_dir_all(&plugins).unwrap();
        std::fs::create_dir(root.join("sources")).unwrap();
        let source = ContentSource::ModrinthProject { project_id: "example-paper".into() };
        let manager = ModMetadataManager::load(root.clone().into(), root.clone().into());
        let descriptor = br#"{"name":"example-paper","version":"2.7.3","authors":["Example"]}"#;

        for (filename, descriptor) in [
            ("example-paper.jar", Some(descriptor.as_slice())),
            ("unknown-paper.jar", None),
        ] {
            let mut archive = zip::ZipWriter::new(Cursor::new(Vec::new()));
            let options = zip::write::SimpleFileOptions::default();
            archive.start_file("pack/pack.mcmeta", options).unwrap();
            archive
                .write_all(br#"{"pack":{"pack_format":61,"description":"Example"}}"#)
                .unwrap();
            if let Some(descriptor) = descriptor {
                archive.start_file("paper-plugin.yml", options).unwrap();
                archive.write_all(descriptor).unwrap();
            }
            let bytes = archive.finish().unwrap().into_inner();
            std::fs::write(plugins.join(filename), &bytes).unwrap();
            manager.set_content_source(Sha1::digest(&bytes).into(), source.clone());
        }
        manager.write_changes();

        let manager = Arc::new(ModMetadataManager::load(root.clone().into(), root.clone().into()));
        let scan = |filename| {
            create_instance_content_summary(
                &plugins,
                ContentFolder::Plugins,
                SafePath::new(filename).unwrap(),
                &manager,
                Loader::Paper,
                Ustr::from("1.21.4"),
            )
            .unwrap()
        };
        let paper = scan("example-paper.jar");
        assert_eq!(paper.content_source, source);
        assert!(matches!(paper.content_summary.extra, ContentType::PaperPlugin));
        assert_eq!(paper.content_summary.name.as_deref(), Some("example-paper"));
        assert_eq!(&*paper.content_summary.version_str, "v2.7.3");
        assert_eq!(&*paper.content_summary.authors, "By Example");

        let unknown = scan("unknown-paper.jar");
        assert_eq!(unknown.content_source, source);
        assert!(ContentSummary::is_unknown(&unknown.content_summary));
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[cfg(test)]
mod game_dispatch_tests {
    use super::*;

    #[test]
    fn unsupported_metadata_is_rejected_before_creating_minecraft_paths() {
        let root = std::env::temp_dir().join(format!("pandora-game-dispatch-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let info = root.join("info_v1.json");
        for (game, label) in [("hytale", "Hytale"), ("future_game", "Unsupported game")] {
            let json = format!(r#"{{"game":"{game}","game_version":"release"}}"#);
            std::fs::write(&info, &json).unwrap();
            assert!(matches!(Instance::load_from_folder(&root), Err(InstanceLoadError::UnsupportedGame(name)) if name == label));
            assert_eq!(std::fs::read_to_string(&info).unwrap(), json);
            assert!(!root.join(".minecraft").exists());
        }
        std::fs::remove_dir_all(root).unwrap();
    }
}
