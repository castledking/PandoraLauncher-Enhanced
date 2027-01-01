//! Pass typed requests to Horizon. Never parse its account store, copy credentials or
//! install registry files ourselves. In particular a native mod can run arbitrary code.
mod cli;
mod find;
pub mod folder;
mod options;
mod registry;
mod skyline;
pub use skyline::skyline_launcher;

use std::{path::Path, sync::Arc};

use bridge::{
    handle::FrontendHandle,
    horizon::{Installed, Instance, Kind, Request, Response, Review, ServerAction},
    message::QuickPlayLaunch,
    modal_action::ModalAction,
};
use schema::server::ServerProperty;
use serde::Deserialize;

use cli::{Horizon, parse};

pub struct Context {
    pub client: reqwest::Client,
    pub java_home: Option<std::path::PathBuf>,
    pub temp_dir: Arc<Path>,
    pub send: FrontendHandle,
}

fn kind_arg(kind: Kind) -> &'static str {
    match kind {
        Kind::Mod => "mod",
        Kind::Resource => "resource",
        Kind::Shader => "shader",
        Kind::Modpack => "modpack",
        Kind::Datapack => "datapack",
    }
}

/// The command for a request that is a single one. Names, IDs and folders stay one argument each,
/// and can't be read as options.
fn args(request: &Request) -> Result<Vec<String>, String> {
    let owned = |args: &[&str]| args.iter().map(|arg| arg.to_string()).collect::<Vec<_>>();
    Ok(match request {
        Request::OpenLauncher
        | Request::SignIn(_)
        | Request::LaunchSettings { .. }
        | Request::SaveLaunchSettings { .. } => Vec::new(),
        Request::Instances => owned(&["--json", "instance", "list"]),
        Request::Versions => owned(&["--json", "versions", "--installed"]),
        Request::CreateInstance { name, .. } => owned(&["--json", "instance", "create", "--", name]),
        Request::SetVersion { id, version } => owned(&["instance", "version", "--", id, version]),
        Request::ImportBuild {
            path,
            base,
            trust_unsigned,
        } => {
            if !trust_unsigned {
                return Err("Confirm that you trust this unsigned build before importing it.".into());
            }
            let file = path.to_str().filter(|_| path.is_absolute()).ok_or("Invalid build path")?;
            if base.is_empty() {
                return Err("Choose an installed base version.".into());
            }
            owned(&[
                "--json",
                "import-build",
                &format!("--version={base}"),
                "--trust-unsigned",
                "--",
                file,
            ])
        },
        Request::RenameInstance { id, name } => owned(&["instance", "rename", "--", id, name]),
        Request::CopyInstance { id, name } => {
            owned(&["--json", "instance", "create", &format!("--copy={id}"), "--", name])
        },
        Request::DeleteInstance { id, .. } => owned(&["instance", "delete", "--", id]),
        Request::Play {
            instance,
            account,
            options,
            quick_play,
            ..
        } => {
            let mut args = owned(&["play", &format!("--instance={instance}")]);
            if let Some(account) = account {
                args.push(format!("--account={account}"));
            }
            if let Some(quick_play) = quick_play {
                let (option, target) = match quick_play {
                    QuickPlayLaunch::Singleplayer(world) => ("world", world),
                    QuickPlayLaunch::Multiplayer(address) => ("server", address),
                    QuickPlayLaunch::Realms(_) => return Err("Horizon can’t open Realms directly.".into()),
                };
                let target = target.to_str().ok_or("Invalid world or server name")?;
                args.push(format!("--{option}={target}"));
            }
            args.extend(options::game_args(&options.arguments)?);
            args
        },
        Request::Servers => owned(&["--json", "servers", "list"]),
        Request::CreateServer {
            name,
            operator,
            accept_eula,
            version,
        } => {
            if !accept_eula {
                return Err("Review the Minecraft EULA before creating a server.".into());
            }
            let mut args = owned(&[
                "--json",
                "servers",
                "create",
                &format!("--name={name}"),
                "--accept-eula",
            ]);
            if !operator.is_empty() {
                args.push(format!("--player={operator}"));
            }
            if let Some(version) = version {
                args.push(format!("--version={version}"));
            }
            args
        },
        Request::Manage { dir, action, .. } => {
            let action = match action {
                ServerAction::Start => "start",
                ServerAction::Stop => "stop",
                ServerAction::Restart => "restart",
                ServerAction::Backup => "backup",
            };
            owned(&["servers", "run", folder(dir)?, "--", action])
        },
        Request::ServerCommand { dir, command } => {
            let command = command.trim().trim_start_matches(['/', '-']);
            if command.is_empty() {
                return Err("Enter a command.".into());
            }
            owned(&["servers", "run", folder(dir)?, "--", "cmd", command])
        },
        Request::ServerHelp { dir, about } => owned(&[
            "servers",
            "run",
            folder(dir)?,
            "--",
            "cmd",
            format!("help {about}").trim(),
        ]),
        Request::ServerSettings(dir) => owned(&["servers", "run", folder(dir)?, "--", "config", "--json"]),
        Request::SetServerSettings { dir, settings } => {
            let mut args = owned(&["servers", "run", folder(dir)?, "--", "config", "set"]);
            args.extend(settings.iter().map(|setting| format!("{}={}", setting.key, setting.value)));
            args
        },
        Request::ForgetServer(dir) => owned(&["servers", "forget", folder(dir)?]),
        Request::Panel(dir) => owned(&["servers", "run", folder(dir)?, "--", "panel"]),
        Request::Installed(instance) => owned(&["--json", "mods", "list", &format!("--instance={instance}")]),
        Request::RemoveContent { instance, project } => {
            owned(&["mods", "remove", &format!("--instance={instance}"), "--", project])
        },
        Request::SetModEnabled {
            instance,
            project,
            enabled,
        } => {
            let switch = if *enabled { "enable" } else { "disable" };
            owned(&["mods", switch, &format!("--instance={instance}"), "--", project])
        },
        Request::Review {
            instance,
            kind,
            project,
        } => owned(&[
            "--json",
            "mods",
            "search",
            "--source",
            "horizon",
            "--kind",
            kind_arg(*kind),
            &format!("--instance={instance}"),
            "--",
            project,
        ]),
        Request::Install { instance, project, .. } => owned(&[
            "mods",
            "install",
            "--source",
            "horizon",
            &format!("--instance={instance}"),
            "--",
            project,
        ]),
        Request::Registry => Vec::new(),
    })
}

