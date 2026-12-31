//! The server a page's tabs are of: one of Pandora's, or one of Horizon's, which its launcher runs.
use std::{path::PathBuf, sync::Arc};

use bridge::{
    handle::BackendHandle,
    horizon::{Request, Response, ServerAction},
    instance::{InstanceID, InstanceStatus},
    message::{GameOutputMsg, LogSource, MessageToBackend, ServerNames},
};
use gpui::{App, Entity, Window};
use schema::server::ServerProperty;

use crate::{
    entity::{
        DataEntities,
        horizon::{self, HorizonState},
        instance::InstanceEntry,
    },
    pages::servers_page::start_server,
};

/// The Minecraft version Horizon's servers are.
const HORIZON_VERSION: &str = "26.3";

#[derive(Clone)]
pub enum ServerRef {
    Minecraft {
        instance: Entity<InstanceEntry>,
        id: InstanceID,
        backend: BackendHandle,
    },
    Horizon {
        data: DataEntities,
        dir: PathBuf,
    },
}

/// What tells a tab that its server has changed.
pub enum Watched {
    Minecraft(Entity<InstanceEntry>),
    Horizon(Entity<HorizonState>),
}

impl ServerRef {
    pub fn minecraft(instance: &Entity<InstanceEntry>, backend: BackendHandle, cx: &App) -> Self {
        Self::Minecraft {
            id: instance.read(cx).id,
            instance: instance.clone(),
            backend,
        }
    }

    pub fn watched(&self) -> Watched {
        match self {
            Self::Minecraft { instance, .. } => Watched::Minecraft(instance.clone()),
            Self::Horizon { data, .. } => Watched::Horizon(data.horizon.clone()),
        }
    }

    pub fn status(&self, cx: &App) -> InstanceStatus {
        match self {
            Self::Minecraft { instance, .. } => instance.read(cx).status,
            Self::Horizon { data, dir } => {
                let state = data.horizon.read(cx);
                let server = state.servers.iter().find(|server| server.dir == *dir);
                server.map_or(InstanceStatus::NotRunning, |server| state.server_status(server))
            },
        }
    }

    pub fn version(&self, cx: &App) -> String {
        match self {
            Self::Minecraft { instance, .. } => instance.read(cx).configuration.minecraft_version.to_string(),
            Self::Horizon { .. } => HORIZON_VERSION.into(),
        }
    }

    /// Whether it may be started. Horizon asks about the EULA before it makes a server.
    pub fn eula_accepted(&self, cx: &App) -> bool {
        match self {
            Self::Minecraft { instance, .. } => {
                let server = instance.read(cx).configuration.server.as_ref();
                server.is_some_and(|server| server.eula_accepted)
            },
            Self::Horizon { .. } => true,
        }
    }

    pub fn start(&self, window: &mut Window, cx: &mut App) {
        match self {
            Self::Minecraft { id, backend, .. } => start_server(*id, backend, window, cx),
            Self::Horizon { data, dir } => {
                let request = horizon::manage_request(dir, ServerAction::Start, cx);
                let error = t::server::action::start_error();
                horizon::change(data, request, error, true, window, cx, |_, _, _| {});
            },
        }
    }

    pub fn send_command(&self, command: &str, window: &mut Window, cx: &mut App) {
        match self {
            Self::Minecraft { id, backend, .. } => backend.send(MessageToBackend::SendServerCommand {
                id: *id,
                command: command.into(),
            }),
            Self::Horizon { data, dir } => {
                let request = Request::ServerCommand {
                    dir: dir.clone(),
                    command: command.to_owned(),
                };
                // What it answers is in the log, which the console shows
                horizon::change(data, request, t::horizon::change_error(), false, window, cx, |_, _, _| {});
            },
        }
    }

