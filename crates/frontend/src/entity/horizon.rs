//! What the official launcher last said about Horizon's instances and servers. It's kept between
//! pages, so switching to one shows it as it was left while it's asked again.
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use bridge::{
    handle::BackendHandle,
    horizon::{
        Content, FolderRequest, FolderResponse, Installed, Instance, Kind, Project, Request, Response, Server,
        ServerAction, is_server,
    },
    install::ContentInstall,
    instance::{ContentFolder, InstanceStatus},
    message::{MessageToBackend, QuickPlayLaunch},
    modal_action::ModalAction,
};
use gpui::{App, Context, Entity, EventEmitter, SharedString, Window};
use gpui_component::{WindowExt, notification::NotificationType};
use rustc_hash::FxHashMap;
use schema::game::InstanceKind;

use crate::{entity::DataEntities, interface_config::InterfaceConfig, modals::generic, pages::horizon::runtime};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Connection {
    /// The launcher hasn't answered yet.
    Checking,
    Ready,
    /// There's no launcher to ask, or it couldn't answer, and why.
    Missing(SharedString),
}

pub enum Registry {
    Unloaded,
    Loading,
    Loaded(Arc<[Project]>),
    Failed(SharedString),
}

/// Pandora changed something in an instance's folder.
pub struct FolderChanged(pub PathBuf);

impl EventEmitter<FolderChanged> for HorizonState {}

pub struct HorizonState {
    backend: BackendHandle,
    pub connection: Connection,
    pub instances: Vec<Instance>,
    pub versions: Vec<String>,
    /// Drop delayed list responses after switching between installations.
    generation: u64,
    changes: usize,
    refresh_pending: bool,
    pub servers: Vec<Server>,
    /// The servers as what mods go into.
    server_places: Vec<Instance>,
    pub registry: Registry,
    refreshing: bool,
    refreshing_servers: bool,
    /// The games started from here, by instance, until they exit.
    games: FxHashMap<String, ModalAction>,
    /// What's being done to a server, by its folder.
    working: FxHashMap<PathBuf, ServerAction>,
    /// The registry projects in the instances that have been looked at.
    installed: FxHashMap<String, Vec<Installed>>,
    /// The files that were in an instance's content folder the last time it was looked at in full.
    seen: FxHashMap<(String, ContentFolder), FxHashMap<Arc<Path>, [u8; 20]>>,
    /// The registry project being installed.
    pub installing: Option<String>,
    /// What Discover starts out looking for.
    pub discover_kind: Kind,
    /// Held while files are put in an instance. The next lot sees what the last one brought along,
    /// so two mods don't each bring their own copy of a third.
    install_lock: Arc<tokio::sync::Mutex<()>>,
}

pub type Answer = Result<Response, String>;

/// IDs are local to each launcher. A display name can change without moving the folder.
pub fn customization_key(kind: InstanceKind, id: &str, home: &Path) -> String {
    match kind {
        InstanceKind::Client => format!("instance:{}:{id}:{}", id.len(), home.display()),
        InstanceKind::DedicatedServer => format!("server:{}", home.display()),
    }
}

impl HorizonState {
    pub fn new(backend: BackendHandle) -> Self {
        Self {
            backend,
            connection: Connection::Checking,
            instances: Vec::new(),
            versions: Vec::new(),
            generation: 0,
            changes: 0,
            refresh_pending: false,
            servers: Vec::new(),
            server_places: Vec::new(),
            registry: Registry::Unloaded,
            refreshing: false,
            refreshing_servers: false,
            games: Default::default(),
            working: Default::default(),
            installed: Default::default(),
            seen: Default::default(),
            installing: None,
            discover_kind: Kind::Mod,
            install_lock: Default::default(),
        }
    }

    fn send(&self, request: Request, modal_action: ModalAction, cx: &App) -> impl Future<Output = Answer> + use<> {
        let (channel, answer) = tokio::sync::oneshot::channel();
        self.backend.send(MessageToBackend::Horizon {
            launcher: InterfaceConfig::get(cx).workspace.horizon_launcher.clone(),
            request,
            modal_action,
            channel,
        });
        async move { answer.await.unwrap_or_else(|_| Err(t::horizon::interrupted().into())) }
    }