fn folder(dir: &Path) -> Result<&str, String> {
    dir.to_str()
        .filter(|_| dir.is_absolute())
        .ok_or_else(|| "Invalid Horizon server directory".into())
}

/// The settings there's a use for changing here, as `section.key`. The others are lists, or for the
/// programs that work with the server.
fn server_settings(settings: serde_json::Map<String, serde_json::Value>) -> Vec<ServerProperty> {
    const SHOWN: [&str; 5] = ["server", "world", "engine", "backups", "updates"];
    let mut found = Vec::new();
    for section in SHOWN {
        let Some(serde_json::Value::Object(values)) = settings.get(section) else {
            continue;
        };
        for (key, value) in values {
            let value = match value {
                serde_json::Value::String(text) => text.clone(),
                serde_json::Value::Bool(_) | serde_json::Value::Number(_) => value.to_string(),
                _ => continue,
            };
            found.push(ServerProperty {
                key: format!("{section}.{key}").into(),
                value: value.into(),
            });
        }
    }
    found
}

fn panel_link(said: &str) -> Option<Arc<str>> {
    let link = said
        .split_whitespace()
        .find(|word| word.starts_with("http://") || word.starts_with("https://"))?;
    url::Url::parse(link).ok().map(|url| url.as_str().into())
}

fn instances(output: &[u8]) -> Result<Vec<Instance>, String> {
    let mut list: Vec<Instance> = parse(output)?;
    list.retain(|i| i.java.is_none() && !i.id.is_empty());
    Ok(list)
}

#[derive(Deserialize)]
struct Versions {
    installed: Vec<String>,
}

