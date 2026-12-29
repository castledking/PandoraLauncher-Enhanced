//! Hytale dedicated servers.
//!
//! They live under `games/hytale/servers/<name>/` with their own record ([`HytaleServerConfiguration`])
//! and their own registry here, so the Minecraft instance loader never sees them and older Pandora
//! versions, which only scan `instances/` and `servers/`, leave them alone. What they share with
//! Minecraft servers is the plumbing: the console scrollback, the managed Java runtimes and the way
//! processes are supervised from [`BackendState::check_child_processes`].

mod account;
mod auth;
mod backup;
mod character;
mod content;
mod downloader;
mod icon;
mod java;
mod last_player;
mod mods;
pub(crate) mod open;
mod package;
mod properties;
mod recovery;

use recovery::{Outcome, Recovery};

use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
    time::{Duration, Instant},
};

use bridge::{
    game_output::GameOutputLogLevel,
    hytale::{
        HytaleConfigRevision, HytaleInstall, HytalePropertiesPatch, HytaleServerId, HytaleServerPropertiesFile,
        HytaleServerSettings, HytaleServerSummary, Patchline,
    },
    instance::InstanceStatus,
    message::{EmbeddedOrRaw, GameOutputMsg, MessageToBackend, MessageToFrontend},
    modal_action::{ModalAction, ProgressTrackerFinishType},
};
use command::{PandoraCommand, PandoraProcess, PandoraStdioReadMode, PandoraStdioWriteMode};
use parking_lot::Mutex;
use rustc_hash::FxHashMap;
use schema::{
    game::GameId,
    hytale::{self, HytaleServerConfiguration, HytaleServerFiles},
    instance::InstanceMemoryConfiguration,
};

use crate::{
    BackendState, log_reader,
    server::{ServerConsole, write_command},
};

/// A server's record, in its folder.
const RECORD: &str = "info_v1.json";

/// How long a server asked to terminate gets before it's killed.
const KILL_GRACE: Duration = Duration::from_secs(15);

#[derive(Default)]
pub struct HytaleServers {
    entries: Mutex<FxHashMap<HytaleServerId, HytaleServerEntry>>,
    /// Kept apart from the entries so a console stays subscribed across restarts, as a
    /// Minecraft server's does.
    consoles: Mutex<FxHashMap<HytaleServerId, ServerConsole>>,
    next_id: AtomicU32,
    /// Who's signed in to Hytale, for Quickplay's player.
    account: account::HytaleAccount,
}

struct HytaleServerEntry {
    name: Arc<str>,
    icon: Option<EmbeddedOrRaw>,
    root: Arc<Path>,
    configuration: HytaleServerConfiguration,
    /// Between asking to start and the process existing: Java is being prepared.
    starting: bool,
    updating: bool,
    running: Option<RunningHytaleServer>,
    recovery: Recovery,
}

struct RunningHytaleServer {
    started: Instant,
    /// Taken out only to kill it.
    process: Option<PandoraProcess>,
    stdin: Option<std::io::PipeWriter>,
    login: Arc<Mutex<auth::DeviceLogin>>,
    stop: Option<StopPhase>,
    restart: Option<ModalAction>,
}

/// How far a stop has got. A server first gets [`hytale::STOP_COMMAND`] and
/// [`hytale::STOP_GRACE_SECONDS`] to save and exit, then is asked to terminate, then is killed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StopPhase {
    Asked {
        terminate_at: Instant,
    },
    Terminating {
        kill_at: Instant,
    },
}

impl StopPhase {
    fn asked(now: Instant) -> Self {
        StopPhase::Asked {
            terminate_at: now + Duration::from_secs(hytale::STOP_GRACE_SECONDS),
        }
    }