    /// Asks something that's over in a moment, and has `then` take in the answer.
    fn ask(
        &mut self,
        request: Request,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Answer, &mut Context<Self>) + 'static,
    ) {
        let generation = self.generation;
        let answer = self.send(request, ModalAction::default(), cx);
        cx.spawn(async move |this, cx| {
            let answer = answer.await;
            _ = this.update(cx, |this, cx| {
                if generation != this.generation {
                    return;
                }
                then(this, answer, cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.refreshing {
            self.refresh_pending = true;
            return;
        }
        self.refreshing = true;
        self.ask(Request::Instances, cx, |this, answer, cx| {
            this.refreshing = false;
            match answer {
                Ok(Response::Instances { entries, skyline }) => {
                    if InterfaceConfig::get(cx).workspace.found_skyline != skyline {
                        InterfaceConfig::get_mut(cx).workspace.found_skyline = skyline;
                        cx.refresh_windows();
                    }
                    this.connection = Connection::Ready;
                    this.instances = entries;
                    this.refresh_servers(cx);
                    this.ask(Request::Versions, cx, |this, answer, _| {
                        if let Ok(Response::Versions(versions)) = answer {
                            this.versions = versions.unwrap_or_default();
                        }
                    });
                },
                Ok(_) => {},
                Err(error) => this.connection = Connection::Missing(error.into()),
            }
            if std::mem::take(&mut this.refresh_pending) {
                this.refresh(cx);
            }
        });
    }

    pub fn refresh_servers(&mut self, cx: &mut Context<Self>) {
        if self.refreshing_servers {
            return;
        }
        self.refreshing_servers = true;
        let generation = self.generation;
        let answer = self.send(Request::Servers, ModalAction::default(), cx);
        cx.spawn(async move |this, cx| {
            let answer = answer.await;
            _ = this.update(cx, |this, cx| {
                if generation != this.generation {
                    return;
                }
                this.refreshing_servers = false;
                // This runs every few seconds, mostly to find that nothing has changed
                if let Ok(Response::Servers(servers)) = answer
                    && this.servers != servers
                {
                    this.server_places = servers.iter().map(Server::place).collect();
                    this.servers = servers;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn server_settings(
        &self,
        dir: PathBuf,
        cx: &App,
    ) -> impl Future<Output = Result<Vec<schema::server::ServerProperty>, String>> + use<> {
        let answer = self.send(Request::ServerSettings(dir), ModalAction::default(), cx);
        async move {
            match answer.await? {
                Response::ServerSettings(settings) => Ok(settings),
                _ => Err(t::horizon::interrupted().into()),
            }
        }
    }

    pub fn load_registry(&mut self, cx: &mut Context<Self>) {
        if matches!(self.registry, Registry::Loading) {
            return;
        }
        if !matches!(self.registry, Registry::Loaded(_)) {
            self.registry = Registry::Loading;
        }
        // The backend answers from its own copy while that's recent
        self.ask(Request::Registry, cx, |this, answer, _| match answer {
            Ok(Response::Registry(projects)) => this.registry = Registry::Loaded(projects),
            Err(error) if !matches!(this.registry, Registry::Loaded(_)) => {
                this.registry = Registry::Failed(error.into())
            },
            _ => {},
        });
    }

    pub fn load_installed(&mut self, instance: &str, cx: &mut Context<Self>) {
        // Horizon's browser only knows instances
        if is_server(instance) {
            return;
        }
        let instance = instance.to_owned();
        self.ask(Request::Installed(instance.clone()), cx, move |this, answer, _| {
            if let Ok(Response::Installed(list)) = answer {
                this.keep_installed(instance, list);
            }
        });
    }

    fn keep_installed(&mut self, instance: String, list: Vec<Installed>) {
        self.installed.insert(instance, list);
    }

    /// Which launcher answers now. Answers for another one are out of date.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Remembers what a folder holds and what Horizon installed, so that it's shown at once next time.
    pub fn keep_content(&mut self, instance: &str, folder: ContentFolder, files: &[Content], list: Vec<Installed>) {
        let files = files.iter().map(|file| (file.path.clone(), file.summary.content_summary.hash)).collect();
        self.seen.insert((instance.to_owned(), folder), files);
        self.keep_installed(instance.to_owned(), list);
    }

    /// What Horizon installed, if that's enough to tell whose each of these files is. Something else
    /// may have put a new one there since, which must not look like it was added by hand.
    pub fn known_content(&self, instance: &Instance, folder: ContentFolder, files: &[Content]) -> Option<&[Installed]> {
        let installed = self.installed.get(&instance.id)?;
        let seen = self.seen.get(&(instance.id.clone(), folder));
        // Even a very recent response may predate a registry install. Never infer that a
        // new or replaced file is manual just because the last request was fast.
        let known = |file: &Content| {
            seen.and_then(|seen| seen.get(&file.path)) == Some(&file.summary.content_summary.hash)
                || installed
                    .iter()
                    .any(|item| instance.home.join(item.file.replace('\\', "/")) == *file.path)
        };
        files.iter().all(known).then_some(installed)
    }

    /// What Horizon's browser has put in an instance, as far as it's been looked at.
    pub fn installed(&self, instance: &str) -> &[Installed] {
        self.installed.get(instance).map_or(&[], Vec::as_slice)
    }

    /// An instance, or a server by the ID it has as one.
    pub fn instance(&self, id: &str) -> Option<&Instance> {
        self.instances.iter().chain(&self.server_places).find(|instance| instance.id == id)
    }

    /// How long the game has been running, or 0 when it isn't.
    pub fn session_secs(&self, instance: &str) -> u64 {
        let started = self.games.get(instance).and_then(|game| game.get_finished_at());
        started.map_or(0, |started| started.elapsed().as_secs())
    }

    pub fn is_installed(&self, instance: &str, project: &str) -> bool {
        // A modpack is an instance of its own
        self.installed(instance).iter().any(|installed| installed.project == project)
            || self.instances.iter().any(|instance| instance.id.strip_prefix("pack:") == Some(project))
    }

    /// Whether Horizon can be played: everything else it needs is set up on the way.
    pub fn status(&self, instance: &str) -> InstanceStatus {
        if let Some(server) = self.servers.iter().find(|server| is_server(instance) && server.id() == instance) {
            return self.server_status(server);
        }
        match self.games.get(instance) {
            None => InstanceStatus::NotRunning,
            Some(game) if game.has_requested_cancel() => InstanceStatus::Stopping,
            Some(game) if game.get_finished_at().is_some() => InstanceStatus::Running,
            Some(_) => InstanceStatus::Launching,
        }
    }

    pub fn server_status(&self, server: &Server) -> InstanceStatus {
        match self.working.get(&server.dir) {
            Some(ServerAction::Start | ServerAction::Restart) => InstanceStatus::Launching,
            Some(ServerAction::Stop) => InstanceStatus::Stopping,
            Some(ServerAction::Backup) | None => server.status(),
        }
    }

    /// Settings and confirmation dialogs can outlive the server snapshot they opened with.
    pub fn can_forget_server(&self, dir: &Path) -> bool {
        !self.working.contains_key(dir)
            && self
                .servers
                .iter()
                .any(|server| server.dir == dir && server.status() == InstanceStatus::NotRunning)
    }

    pub fn working_on(&self, server: &Server) -> bool {
        self.working.contains_key(&server.dir)
    }

    /// Whether an instance or a server runs Java mods, which only Skyline does.
    pub fn runs_java_mods(&self, id: &str, cx: &App) -> bool {
        InterfaceConfig::get(cx).workspace.skyline() && self.instance(id).is_none_or(Instance::plays_skyline)
    }

    /// The instance Quickplay starts: the one being played, or else played last.
    pub fn latest_instance(&self) -> Option<&Instance> {
        self.instances
            .iter()
            .enumerate()
            .max_by_key(|(position, instance)| {
                let playing = self.games.contains_key(&instance.id);
                (playing, instance.last_played_ms, instance.selected, std::cmp::Reverse(*position))
            })
            .map(|(_, instance)| instance)
    }

    /// The instance Discover installs into: the one picked, or else Horizon's own choice.
    pub fn target(&self, cx: &App) -> Option<&Instance> {
        let picked = InterfaceConfig::get(cx).workspace.horizon_target.as_deref();
        if let Some(server) = self.server_places.iter().find(|server| Some(server.id.as_str()) == picked) {
            return Some(server);
        }
        let choices = || self.instances.iter().filter(|instance| instance.takes_content());
        choices()
            .find(|instance| Some(instance.id.as_str()) == picked)
            .or_else(|| choices().find(|instance| instance.selected))
            .or_else(|| choices().next())
    }

    /// What the instances, or the servers, go by.
    pub fn keys(&self, kind: InstanceKind) -> Vec<String> {
        match kind {
            InstanceKind::Client => self
                .instances
                .iter()
                .map(|instance| customization_key(kind, &instance.id, &instance.home))
                .collect(),
            InstanceKind::DedicatedServer => {
                self.servers.iter().map(|server| customization_key(kind, "", &server.dir)).collect()
            },
        }
    }

    /// A group dialog may outlive a refresh, a launch or a switch to another installation.
    pub fn deletable_member(&self, key: &str) -> Option<&Instance> {
        self.instances.iter().find(|instance| {
            customization_key(InstanceKind::Client, &instance.id, &instance.home) == key
                && instance.can_delete()
                && self.status(&instance.id) == InstanceStatus::NotRunning
        })
    }

    pub fn server_places(&self) -> &[Instance] {
        &self.server_places
    }

    pub fn stop_game(&mut self, instance: &str, cx: &mut Context<Self>) {
        if let Some(game) = self.games.get(instance) {
            game.request_cancel.cancel();
            cx.notify();
        }
    }

    pub fn can_switch(&self) -> bool {
        self.games.is_empty() && self.changes == 0
    }

    /// Uses a launcher the user picked, or with `None` whichever is found.
    pub fn use_launcher(&mut self, launcher: Option<PathBuf>, cx: &mut Context<Self>) {
        if !self.can_switch() {
            return;
        }
        let workspace = &mut InterfaceConfig::get_mut(cx).workspace;
        workspace.horizon_launcher = launcher;
        workspace.horizon_target = None;
        workspace.found_skyline = false;
        self.connection = Connection::Checking;
        self.generation += 1;
        self.refresh_pending = false;
        self.refreshing_servers = false;
        if matches!(self.registry, Registry::Loading) {
            self.registry = Registry::Unloaded;
        }
        self.versions.clear();
        self.instances.clear();
        self.servers.clear();
        self.server_places.clear();
        self.installed.clear();
        self.seen.clear();
        self.refreshing = false;
        self.refresh(cx);
        cx.notify();
    }

    /// Repaints once the game that's starting has started, which only its modal action knows.
    fn watch_start(&self, game: ModalAction, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            while game.get_finished_at().is_none() {
                cx.background_executor().timer(Duration::from_millis(200)).await;
            }
            _ = this.update(cx, |_, cx| cx.notify());
        })
        .detach();
    }
}

/// Plays an instance as Pandora's selected Microsoft account, installing and preparing the game
/// first if it has to.
pub fn play(data: &DataEntities, instance: &Instance, window: &mut Window, cx: &mut App) {
    play_at(data, instance, None, window, cx);
}

/// Plays an instance by its ID, such as from a shortcut, once it's known which there are.
pub fn play_once_known(data: &DataEntities, id: String, window: &mut Window, cx: &mut App) {
    data.horizon.update(cx, |state, cx| state.refresh(cx));
    let data = data.clone();
    window
        .spawn(cx, async move |cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(100)).await;
                let over = cx.update(|window, cx| {
                    let state = data.horizon.read(cx);
                    if state.refreshing {
                        return false;
                    }
                    if let Some(instance) = state.instance(&id).cloned() {
                        play(&data, &instance, window, cx);
                    } else {
                        let message = match &state.connection {
                            Connection::Missing(error) => error.clone(),
                            _ => t::instance::unable_to_find().into(),
                        };
                        window.push_notification((NotificationType::Error, message), cx);
                    }
                    true
                });
                if over.unwrap_or(true) {
                    break;
                }
            }
        })
        .detach();
}

/// The same, going straight to a world or server.
pub fn play_at(
    data: &DataEntities,
    instance: &Instance,
    quick_play: Option<QuickPlayLaunch>,
    window: &mut Window,
    cx: &mut App,
) {
    let account = data.accounts.read(cx).selected_account.clone();
    if account.as_ref().is_some_and(|account| account.offline) {
        let message = SharedString::from(t::horizon::needs_microsoft());
        window.push_notification((NotificationType::Error, message), cx);
        return;
    }
    let id = instance.id.clone();
    let game = ModalAction::default();
    let answer = data.horizon.update(cx, |state, cx| {
        if state.games.contains_key(&id) {
            return None;
        }
        state.games.insert(id.clone(), game.clone());
        state.watch_start(game.clone(), cx);
        cx.notify();
        let request = Request::Play {
            instance: id.clone(),
            home: instance.home.clone(),
            options: InterfaceConfig::get(cx)
                .workspace
                .horizon_play
                .get(&instance.home)
                .cloned()
                .unwrap_or_default(),
            account: account.map(|account| account.uuid),
            quick_play,
        };
        Some(state.send(request, game.clone(), cx))
    });
    let Some(answer) = answer else { return };
    let title = t::instance::start::title(&instance.name).into();
    generic::show_modal(window, cx, title, t::instance::start::error().into(), game);

    let state = data.horizon.clone();
    cx.spawn(async move |cx| {
        // What went wrong is already in the launch window, or in a notification of its own
        _ = answer.await;
        state.update(cx, |state, cx| {
            state.games.remove(&id);
            // It counts its own playtime
            state.refresh(cx);
            cx.notify();
        });
    })
    .detach();
}

/// Reads or changes something in an instance's folder, which needs no launcher.
pub fn ask_folder(
    backend: &BackendHandle,
    home: Arc<Path>,
    request: FolderRequest,
) -> impl Future<Output = Result<FolderResponse, String>> + use<> {
    let (channel, answer) = tokio::sync::oneshot::channel();
    backend.send(MessageToBackend::HorizonFolder {
        home,
        request,
        modal_action: ModalAction::default(),
        channel,
    });
    async move { answer.await.unwrap_or_else(|_| Err(t::horizon::interrupted().into())) }
}

/// Changes something in an instance's folder, then has whatever shows it look again.
pub fn change_folder(data: &DataEntities, home: &Path, request: FolderRequest, window: &mut Window, cx: &mut App) {
    let answer = ask_folder(&data.backend_handle, home.into(), request);
    let home = home.to_owned();
    let state = data.horizon.clone();
    window
        .spawn(cx, async move |cx| {
            let answer = answer.await;
            state.update(cx, |_, cx| cx.emit(FolderChanged(home)));
            if let Err(error) = answer {
                let message = SharedString::from(format!("{}. {error}", t::horizon::change_error()));
                _ = cx.update(|window, cx| window.push_notification((NotificationType::Error, message), cx));
            }
        })
        .detach();
}

/// The same from where there's no window to say what went wrong in.
pub fn change_folder_quietly(state: &Entity<HorizonState>, home: &Path, request: FolderRequest, cx: &mut App) {
    let home = home.to_owned();
    state.update(cx, |state, cx| {
        let answer = ask_folder(&state.backend, home.as_path().into(), request);
        cx.spawn(async move |this, cx| {
            if let Err(error) = answer.await {
                log::error!("Unable to change {}: {error}", home.display());
            }
            _ = this.update(cx, |_, cx| cx.emit(FolderChanged(home)));
        })
        .detach();
    });
}

/// Does something to an instance's files that takes a while, and says when it's over.
pub fn work_in_folder(
    data: &DataEntities,
    home: &Path,
    request: FolderRequest,
    modal_action: ModalAction,
    cx: &mut App,
) {
    let (channel, answer) = tokio::sync::oneshot::channel();
    data.backend_handle.send(MessageToBackend::HorizonFolder {
        home: home.into(),
        request,
        modal_action,
        channel,
    });
    let state = data.horizon.clone();
    let home = home.to_owned();
    cx.spawn(async move |cx| {
        _ = answer.await;
        state.update(cx, |_, cx| cx.emit(FolderChanged(home)));
    })
    .detach();
}

/// Has whatever shows an instance's folder look again once `modal_action` is over.
pub fn changed_after(data: &DataEntities, home: &Path, modal_action: ModalAction, cx: &mut App) {
    let state = data.horizon.clone();
    let home = home.to_owned();
    cx.spawn(async move |cx| {
        while modal_action.get_finished_at().is_none() {
            cx.background_executor().timer(Duration::from_millis(200)).await;
        }
        state.update(cx, |_, cx| cx.emit(FolderChanged(home)));
    })
    .detach();
}

/// Removes or switches what Horizon's browser installed in an instance, one after the other, as its
/// launcher keeps them all in the same file.
pub fn change_installed(
    data: &DataEntities,
    instance: &str,
    requests: Vec<Request>,
    window: &mut Window,
    cx: &mut App,
) {
    let state = data.horizon.clone();
    let instance = instance.to_owned();
    state.update(cx, |state, _| state.changes += 1);
    window
        .spawn(cx, async move |cx| {
            let mut problem = None;
            for request in requests {
                let answer = state.update(cx, |state, cx| state.send(request, ModalAction::default(), cx));
                if let Err(error) = answer.await {
                    problem = Some(error);
                    break;
                }
            }
            state.update(cx, |state, cx| {
                state.changes -= 1;
                state.load_installed(&instance, cx);
                if let Some(home) = state.instance(&instance).map(|instance| instance.home.clone()) {
                    cx.emit(FolderChanged(home));
                }
                state.refresh(cx);
                cx.notify();
            });
            if let Some(error) = problem {
                let message = SharedString::from(format!("{}. {error}", t::horizon::change_error()));
                _ = cx.update(|window, cx| window.push_notification((NotificationType::Error, message), cx));
            }
        })
        .detach();
}

/// Puts files in an instance's folder, showing how it goes. The future ends once that's over, with
/// whether everything went in.
pub fn install_files(
    data: &DataEntities,
    home: &Path,
    content: ContentInstall,
    window: &mut Window,
    cx: &mut App,
) -> gpui::Task<bool> {
    let modal_action = ModalAction::default();
    generic::show_notification(window, cx, t::instance::content::install::error().into(), modal_action.clone());
    let state = data.horizon.clone();
    let backend = data.backend_handle.clone();
    let lock = state.read(cx).install_lock.clone();
    let home = home.to_owned();
    cx.spawn(async move |cx| {
        let _turn = lock.lock().await;
        backend.send(MessageToBackend::InstallContent {
            content,
            modal_action: modal_action.clone(),
        });
        while modal_action.get_finished_at().is_none() {
            cx.background_executor().timer(Duration::from_millis(200)).await;
        }
        state.update(cx, |_, cx| cx.emit(FolderChanged(home)));
        modal_action.get_error_message().is_none() && !modal_action.has_requested_cancel()
    })
}

/// What has a server start, stop or back up, with what it's to be started with.
pub fn manage_request(dir: &Path, action: ServerAction, cx: &App) -> Request {
    let options = InterfaceConfig::get(cx).workspace.horizon_servers.get(dir).cloned().unwrap_or_default();
    Request::Manage {
        dir: dir.to_owned(),
        action,
        environment: runtime::environment(&options.environment, options.memory, options.jvm_flags.as_ref()),
        arguments: options.arguments,
    }
}

/// Changes something, then asks again how things stand. `progress` shows what's going on while it
/// takes its time; without it only an error is shown.
pub fn change(
    data: &DataEntities,
    request: Request,
    error_title: &'static str,
    progress: bool,
    window: &mut Window,
    cx: &mut App,
    then: impl FnOnce(Response, &mut Window, &mut App) + 'static,
) {
    let modal_action = ModalAction::default();
    let signing_in = matches!(request, Request::SignIn(_));
    let working = match &request {
        Request::Manage { dir, action, .. } => Some((dir.clone(), *action)),
        _ => None,
    };
    let installing = match &request {
        Request::Install { instance, project, .. } => Some((instance.clone(), project.clone())),
        _ => None,
    };
    let looked_at = match &request {
        Request::Install { instance, .. } | Request::RemoveContent { instance, .. } => Some(instance.clone()),
        _ => None,
    };
    let answer = data.horizon.update(cx, |state, cx| {
        state.changes += 1;
        if let Some((dir, action)) = &working {
            state.working.insert(dir.clone(), *action);
        }
        if let Some((_, project)) = &installing {
            state.installing = Some(project.clone());
        }
        cx.notify();
        state.send(request, modal_action.clone(), cx)
    });
    if signing_in {
        generic::show_modal(window, cx, t::horizon::sign_in().into(), error_title.into(), modal_action.clone());
    } else if progress {
        generic::show_notification(window, cx, error_title.into(), modal_action.clone());
    }

    let state = data.horizon.clone();
    window
        .spawn(cx, async move |cx| {
            let answer = answer.await;
            _ = state.update(cx, |state, cx| {
                state.changes -= 1;
                if let Some((dir, _)) = &working {
                    state.working.remove(dir);
                }
                if installing.is_some() {
                    state.installing = None;
                }
                if let Some(instance) = &looked_at {
                    state.load_installed(instance, cx);
                    if let Some(home) = state.instance(instance).map(|instance| instance.home.clone()) {
                        cx.emit(FolderChanged(home));
                    }
                }
                state.refresh(cx);
                cx.notify();
            });
            _ = cx.update(|window, cx| match answer {
                Ok(_) if modal_action.has_requested_cancel() => {},
                Ok(response) => then(response, window, cx),
                Err(_) if progress => {},
                Err(error) => {
                    let message = SharedString::from(format!("{error_title}. {error}"));
                    window.push_notification((NotificationType::Error, message), cx);
                },
            });
        })
        .detach();
}

/// Asks what installing `project` into `instance` would mean.
pub fn review(
    data: &DataEntities,
    instance: &str,
    project: &Project,
    cx: &App,
) -> impl Future<Output = Result<bridge::horizon::Review, String>> + use<> {
    let request = Request::Review {
        instance: instance.into(),
        kind: project.kind,
        project: project.id.to_string(),
    };
    let answer = data.horizon.read(cx).send(request, ModalAction::default(), cx);
    async move {
        match answer.await? {
            Response::Review(review) => Ok(review),
            _ => Err(t::horizon::interrupted().into()),
        }
    }
}

/// Asks something without showing that it's going on.
pub fn send(data: &DataEntities, request: Request, cx: &App) -> impl Future<Output = Answer> + use<> {
    data.horizon.read(cx).send(request, ModalAction::default(), cx)
}

pub fn show_error(error: &str, window: &mut Window, cx: &mut App) {
    let message = SharedString::from(format!("{}. {error}", t::horizon::change_error()));
    window.push_notification((NotificationType::Error, message), cx);
}

/// Opens Horizon's own launcher, for what Pandora leaves to it.
pub fn open_launcher(data: &DataEntities, window: &mut Window, cx: &mut App) {
    change(data, Request::OpenLauncher, t::horizon::open_error(), false, window, cx, |_, _, _| {});
}

#[cfg(test)]
mod tests {
    use bridge::{
        horizon::{Installed, Instance},
        instance::InstanceStatus,
        modal_action::ModalAction,
    };

    use super::HorizonState;

    fn state(instances: serde_json::Value) -> HorizonState {
        let mut state = HorizonState::new(bridge::handle::create_pair().1);
        state.instances = serde_json::from_value::<Vec<Instance>>(instances).unwrap();
        state
    }

    #[test]
    fn forgetting_a_server_requires_a_current_idle_entry() {
        use bridge::horizon::{Server, ServerAction};
        let mut launcher = state(serde_json::json!([]));
        let server: Server = serde_json::from_value(serde_json::json!({
            "name":"Town", "dir":"servers/town", "phase":"stopped"
        }))
        .unwrap();
        let dir = server.dir.clone();
        assert!(!launcher.can_forget_server(&dir));
        launcher.servers.push(server);
        assert!(launcher.can_forget_server(&dir));
        launcher.working.insert(dir.clone(), ServerAction::Backup);
        assert!(!launcher.can_forget_server(&dir));
        launcher.working.clear();
        for phase in ["starting", "running", "stopping", "restarting"] {
            launcher.servers[0].phase = phase.into();
            assert!(!launcher.can_forget_server(&dir));
        }
    }

    #[test]
    fn group_keys_follow_renames_but_do_not_cross_installations() {
        use schema::game::InstanceKind::Client;
        let mut launcher = state(serde_json::json!([
            {"id":"world", "name":"One", "home":"horizon/instances/world"}
        ]));
        let keys = launcher.keys(Client);
        launcher.instances[0].name = "Renamed".into();
        assert_eq!(keys, launcher.keys(Client));
        assert!(launcher.deletable_member(&keys[0]).is_some());
        launcher.games.insert("world".into(), ModalAction::default());
        assert!(launcher.deletable_member(&keys[0]).is_none());
        launcher.games.clear();
        launcher.instances[0].home = "skyline/instances/world".into();
        assert_ne!(keys, launcher.keys(Client));
        assert!(launcher.deletable_member(&keys[0]).is_none());
        launcher.instances[0].kind = "default".into();
        assert!(launcher.deletable_member(&launcher.keys(Client)[0]).is_none());
    }

    #[test]
    fn quickplay_starts_what_was_played_last() {
        let mut state = state(serde_json::json!([
            {"id": "default", "name": "Default", "home": "/a", "selected": true},
            {"id": "old", "name": "Old", "home": "/b", "last_played_ms": 1},
            {"id": "new", "name": "New", "home": "/c", "last_played_ms": 2},
        ]));
        let latest = |state: &HorizonState| state.latest_instance().map(|instance| instance.id.clone());
        assert_eq!(latest(&state).as_deref(), Some("new"));
        // One that's being played stays there, so its button can stop it
        state.games.insert("old".into(), ModalAction::default());
        assert_eq!(latest(&state).as_deref(), Some("old"));
        state.instances.truncate(1);
        assert_eq!(latest(&state).as_deref(), Some("default"));
        state.instances.clear();
        assert_eq!(latest(&state), None);
    }

    #[test]
    fn a_game_goes_from_launching_to_running_to_stopping() {
        let mut state = state(serde_json::json!([]));
        assert_eq!(state.status("default"), InstanceStatus::NotRunning);
        let game = ModalAction::default();
        state.games.insert("default".into(), game.clone());
        assert_eq!(state.status("default"), InstanceStatus::Launching);
        game.set_finished();
        assert_eq!(state.status("default"), InstanceStatus::Running);
        game.request_cancel.cancel();
        assert_eq!(state.status("default"), InstanceStatus::Stopping);
    }

    #[test]
    fn a_modpack_counts_as_installed_once_it_has_its_instance() {
        let mut state = state(serde_json::json!([
            {"id": "pack:sky", "name": "Sky", "home": "/a", "kind": "pack"},
        ]));
        let map = Installed {
            project: "map".into(),
            ..Default::default()
        };
        state.installed.insert("default".into(), vec![map]);
        assert!(state.is_installed("default", "sky"));
        assert!(state.is_installed("default", "map"));
        assert!(!state.is_installed("other", "map"));
        assert!(!state.instances[0].takes_content());
    }
}