async fn versions(horizon: &Horizon, arguments: &[String]) -> Option<Vec<String>> {
    let output = horizon.query(arguments).await.ok()?;
    Some(parse::<Versions>(&output).ok()?.installed)
}

/// Runs one request. The modal action always ends up finished, with the error if there is one, so
/// whatever shows its progress closes.
pub async fn run(
    chosen: Option<std::path::PathBuf>,
    request: Request,
    context: Context,
    modal_action: ModalAction,
) -> Result<Response, String> {
    let result = respond(chosen, request, context, &modal_action).await;
    match result {
        Err(_) if modal_action.has_requested_cancel() => {
            modal_action.set_finished();
            Ok(Response::Done)
        },
        Err(error) => {
            // One that comes after the game started has its own notification
            if modal_action.get_finished_at().is_none() {
                modal_action.set_finished_with_error(error.as_str().into());
            }
            Err(error)
        },
        Ok(response) => {
            modal_action.set_finished();
            Ok(response)
        },
    }
}

#[derive(Deserialize)]
struct Created {
    id: String,
    #[serde(default)]
    home: std::path::PathBuf,
}

#[derive(Deserialize)]
struct CreatedServer {
    dir: std::path::PathBuf,
}

/// It's been made whether or not the launcher says what it's called.
async fn created(horizon: &Horizon, output: &[u8]) -> Response {
    let Ok(Created { id, mut home }) = parse(output) else {
        return Response::Done;
    };
    if id.is_empty() {
        return Response::Done;
    }
    // Older launchers only return the new ID. Never store settings under an empty path.
    if home.as_os_str().is_empty() {
        let Some(instance) = horizon
            .query(&["--json", "instance", "list"])
            .await
            .ok()
            .and_then(|list| instances(&list).ok())
            .and_then(|list| list.into_iter().find(|item| item.id == id && !item.home.as_os_str().is_empty()))
        else {
            return Response::Done;
        };
        home = instance.home;
    }
    Response::Created { id, home }
}

/// An unfinished edit in launch settings must never prevent stopping or backing up a server.
fn launch_environment(request: &Request) -> Result<Vec<(String, String)>, String> {
    match request {
        Request::Manage {
            dir,
            action: ServerAction::Start | ServerAction::Restart,
            arguments,
            environment,
        } => {
            // Horizon handles first-time setup. If consent was withdrawn, don't stop a live
            // server for a restart that cannot succeed.
            if dir.join("eula.txt").exists() && !crate::server::eula_accepted(dir) {
                return Err("Accept the Minecraft EULA in the server settings before starting it.".into());
            }
            options::server_environment(environment, arguments)
        },
        _ => Ok(Vec::new()),
    }
}