    /// Everything the running server has said, and what it says from now on.
    pub async fn console(self) -> Option<(Vec<GameOutputMsg>, tokio::sync::mpsc::UnboundedReceiver<GameOutputMsg>)> {
        match self {
            Self::Minecraft { id, backend, .. } => {
                let (channel, answer) = tokio::sync::oneshot::channel();
                backend.send(MessageToBackend::SubscribeServerConsole { id, channel });
                answer.await.ok()
            },
            Self::Horizon { data, dir } => {
                let (send, mut lines) = tokio::sync::mpsc::channel::<Arc<str>>(256);
                data.backend_handle.send(MessageToBackend::ReadLog {
                    path: dir.join("logs/latest.log").into(),
                    source: LogSource::Folder(dir.into()),
                    send,
                });
                let (forward, live) = tokio::sync::mpsc::unbounded_channel();
                std::thread::spawn(move || {
                    while let Some(line) = lines.blocking_recv() {
                        // The answers to `help`, which completing a command asks for
                        if line.contains("]: System chat: /") {
                            continue;
                        }
                        if forward.send(log_line(&line)).is_err() {
                            break;
                        }
                    }
                });
                Some((Vec::new(), live))
            },
        }
    }

    /// What `help` says about the start of a command, or about all of them.
    pub async fn help(self, about: String, cx: &mut gpui::AsyncApp) -> Vec<String> {
        match self {
            Self::Minecraft { id, backend, .. } => {
                let (channel, answer) = tokio::sync::oneshot::channel();
                let about = about.into();
                backend.send(MessageToBackend::AskServerHelp { id, about, channel });
                answer.await.unwrap_or_default()
            },
            Self::Horizon { data, dir } => {
                let answer = cx.update(|cx| horizon::send(&data, Request::ServerHelp { dir, about }, cx));
                match answer.await {
                    Ok(Response::ServerHelp(lines)) => lines,
                    _ => Vec::new(),
                }
            },
        }
    }

    pub async fn names(self) -> ServerNames {
        let (backend, source) = match self {
            Self::Minecraft { id, backend, .. } => (backend, LogSource::Instance(id)),
            Self::Horizon { data, dir } => (data.backend_handle.clone(), LogSource::Folder(dir.into())),
        };
        let (channel, answer) = tokio::sync::oneshot::channel();
        backend.send(MessageToBackend::GetServerNames { source, channel });
        answer.await.unwrap_or_default()
    }

    pub async fn properties(self, cx: &mut gpui::AsyncApp) -> Vec<ServerProperty> {
        match self {
            Self::Minecraft { id, backend, .. } => {
                let (channel, answer) = tokio::sync::oneshot::channel();
                backend.send(MessageToBackend::GetServerProperties { id, channel });
                answer.await.unwrap_or_default()
            },
            Self::Horizon { data, dir } => {
                let answer = data.horizon.update(cx, |state, cx| state.server_settings(dir, cx));
                answer.await
            },
        }
    }

    pub fn set_properties(&self, properties: Arc<[ServerProperty]>, window: &mut Window, cx: &mut App) {
        match self {
            Self::Minecraft { id, backend, .. } => {
                backend.send(MessageToBackend::SetServerProperties { id: *id, properties });
            },
            Self::Horizon { data, dir } => {
                let request = Request::SetServerSettings {
                    dir: dir.clone(),
                    settings: properties.to_vec(),
                };
                horizon::change(data, request, t::horizon::change_error(), false, window, cx, |_, _, _| {});
            },
        }
    }
}

/// A line such as `[11:20:08] [Server thread/INFO]: Done` of a server's log.
fn log_line(line: &str) -> GameOutputMsg {
    use bridge::game_output::GameOutputLogLevel;

    let split = || {
        let (time, rest) = line.strip_prefix('[')?.split_once("] [")?;
        let (thread, text) = rest.split_once("]: ")?;
        let time = chrono::NaiveTime::parse_from_str(time, "%H:%M:%S").ok()?;
        let today = chrono::Local::now().date_naive().and_time(time);
        let level = match thread.rsplit_once('/')?.1 {
            "FATAL" => GameOutputLogLevel::Fatal,
            "ERROR" => GameOutputLogLevel::Error,
            "WARN" => GameOutputLogLevel::Warn,
            "INFO" => GameOutputLogLevel::Info,
            "DEBUG" => GameOutputLogLevel::Debug,
            "TRACE" => GameOutputLogLevel::Trace,
            _ => GameOutputLogLevel::Other,
        };
        let time = today.and_local_timezone(chrono::Local).earliest()?.timestamp_millis();
        Some((time, level, text))
    };
    let (time, level, text) =
        split().unwrap_or_else(|| (chrono::Local::now().timestamp_millis(), GameOutputLogLevel::Other, line));
    GameOutputMsg {
        time,
        level,
        text: Arc::new([text.into()]),
    }
}