    /// What to do with a server still running at `now`: the next phase, and whether that means
    /// terminating or killing it.
    fn escalate(self, now: Instant) -> Option<(StopPhase, Escalation)> {
        match self {
            StopPhase::Asked { terminate_at } if now >= terminate_at => Some((
                StopPhase::Terminating {
                    kill_at: now + KILL_GRACE,
                },
                Escalation::Terminate,
            )),
            StopPhase::Terminating { kill_at } if now >= kill_at => Some((self, Escalation::Kill)),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Escalation {
    Terminate,
    Kill,
}

impl HytaleServerEntry {
    fn status(&self) -> InstanceStatus {
        match &self.running {
            Some(running) if running.stop.is_some() => InstanceStatus::Stopping,
            Some(_) => InstanceStatus::Running,
            None if self.starting => InstanceStatus::Launching,
            None => InstanceStatus::NotRunning,
        }
    }

    fn server_dir(&self) -> PathBuf {
        self.root.join(hytale::GAME_DIR).join(hytale::SERVER_DIR)
    }

    fn files(&self) -> Option<HytaleServerFiles> {
        HytaleServerFiles::find(&self.root.join(hytale::GAME_DIR))
    }

    fn summary(&self, id: HytaleServerId) -> HytaleServerSummary {
        HytaleServerSummary {
            id,
            name: self.name.clone(),
            icon: self.icon.clone(),
            root_path: self.root.clone(),
            server_dir: self.server_dir().into(),
            status: self.status(),
            updating: self.updating,
            channel: package::channel(&self.root),
            can_restore: package::can_restore(&self.root),
            backups: backup::list(&self.root),
            retry_at: self.recovery.retry_at,
            device_code: self.running.as_ref().and_then(|r| r.login.lock().code.clone()),
            configuration: self.configuration.clone(),
            files_present: self.files().is_some(),
            version: mods::installed_version(&self.server_dir()),
        }
    }
}

impl HytaleServers {
    fn console<R>(&self, id: HytaleServerId, f: impl FnOnce(&mut ServerConsole) -> R) -> R {
        f(self.consoles.lock().entry(id).or_default())
    }

    fn register(&self, name: Arc<str>, root: Arc<Path>, configuration: HytaleServerConfiguration) -> HytaleServerId {
        let icon = icon::load(&root);
        let id = HytaleServerId(self.next_id.fetch_add(1, Ordering::Relaxed));
        self.entries.lock().insert(
            id,
            HytaleServerEntry {
                name,
                icon,
                root,
                configuration,
                starting: false,
                updating: false,
                running: None,
                recovery: Recovery::default(),
            },
        );
        id
    }

    fn is_name_taken(&self, name: &str) -> bool {
        self.entries.lock().values().any(|entry| entry.name.eq_ignore_ascii_case(name))
    }
}

/// Why `settings` can't be saved, if they can't, before looking at the server they're for.
fn settings_error(settings: &HytaleServerSettings) -> Option<String> {
    if !is_valid_server_name(&settings.name) {
        return Some(format!("'{}' can't be used as a server name", settings.name));
    }
    if let Some(memory) = &settings.memory
        && memory.enabled
    {
        if memory.min == 0 || memory.max == 0 {
            return Some("The memory limits need to be more than 0 MiB".into());
        }
        if memory.min > memory.max {
            return Some("The minimum memory can't be more than the maximum".into());
        }
    }
    if settings.port == Some(0) {
        return Some("The port needs to be between 1 and 65535".into());
    }
    None
}

/// A line from Pandora itself in a server's console, as opposed to one the server printed.
fn launcher_line(level: GameOutputLogLevel, text: String) -> GameOutputMsg {
    GameOutputMsg {
        time: chrono::Utc::now().timestamp_millis(),
        level,
        text: Arc::new([text.into()]),
    }
}

/// Whether `name` can be a server's folder name.
fn is_valid_server_name(name: &str) -> bool {
    !name.is_empty()
        && name.trim() == name
        && !name.starts_with('.')
        && crate::fs::is_single_component_path_str(name)
        && sanitize_filename::is_sanitized_with_options(
            name,
            sanitize_filename::OptionsForCheck {
                windows: true,
                ..Default::default()
            },
        )
}

fn new_configuration(imported_from: Option<Arc<Path>>) -> HytaleServerConfiguration {
    HytaleServerConfiguration {
        imported_from,
        // The server manual asks for at least 4 GB, which the JVM's own default (a quarter of
        // the computer's memory) doesn't reach on smaller machines
        memory: Some(InstanceMemoryConfiguration {
            enabled: true,
            min: 1024,
            max: 4096,
        }),
        ..Default::default()
    }
}

impl BackendState {
    /// One writer per stopped server. Keep the registry accessible during disk or network I/O.
    fn lock_hytale_files(&self, id: HytaleServerId) -> anyhow::Result<(Arc<Path>, impl Drop + '_)> {
        let root = {
            let mut entries = self.hytale.entries.lock();
            let entry = entries.get_mut(&id).ok_or_else(|| anyhow::anyhow!("Unknown Hytale server"))?;
            anyhow::ensure!(
                !entry.updating && !entry.starting && entry.running.is_none() && entry.recovery.retry_at.is_none(),
                "Stop the server and cancel pending restarts before changing server files"
            );
            anyhow::ensure!(
                !package::interrupted(&entry.root) && !backup::interrupted(&entry.root),
                "Recover the interrupted server file change first."
            );
            entry.updating = true;
            entry.root.clone()
        };
        let unlock = scopeguard::guard((), move |_| {
            if let Some(entry) = self.hytale.entries.lock().get_mut(&id) {
                entry.updating = false;
            }
        });
        self.send_hytale_servers();
        Ok((root, unlock))
    }

    /// Reads every Hytale server's record. Called once at start-up; servers are added and removed
    /// through the launcher after that.
    pub(crate) fn load_hytale_servers(&self) {
        let dir = &self.directories.hytale_servers_dir;
        let Ok(read_dir) = std::fs::read_dir(dir) else {
            self.send_hytale_servers();
            return;
        };

        for entry in read_dir.flatten() {
            let root = entry.path();
            let record = root.join(RECORD);
            if !record.is_file() {
                continue;
            }
            let Some(name) = root.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            match crate::fs::read_json::<HytaleServerConfiguration>(&record) {
                Ok(configuration) if configuration.game == GameId::Hytale => {
                    self.hytale.register(name.into(), root.as_path().into(), configuration);
                },
                Ok(configuration) => {
                    log::warn!("Skipping {root:?}: its record is for {}, not Hytale", configuration.game.name());
                },
                Err(err) => log::error!("Unable to read the Hytale server at {root:?}: {err}"),
            }
        }

        self.send_hytale_servers();
    }

    pub(crate) fn send_hytale_servers(&self) {
        let mut servers: Vec<HytaleServerSummary> =
            self.hytale.entries.lock().iter().map(|(id, entry)| entry.summary(*id)).collect();
        servers.sort_by_cached_key(|server| server.name.to_lowercase());
        self.send.send(MessageToFrontend::HytaleServersUpdated {
            servers: servers.into(),
        });
    }

    /// The game folders of official Hytale installs that have the server files.
    pub(crate) fn find_hytale_installs(&self) -> Vec<PathBuf> {
        let Some(base) = directories::BaseDirs::new() else {
            return Vec::new();
        };
        let roots = hytale::official_data_roots(base.home_dir(), Some(base.data_dir()));
        hytale::official_install_candidates(&roots)
    }

    pub(crate) fn hytale_installs(&self) -> Vec<HytaleInstall> {
        let describe = |folder: PathBuf| HytaleInstall {
            channel: if folder.components().any(|part| part.as_os_str() == Patchline::PreRelease.name()) {
                Patchline::PreRelease
            } else {
                Patchline::Release
            },
            version: mods::installed_version(&folder.join(hytale::SERVER_DIR)),
            folder,
        };
        self.find_hytale_installs().into_iter().map(describe).collect()
    }

    pub(crate) async fn import_hytale_server(
        self: &Arc<Self>,
        name: Arc<str>,
        source: PathBuf,
        modal_action: ModalAction,
    ) {
        match self.import_hytale_server_inner(&name, &source, &modal_action).await {
            Ok(()) => {
                self.send.send_success(format!("Hytale server '{name}' added"));
                modal_action.set_finished();
            },
            Err(err) => modal_action.set_finished_with_error(err.into()),
        }
    }

    async fn import_hytale_server_inner(
        self: &Arc<Self>,
        name: &str,
        source: &Path,
        modal_action: &ModalAction,
    ) -> Result<(), String> {
        if !is_valid_server_name(name) {
            return Err(format!("'{name}' can't be used as a server name"));
        }
        let Some(files) = HytaleServerFiles::find(source) else {
            return Err(format!(
                "{} doesn't have the Hytale server files. Pick the folder holding {}/{} and {}, or the {} folder itself.",
                source.display(),
                hytale::SERVER_DIR,
                hytale::SERVER_JAR,
                hytale::ASSETS_ZIP,
                hytale::SERVER_DIR,
            ));
        };

        let root = self.directories.hytale_servers_dir.join(name);
        if root.exists() || self.hytale.is_name_taken(name) {
            return Err(format!("There's already a Hytale server called '{name}'"));
        }

        // Reserve a distinct root before copying. A concurrent downloader may have
        // completed since the name check above.
        std::fs::create_dir_all(&self.directories.hytale_servers_dir)
            .and_then(|_| std::fs::create_dir(&root))
            .map_err(|err| format!("Cannot create the server folder: {err}"))?;
        let tracker = modal_action.push_tracker("Copying the Hytale server files".into());
        let game = root.join(hytale::GAME_DIR);
        let copy = {
            let tracker = tracker.clone();
            let game = game.clone();
            tokio::task::spawn_blocking(move || -> std::io::Result<()> {
                let server_dir = game.join(hytale::SERVER_DIR);
                std::fs::create_dir_all(&server_dir)?;
                crate::fs::copy_content_recursive(&files.server_dir, &server_dir, false, &|done, total| {
                    tracker.set_total(total as usize);
                    tracker.set_count(done as usize);
                    true
                })?;
                // A copy rather than a hard link: the official launcher may rewrite its Assets.zip
                // when it updates, and the server should keep the one it was imported with
                crate::fs::fastcopy(&files.assets, &game.join(hytale::ASSETS_ZIP), true, false)
            })
            .await
        };

        let copied = match copy {
            Ok(result) => result.map_err(|err| format!("Unable to copy the server files: {err}")),
            Err(err) => Err(format!("Unable to copy the server files: {err}")),
        };
        if let Err(err) = copied {
            tracker.set_finished(ProgressTrackerFinishType::Error);
            _ = std::fs::remove_dir_all(&root);
            return Err(err);
        }

        let configuration = new_configuration(Some(source.into()));
        let record = serde_json::to_vec_pretty(&configuration).map_err(|err| err.to_string())?;
        if let Err(err) = crate::fs::write_safe(&root.join(RECORD), &record) {
            tracker.set_finished(ProgressTrackerFinishType::Error);
            _ = std::fs::remove_dir_all(&root);
            return Err(format!("Unable to save the server: {err}"));
        }
        tracker.set_finished(ProgressTrackerFinishType::Normal);

        self.hytale.register(name.into(), root.into(), configuration);
        self.send_hytale_servers();
        Ok(())
    }

    /// Called only on normal backend ticks, never on the final shutdown tick. Start one
    /// due server per tick so other commands can run between Java runtime resolutions.
    pub(crate) async fn retry_due_hytale_server(self: &Arc<Self>) {
        if self.should_quit.load(Ordering::Relaxed) {
            return;
        }
        let now = Instant::now();
        let due =
            self.hytale.entries.lock().iter().find_map(|(&id, entry)| {
                entry.recovery.retry_at.filter(|at| *at <= now).map(|_| (id, entry.name.clone()))
            });
        if let Some((id, name)) = due {
            let action = ModalAction::default();
            self.start_hytale_server(id, action.clone(), true).await;
            if let Some(error) = action.get_error_message() {
                self.send.send_error(format!("Unable to restart Hytale server '{name}': {error}"));
            }
        }
    }

    pub(crate) fn cancel_hytale_auto_restart(&self, id: HytaleServerId, retry_at: Instant) {
        {
            let mut entries = self.hytale.entries.lock();
            let Some(entry) = entries.get_mut(&id) else { return };
            if entry.recovery.retry_at != Some(retry_at) {
                return;
            }
            entry.recovery = Recovery::default();
        }
        self.hytale.console(id, |console| {
            console.push(launcher_line(GameOutputLogLevel::Info, "[Pandora] Automatic restart cancelled".into()))
        });
        self.send_hytale_servers();
    }

    /// Starts a server with a runtime compatible with the installed server JAR.
    pub(crate) async fn start_hytale_server(
        self: &Arc<Self>,
        id: HytaleServerId,
        modal_action: ModalAction,
        automatic: bool,
    ) {
        let prepared = {
            let mut entries = self.hytale.entries.lock();
            let Some(entry) = entries.get_mut(&id) else {
                modal_action.set_finished_with_error("Unable to find that Hytale server".into());
                return;
            };
            if entry.updating || package::interrupted(&entry.root) || backup::interrupted(&entry.root) {
                modal_action.set_finished_with_error(
                    "Server files are being changed or a previous update was interrupted. Check .pandora-switching and .pandora-restoring."
                        .into(),
                );
                return;
            }
            if entry.running.is_some() || entry.starting {
                modal_action.set_finished();
                return;
            }
            if automatic {
                entry.recovery.retry_at = None;
            } else {
                entry.recovery = Recovery::default();
            }
            let Some(files) = entry.files() else {
                modal_action.set_finished_with_error(
                    format!(
                        "The Hytale server files are missing from {}. Add the server again from an official install.",
                        entry.root.join(hytale::GAME_DIR).display()
                    )
                    .into(),
                );
                drop(entries);
                self.send_hytale_servers();
                return;
            };
            entry.starting = true;
            (entry.name.clone(), entry.configuration.clone(), files)
        };
        self.send_hytale_servers();

        let (name, configuration, files) = prepared;
        let result = self
            .spawn_hytale_server(id, &name, &configuration, &files, &modal_action, automatic)
            .await;

        if let Some(entry) = self.hytale.entries.lock().get_mut(&id) {
            entry.starting = false;
        }
        match result {
            Ok(()) => modal_action.set_finished(),
            Err(err) => {
                self.hytale.console(id, |console| {
                    console.push(launcher_line(GameOutputLogLevel::Error, format!("[Pandora] {err}")))
                });
                modal_action.set_finished_with_error(err.into());
            },
        }
        self.send_hytale_servers();
    }

    async fn spawn_hytale_server(
        self: &Arc<Self>,
        id: HytaleServerId,
        name: &str,
        configuration: &HytaleServerConfiguration,
        files: &HytaleServerFiles,
        modal_action: &ModalAction,
        automatic: bool,
    ) -> Result<(), String> {
        let java = self.resolve_hytale_java(configuration, files, modal_action).await?;

        let has_aot_cache = files.server_dir.join(hytale::AOT_CACHE).is_file();
        let mut command = PandoraCommand::new(java.into_os_string());
        command.current_dir(&files.server_dir);
        for arg in hytale::launch_arguments(configuration, has_aot_cache) {
            command.arg(arg);
        }
        command.stdin(PandoraStdioWriteMode::Pipe);
        command.stdout(PandoraStdioReadMode::Pipe);
        command.stderr(PandoraStdioReadMode::Pipe);

        let launch_tracker = modal_action.push_tracker("Starting server".into());
        let mut child = match command.spawn().await {
            Ok(child) => child,
            Err(err) => {
                launch_tracker.set_finished(ProgressTrackerFinishType::Error);
                return Err(format!("Unable to start the server: {err}"));
            },
        };
        launch_tracker.set_finished(ProgressTrackerFinishType::Normal);

        log::info!("Started Hytale server {name} (pid {})", child.process.id());

        // Retain the crash context across retries, including for a newly attached console.
        if !automatic {
            self.hytale.console(id, |console| console.history.clear());
        }

        let output = child
            .stdout
            .take()
            .map(|stdout| log_reader::start_plain_output(stdout, child.stderr.take()));

        let login = Arc::new(Mutex::new(auth::DeviceLogin::default()));
        if let Some(entry) = self.hytale.entries.lock().get_mut(&id) {
            entry.running = Some(RunningHytaleServer {
                started: Instant::now(),
                login: login.clone(),
                process: Some(child.process),
                stdin: child.stdin.take(),
                stop: None,
                restart: None,
            });
        }
        self.quit_coordinator.set_can_quit(false);

        if let Some(mut output) = output {
            let this = self.clone();
            tokio::task::spawn(async move {
                while let Some(mut message) = output.recv().await {
                    let mut changed = false;
                    let mut sensitive = false;
                    for line in message.text.iter() {
                        changed |= login.lock().observe(line, Instant::now());
                        sensitive |= auth::sensitive(line);
                    }
                    if changed {
                        this.send_hytale_servers();
                    }
                    if sensitive {
                        message.text = Arc::new(["[Pandora] Private authentication details hidden".into()]);
                    }
                    this.hytale.console(id, |console| console.push(message));
                }
            });
        }

        Ok(())
    }

    /// Asks a server to save and shut down. [`Self::check_hytale_processes`] terminates it, then
    /// kills it, if it takes too long.
    pub(crate) fn stop_hytale_server(&self, id: HytaleServerId) {
        self.request_hytale_shutdown(id, None);
    }

    pub(crate) fn restart_hytale_server(&self, id: HytaleServerId, modal_action: ModalAction) {
        self.request_hytale_shutdown(id, Some(modal_action));
    }

    fn request_hytale_shutdown(&self, id: HytaleServerId, restart: Option<ModalAction>) {
        {
            let mut entries = self.hytale.entries.lock();
            let Some(running) = entries.get_mut(&id).and_then(|entry| entry.running.as_mut()) else {
                if let Some(action) = restart {
                    action.set_finished_with_error("The Hytale server is no longer running".into());
                }
                return;
            };
            if running.stop.is_some() {
                if let Some(action) = restart {
                    action.set_finished_with_error("The Hytale server is already stopping".into());
                }
                return;
            }
            running.restart = restart;
            running.stop = Some(StopPhase::asked(Instant::now()));
            if !write_command(&mut running.stdin, hytale::STOP_COMMAND) {
                // The console is gone, so go straight to asking the process to end
                running.stop = Some(StopPhase::Asked {
                    terminate_at: Instant::now(),
                });
            }
        }
        self.hytale.console(id, |console| {
            console.push(launcher_line(GameOutputLogLevel::Info, "[Pandora] Stopping the server".into()))
        });
        self.send_hytale_servers();
    }

    pub(crate) fn send_hytale_server_command(&self, id: HytaleServerId, command: &str) {
        let command = command.trim();
        if command.is_empty() {
            return;
        }
        let changed = {
            let mut entries = self.hytale.entries.lock();
            let Some(running) = entries.get_mut(&id).and_then(|entry| entry.running.as_mut()) else {
                return;
            };
            if running.stop.is_some() {
                return;
            }
            // Hold the prompt lock across the write so a fast reply cannot precede the request.
            let mut login = running.login.lock();
            if !write_command(&mut running.stdin, command) {
                return;
            }
            login.command(command, Instant::now())
        };
        if changed {
            self.send_hytale_servers();
        }
        if !auth::sensitive(command) {
            self.hytale.console(id, |console| {
                console.push(launcher_line(GameOutputLogLevel::Info, format!("> {command}")))
            });
        }
    }

    pub(crate) fn subscribe_hytale_server_console(
        &self,
        id: HytaleServerId,
        channel: tokio::sync::oneshot::Sender<(
            Vec<GameOutputMsg>,
            tokio::sync::mpsc::UnboundedReceiver<GameOutputMsg>,
        )>,
    ) {
        let (sender, receiver) = tokio::sync::mpsc::unbounded_channel();
        let history = self.hytale.console(id, |console| {
            console.subscribers.retain(|tx| !tx.is_closed());
            console.subscribers.push(sender);
            console.history.iter().cloned().collect::<Vec<_>>()
        });
        _ = channel.send((history, receiver));
    }

    pub(crate) fn save_hytale_server_settings(
        &self,
        id: HytaleServerId,
        settings: HytaleServerSettings,
        modal_action: ModalAction,
    ) {
        match self.save_hytale_server_settings_inner(id, settings) {
            Ok(()) => modal_action.set_finished(),
            Err(err) => modal_action.set_finished_with_error(err.into()),
        }
        self.send_hytale_servers();
    }

    fn save_hytale_server_settings_inner(
        &self,
        id: HytaleServerId,
        settings: HytaleServerSettings,
    ) -> Result<(), String> {
        if let Some(err) = settings_error(&settings) {
            return Err(err);
        }

        let mut entries = self.hytale.entries.lock();
        let renamed = entries.get(&id).is_some_and(|entry| *entry.name != *settings.name);
        let name_taken = renamed
            && entries
                .iter()
                .any(|(other, entry)| *other != id && entry.name.eq_ignore_ascii_case(&settings.name));
        let Some(entry) = entries.get_mut(&id) else {
            return Err("Unable to find that Hytale server".into());
        };

        if entry.updating {
            return Err("Wait for the server files to finish updating".into());
        }
        let new_root = renamed.then(|| self.directories.hytale_servers_dir.join(&*settings.name));
        if let Some(new_root) = &new_root {
            if entry.running.is_some() || entry.starting {
                return Err("Stop the server before renaming it".into());
            }
            // A change of case alone finds the server's own folder on a case-insensitive disk
            if name_taken || (new_root.exists() && !entry.name.eq_ignore_ascii_case(&settings.name)) {
                return Err(format!("There's already a Hytale server called '{}'", settings.name));
            }
        }

        let configuration = settings.applied_to(&entry.configuration);
        let record = serde_json::to_vec_pretty(&configuration).map_err(|err| err.to_string())?;
        crate::fs::write_safe(&entry.root.join(RECORD), &record)
            .map_err(|err| format!("Unable to save the server's settings: {err}"))?;
        entry.configuration = configuration;
        if !entry.configuration.auto_restart {
            entry.recovery = Recovery::default();
        }

        if let Some(new_root) = new_root {
            std::fs::rename(&entry.root, &new_root)
                .map_err(|err| format!("The settings were saved, but the server couldn't be renamed: {err}"))?;
            log::info!("Renamed Hytale server {} to {}", entry.name, settings.name);
            entry.root = new_root.into();
            entry.name = settings.name;
        }
        Ok(())
    }

    /// The public details in a server's own `config.json`.
    pub(crate) fn get_hytale_server_properties(
        &self,
        id: HytaleServerId,
    ) -> Result<HytaleServerPropertiesFile, Arc<str>> {
        let entries = self.hytale.entries.lock();
        let Some(entry) = entries.get(&id) else {
            return Err("Unable to find that Hytale server".into());
        };
        properties::read(&entry.server_dir().join(properties::CONFIG_FILE)).map_err(Into::into)
    }

    /// Changes some of the public details in a server's own `config.json`. The entries stay locked
    /// throughout, so the server can't start, be renamed or be deleted in between.
    pub(crate) fn save_hytale_server_properties(
        &self,
        id: HytaleServerId,
        revision: HytaleConfigRevision,
        patch: &HytalePropertiesPatch,
    ) -> Result<HytaleServerPropertiesFile, Arc<str>> {
        let entries = self.hytale.entries.lock();
        let Some(entry) = entries.get(&id) else {
            return Err("Unable to find that Hytale server".into());
        };
        if entry.running.is_some() || entry.starting || entry.updating {
            return Err("Stop the server before changing these. It saves its own settings when it stops.".into());
        }
        let server_dir = entry.server_dir();
        if !server_dir.is_dir() {
            return Err(format!("The Hytale server files are missing from {}", server_dir.display()).into());
        }
        let saved = properties::save(&server_dir.join(properties::CONFIG_FILE), revision, patch)?;
        if !patch.is_empty() {
            log::info!("Saved the public details of Hytale server {}", entry.name);
        }
        Ok(saved)
    }

    /// Removes a stopped server and its folder, saves included.
    pub(crate) fn delete_hytale_server(&self, id: HytaleServerId) {
        let removed = {
            let mut entries = self.hytale.entries.lock();
            match entries.get(&id) {
                Some(entry) if entry.running.is_some() || entry.starting || entry.updating => {
                    self.send.send_warning("Stop the server before deleting it");
                    return;
                },
                Some(_) => entries.remove(&id),
                None => None,
            }
        };
        let Some(entry) = removed else {
            return;
        };
        self.hytale.consoles.lock().remove(&id);
        if let Err(err) = std::fs::remove_dir_all(&entry.root) {
            self.send.send_error(format!("Unable to delete the server's folder: {err}"));
        }
        self.send_hytale_servers();
    }

    /// Notices servers that have exited and moves stops along. Returns whether any Hytale server
    /// is still running, which keeps the launcher from quitting under it.
    pub(crate) fn check_hytale_processes(&self) -> bool {
        let now = Instant::now();
        let mut exited = Vec::new();
        let mut any_running = false;
        let mut expired = false;

        {
            let mut entries = self.hytale.entries.lock();
            for (id, entry) in entries.iter_mut() {
                any_running |= entry.starting;
                let Some(running) = entry.running.as_mut() else {
                    continue;
                };
                expired |= running.login.lock().expire(now);
                let Some(process) = running.process.as_mut() else {
                    // Killed: nothing to wait for any more
                    exited.push((*id, entry.name.clone(), None, Outcome::Stopped, running.restart.take()));
                    entry.running = None;
                    continue;
                };

                match process.try_wait() {
                    Ok(Some(status)) => {
                        let outcome = entry.recovery.after_exit(
                            status.code(),
                            running.stop.is_some(),
                            entry.configuration.auto_restart && !self.should_quit.load(Ordering::Relaxed),
                            running.started,
                            now,
                        );
                        exited.push((*id, entry.name.clone(), Some(status), outcome, running.restart.take()));
                        entry.running = None;
                        continue;
                    },
                    Ok(None) => {},
                    Err(err) => {
                        log::error!("Unable to wait for Hytale server {}: {err}", entry.name);
                        // A failed wait does not establish that the port or world is free.
                        let outcome = if running.stop.is_some() {
                            Outcome::Stopped
                        } else {
                            Outcome::Failed
                        };
                        exited.push((*id, entry.name.clone(), None, outcome, running.restart.take()));
                        entry.running = None;
                        continue;
                    },
                }

                any_running = true;
                if let Some((phase, escalation)) = running.stop.and_then(|stop| stop.escalate(now)) {
                    running.stop = Some(phase);
                    match escalation {
                        Escalation::Terminate => {
                            log::info!("Hytale server {} didn't stop in time, terminating it", entry.name);
                            if let Some(process) = running.process.as_mut() {
                                _ = process.close();
                            }
                        },
                        Escalation::Kill => {
                            log::info!("Hytale server {} didn't terminate in time, killing it", entry.name);
                            if let Some(process) = running.process.take()
                                && let Err(err) = process.kill()
                            {
                                log::error!("Unable to kill Hytale server {}: {err}", entry.name);
                            }
                        },
                    }
                }
            }
        }

        if expired || !exited.is_empty() {
            for (id, name, status, outcome, restart) in exited {
                let mut message = match status {
                    Some(status) => format!("[Pandora] The server stopped ({status})"),
                    None => "[Pandora] The server stopped".to_string(),
                };
                let level = match outcome {
                    Outcome::Stopped => GameOutputLogLevel::Info,
                    Outcome::Retry(seconds) => {
                        message.push_str(&format!(". Restarting in {seconds}s"));
                        self.send
                            .send_warning(format!("Hytale server '{name}' crashed. Restarting in {seconds}s"));
                        GameOutputLogLevel::Error
                    },
                    Outcome::Update => {
                        message.push_str(". Update requested. Pandora cannot apply staged updates yet.");
                        self.send.send_warning(format!(
                            "Hytale server '{name}' requested an update. Automatic restart skipped."
                        ));
                        GameOutputLogLevel::Info
                    },
                    Outcome::Failed | Outcome::Exhausted => {
                        let detail = if outcome == Outcome::Exhausted {
                            ". Automatic restart limit reached. Check the console before starting manually."
                        } else {
                            ""
                        };
                        message.push_str(detail);
                        self.send.send_error(format!("Hytale server '{name}' stopped unexpectedly{detail}"));
                        GameOutputLogLevel::Error
                    },
                };
                self.hytale.console(id, |console| console.push(launcher_line(level, message)));
                if let Some(modal_action) = restart {
                    if status.is_some_and(|status| status.success()) && !self.should_quit.load(Ordering::Relaxed) {
                        any_running = true;
                        self.self_handle.send(MessageToBackend::StartHytaleServer { id, modal_action });
                    } else {
                        modal_action.set_finished_with_error("Restart requires a clean server shutdown".into());
                    }
                }
            }
            self.send_hytale_servers();
        }

        any_running
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use bridge::hytale::HytaleServerSettings;
    use schema::{hytale::HytaleServerConfiguration, instance::InstanceMemoryConfiguration};

    use super::{Escalation, StopPhase, is_valid_server_name, settings_error};

    #[test]
    fn a_stop_waits_then_terminates_then_kills() {
        let start = Instant::now();
        let asked = StopPhase::asked(start);
        assert_eq!(asked.escalate(start), None);
        assert_eq!(asked.escalate(start + Duration::from_secs(29)), None);

        let (terminating, escalation) = asked.escalate(start + Duration::from_secs(30)).unwrap();
        assert_eq!(escalation, Escalation::Terminate);
        let later = start + Duration::from_secs(30);
        assert_eq!(terminating.escalate(later + Duration::from_secs(14)), None);
        assert_eq!(terminating.escalate(later + Duration::from_secs(15)).unwrap().1, Escalation::Kill);
    }

    #[test]
    fn settings_are_checked_before_saving() {
        let good = HytaleServerSettings::of("Survival".into(), &HytaleServerConfiguration::default());
        assert_eq!(settings_error(&good), None);

        let memory = |enabled, min, max| HytaleServerSettings {
            memory: Some(InstanceMemoryConfiguration { enabled, min, max }),
            ..good.clone()
        };
        assert_eq!(settings_error(&memory(true, 1024, 4096)), None);
        assert!(settings_error(&memory(true, 8192, 4096)).unwrap().contains("minimum"));
        assert!(settings_error(&memory(true, 0, 4096)).is_some());
        // Switched off, the numbers aren't used
        assert_eq!(settings_error(&memory(false, 8192, 4096)), None);

        assert!(
            settings_error(&HytaleServerSettings {
                name: "a/b".into(),
                ..good.clone()
            })
            .is_some()
        );
        assert!(
            settings_error(&HytaleServerSettings {
                port: Some(0),
                ..good.clone()
            })
            .is_some()
        );
        assert_eq!(
            settings_error(&HytaleServerSettings {
                port: Some(5599),
                ..good
            }),
            None
        );
    }

    #[test]
    fn server_names_are_plain_folder_names() {
        assert!(is_valid_server_name("Hytale Server"));
        assert!(is_valid_server_name("survival-2"));
        for bad in ["", " padded", ".hidden", "a/b", "..", "con", "what?"] {
            assert!(!is_valid_server_name(bad), "{bad:?} should be refused");
        }
    }
}