async fn respond(
    chosen: Option<std::path::PathBuf>,
    request: Request,
    context: Context,
    modal_action: &ModalAction,
) -> Result<Response, String> {
    // The public list can be read before the launcher is installed
    if matches!(request, Request::Registry) {
        return Ok(Response::Registry(registry::get(&context.client).await?));
    }

    let env = launch_environment(&request)?;
    let horizon = Horizon {
        env,
        path: find::launcher(chosen)?,
        java_home: context.java_home.clone(),
        action: modal_action.clone(),
    };
    let arguments = args(&request)?;
    match &request {
        Request::OpenLauncher => horizon.open()?,
        Request::SignIn(account) => horizon.ready_account(*account).await?,
        Request::DeleteInstance { id, home } => {
            // A menu can outlive a refresh or an installation switch. IDs are local to a launcher.
            let current = instances(&horizon.query(&["--json", "instance", "list"]).await?)?;
            if !current.iter().any(|i| i.id == *id && i.home == *home && i.can_delete()) {
                return Err("This instance is protected or has changed. Check the instance list and try again.".into());
            }
            horizon.query(&arguments).await?;
        },
        Request::CreateInstance {
            version: Some(version), ..
        } => {
            // Pin the returned ID. Horizon can change the name to make it unique.
            let made = horizon.query(&arguments).await?;
            let pin = async {
                let id = parse::<Created>(&made)?.id;
                if id.is_empty() {
                    return Err("Horizon returned no instance ID.".to_owned());
                }
                let arguments = args(&Request::SetVersion {
                    id,
                    version: version.clone(),
                })?;
                horizon.query(&arguments).await.map(drop)
            }
            .await;
            pin.map_err(|error| {
                format!(
                    "The instance was created, but couldn’t be set to {version}. \
                     Change its version from the instance menu. {error}"
                )
            })?;
            return Ok(created(&horizon, &made).await);
        },
        Request::ImportBuild { .. } => {
            #[derive(Deserialize)]
            struct Imported {
                imported: String,
            }
            let imported = parse::<Imported>(&horizon.query(&arguments).await?)?;
            return Ok(Response::Imported(imported.imported));
        },
        Request::CreateInstance { version: None, .. } | Request::CopyInstance { .. } => {
            return Ok(created(&horizon, &horizon.query(&arguments).await?).await);
        },
        Request::LaunchSettings { id, home } => {
            return Ok(Response::LaunchSettings(horizon.launch_settings(id, home).await?));
        },
        Request::SaveLaunchSettings {
            id,
            home,
            previous,
            environment,
            options,
            hooks,
        } => {
            let saved = horizon.save_launch_settings(id, home, previous, environment, options, hooks).await?;
            return Ok(Response::LaunchSettings(saved));
        },
        Request::Play {
            instance,
            home,
            options,
            account,
            ..
        } => {
            let guard = options.sandbox.then_some((instance.as_str(), home.as_path(), options.no_network));
            horizon.play(&arguments, *account, &context, guard).await?;
        },
        Request::Instances => {
            return Ok(Response::Instances {
                entries: instances(&horizon.query(&arguments).await?)?,
                skyline: skyline::is_skyline(&horizon.path),
            });
        },
        Request::Versions => return Ok(Response::Versions(versions(&horizon, &arguments).await)),
        Request::Servers => {
            let mut servers: Vec<bridge::horizon::Server> = parse(&horizon.query(&arguments).await?)?;
            if skyline::is_skyline(&horizon.path)
                && let Some(version) = skyline::server_version()
            {
                for server in &mut servers {
                    server.version.get_or_insert_with(|| version.clone());
                }
            }
            return Ok(Response::Servers(servers));
        },
        Request::Installed(_) => {
            let mut list: Vec<Installed> = parse(&horizon.query(&arguments).await?)?;
            list.retain(|installed| installed.source == "horizon");
            return Ok(Response::Installed(list));
        },
        Request::Review { project, .. } => {
            let hits: Vec<Review> = parse(&horizon.query(&arguments).await?)?;
            return hits
                .into_iter()
                .find(|hit| hit.id == *project)
                .map(Response::Review)
                .ok_or_else(|| "Horizon doesn’t offer this for the chosen instance.".into());
        },
        Request::ServerHelp { .. } => {
            let said = horizon.query(&arguments).await?;
            let said = String::from_utf8_lossy(&said);
            let usages = said.lines().filter(|line| line.starts_with('/')).map(str::to_owned);
            return Ok(Response::ServerHelp(usages.collect()));
        },
        Request::ServerSettings(_) => {
            return Ok(Response::ServerSettings(server_settings(parse(&horizon.query(&arguments).await?)?)));
        },
        Request::Panel(_) => {
            let said = horizon.query(&arguments).await?;
            return panel_link(&String::from_utf8_lossy(&said))
                .map(Response::Link)
                .ok_or_else(|| "The server didn’t give a link to its panel. Try again once it’s running.".into());
        },
        Request::CreateServer { .. } => {
            let said = horizon.with_setup("Creating the server", &arguments).await?;
            // The progress stream combines stdout and stderr. Read the JSON object
            // even if the launcher also printed notes before or after it.
            let answer = said.rmatch_indices('{').find_map(|(start, _)| {
                serde_json::Deserializer::from_str(&said[start..])
                    .into_iter::<CreatedServer>()
                    .next()?
                    .ok()
                    .filter(|server| !server.dir.as_os_str().is_empty())
            });
            return Ok(match answer {
                Some(CreatedServer { dir }) => Response::Created {
                    id: dir.to_string_lossy().into_owned(),
                    home: dir,
                },
                None => Response::Done,
            });
        },
        Request::Manage { action, .. } => {
            let title = match action {
                ServerAction::Start => "Starting the server",
                ServerAction::Stop => "Stopping the server",
                ServerAction::Restart => "Restarting the server",
                ServerAction::Backup => "Backing up the server",
            };
            // A restart keeps the environment the server was started with
            if *action == ServerAction::Restart && !horizon.env.is_empty() {
                let stop = ["servers", "run", &arguments[2], "--", "stop"];
                horizon.with_setup("Stopping the server", &stop).await?;
                let start = ["servers", "run", &arguments[2], "--", "start"];
                horizon.with_setup("Starting the server", &start).await?;
                return Ok(Response::Done);
            }
            horizon.with_setup(title, &arguments).await?;
        },
        Request::Install { instance, native, .. } => {
            let said = horizon.with_setup("Downloading from the Horizon registry", &arguments).await?;
            if said.contains("Native mods left off") {
                return Ok(Response::NativeModsOff);
            }
            if *native {
                let instance = format!("--instance={instance}");
                let build = ["native-build", &instance, "--trust-native-code"];
                horizon.with_setup("Building the mod into the game", &build).await?;
            }
        },
        _ => _ = horizon.query(&arguments).await?,
    }
    Ok(Response::Done)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launcher_window_needs_no_cli_flags_or_profile() {
        assert!(args(&Request::OpenLauncher).unwrap().is_empty());
    }

    #[test]
    fn play_names_the_instance_and_the_account_pandora_shows() {
        let play = |account| Request::Play {
            instance: "my-world".into(),
            home: "world".into(),
            options: Default::default(),
            account,
            quick_play: None,
        };
        assert_eq!(args(&play(None)).unwrap(), ["play", "--instance=my-world"]);
        assert_eq!(
            args(&play(Some(uuid::Uuid::from_u128(1)))).unwrap(),
            [
                "play",
                "--instance=my-world",
                "--account=00000000-0000-0000-0000-000000000001"
            ]
        );
    }

    #[test]
    fn quick_play_keeps_the_target_in_one_argument() {
        let play = |target| {
            args(&Request::Play {
                instance: "my-world".into(),
                home: "world".into(),
                options: Default::default(),
                account: None,
                quick_play: Some(target),
            })
        };
        assert_eq!(
            play(QuickPlayLaunch::Singleplayer("New World".into())).unwrap(),
            ["play", "--instance=my-world", "--world=New World"]
        );
        assert_eq!(
            play(QuickPlayLaunch::Multiplayer("example.org:25565".into())).unwrap(),
            ["play", "--instance=my-world", "--server=example.org:25565"]
        );
        assert!(play(QuickPlayLaunch::Realms("123".into())).is_err());
    }

    #[test]
    fn only_native_instances_are_install_targets() {
        let list = instances(
            br#"[{"id":"horizon","name":"Default","home":"game","java":null,"played_secs":90,"last_played_ms":5},
            {"id":"java","name":"Java","home":"other","java":{"minecraft":"26.3"}}]"#,
        )
        .unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, "horizon");
        assert_eq!((list[0].played_secs, list[0].last_played_ms), (90, Some(5)));
        assert!(instances(b"{}").is_err());
    }

    #[test]
    fn launch_errors_do_not_block_stop_or_backup() {
        let request = |action| Request::Manage {
            dir: std::env::temp_dir().join(uuid::Uuid::new_v4().to_string()),
            action,
            arguments: "unfinished '".into(),
            environment: "INVALID".into(),
        };
        for action in [ServerAction::Start, ServerAction::Restart] {
            assert!(launch_environment(&request(action)).is_err());
        }
        for action in [ServerAction::Stop, ServerAction::Backup] {
            assert!(launch_environment(&request(action)).unwrap().is_empty());
        }
    }

    #[test]
    fn a_declined_eula_prevents_restarting_but_allows_stopping() {
        let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir(&dir).unwrap();
        let request = |action| Request::Manage {
            dir: dir.clone(),
            action,
            arguments: "--name 'two words'".into(),
            environment: String::new(),
        };
        crate::server::set_eula(&dir, false).unwrap();
        assert!(launch_environment(&request(ServerAction::Restart)).is_err());
        assert!(launch_environment(&request(ServerAction::Start)).is_err());
        assert!(launch_environment(&request(ServerAction::Stop)).is_ok());
        crate::server::set_eula(&dir, true).unwrap();
        assert_eq!(
            launch_environment(&request(ServerAction::Start)).unwrap(),
            vec![("HORIZON_SERVER_ARGS".into(), "--name\ntwo words".into())]
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn server_config_keeps_scalars_and_preserves_spaces_in_values() {
        let settings = server_settings(
            serde_json::from_value(serde_json::json!({
                "server": {"motd":"A private world","port":25565,"players":["one"]},
                "engine": {"restart_on_crash":false},
                "internal": {"state":"hidden"}
            }))
            .unwrap(),
        );
        assert_eq!(settings.len(), 3);
        let args = args(&Request::SetServerSettings {
            dir: std::env::temp_dir(),
            settings,
        })
        .unwrap();
        assert!(args.iter().any(|s| s == "server.motd=A private world"));
        assert!(args.iter().any(|s| s == "server.port=25565"));
        assert!(args.iter().any(|s| s == "engine.restart_on_crash=false"));
    }

    #[test]
    fn server_commands_target_the_directory_as_one_argument() {
        let dir = std::env::temp_dir().join("Same name");
        let backup = args(&Request::Manage {
            dir: dir.clone(),
            action: ServerAction::Backup,
            arguments: String::new(),
            environment: String::new(),
        });
        assert_eq!(backup.unwrap(), ["servers", "run", dir.to_str().unwrap(), "--", "backup"]);
        assert_eq!(
            args(&Request::ForgetServer(dir.clone())).unwrap(),
            ["servers", "forget", dir.to_str().unwrap()]
        );
        assert!(args(&Request::ForgetServer("--everything".into())).is_err());
    }

    #[test]
    fn finds_the_panels_link_in_what_the_server_says() {
        assert_eq!(
            panel_link("Open this once:\n  http://127.0.0.1:8130/login?code=abc\nIt works for 5 minutes.").as_deref(),
            Some("http://127.0.0.1:8130/login?code=abc")
        );
        assert_eq!(panel_link("The server isn't running"), None);
    }

    #[test]
    fn requires_eula_and_keeps_online_whitelist_defaults() {
        let create = |accept_eula| Request::CreateServer {
            name: "--offline".into(),
            operator: "Player".into(),
            accept_eula,
            version: None,
        };
        assert!(args(&create(false)).is_err());
        assert_eq!(
            args(&create(true)).unwrap(),
            [
                "--json",
                "servers",
                "create",
                "--name=--offline",
                "--accept-eula",
                "--player=Player"
            ]
        );
    }

    #[test]
    fn names_and_ids_stay_out_of_flags() {
        assert_eq!(
            args(&Request::RenameInstance {
                id: "my-world".into(),
                name: "--help".into()
            })
            .unwrap(),
            ["instance", "rename", "--", "my-world", "--help"]
        );
        assert_eq!(
            args(&Request::DeleteInstance {
                id: "my-world".into(),
                home: "instances/my-world".into()
            })
            .unwrap(),
            ["instance", "delete", "--", "my-world"]
        );
        let install = args(&Request::Install {
            instance: "my-world".into(),
            project: "--go-back".into(),
            native: false,
        })
        .unwrap();
        assert_eq!(install[install.len() - 3..], ["--instance=my-world", "--", "--go-back"]);
        let review = args(&Request::Review {
            instance: "my-world".into(),
            kind: Kind::Shader,
            project: "--everything".into(),
        })
        .unwrap();
        assert_eq!(review[5..], ["--kind", "shader", "--instance=my-world", "--", "--everything"]);
    }
}
