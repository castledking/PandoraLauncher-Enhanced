//! Drives the real server flow end to end without the GUI: create a server, start it, talk to its
//! console, edit server.properties, then stop it. Downloads a real server jar and Java runtime, so
//! it is an example rather than a test.
//!
//! cargo run -p backend --example server_smoke -- [paper|purpur|vanilla|fabric|babric|poseidon|poseidonv2|uberbukkit|pumpkin] [minecraft version] [whitelist]
//!
//! With `whitelist` at the end the server is created with its whitelist on, and off otherwise.
//!
//! `custom [minecraft version]` instead creates a Paper server that runs a jar the user supplied
//! (the vanilla jar, fetched from Mojang), and checks that jar is what starts.
//!
//! `switch` lists the versions each platform offers, then moves a Paper 1.20.1 server to Purpur,
//! then to Fabric 1.21.1, checks a version the platform lacks is refused without changing
//! anything, and starts the result.

use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use bridge::{
    instance::{InstanceID, InstanceStatus},
    message::{MessageToBackend, MessageToFrontend},
    modal_action::ModalAction,
    quit::QuitCoordinator,
};
use schema::{
    backend_config::{ServerDefaultPlayer, ServerDefaults},
    server::{ServerPlatform, ServerProperty, version_order},
    server_list::{ServerListFile, ServerListFormat},
};

#[derive(Default)]
struct Seen {
    server_id: Option<InstanceID>,
    ids_by_name: std::collections::HashMap<String, InstanceID>,
    status: Option<InstanceStatus>,
    configuration: Option<schema::instance::InstanceConfiguration>,
    errors: Vec<String>,
}

fn main() {
    let mut args = std::env::args().skip(1);
    let first = args.next();
    let sync_mode = first.as_deref() == Some("sync");
    let custom_mode = first.as_deref() == Some("custom");
    let switch_mode = first.as_deref() == Some("switch");
    let platform = if sync_mode {
        ServerPlatform::Fabric
    } else if custom_mode {
        ServerPlatform::Paper
    } else {
        first.and_then(|name| ServerPlatform::from_name(&name)).unwrap_or(ServerPlatform::Paper)
    };
    let version = args.next().unwrap_or_else(|| if platform.uses_java() { "1.21.1" } else { "26.4" }.into());
    let enable_whitelist = args.next().as_deref() == Some("whitelist");
    // What each version calls its lists, and whether it knows players by UUID yet
    let list_name = |file: ServerListFile| file.for_version(&version).map(|(name, _)| name);
    let has_uuids = ServerListFormat::of_version(&version) == ServerListFormat::Json;

    // Sync mode never starts a server, so it gets its own folder and can run alongside the others
    let launcher_dir = if !platform.uses_java() {
        std::env::temp_dir().join(format!("pandora-pumpkin-smoke-{}", uuid::Uuid::new_v4()))
    } else {
        std::env::temp_dir().join(if sync_mode {
            "pandora_server_smoke_sync"
        } else if switch_mode {
            "pandora_server_smoke_switch"
        } else if custom_mode {
            "pandora_server_smoke_custom"
        } else {
            "pandora_server_smoke"
        })
    };
    _ = std::fs::create_dir_all(&launcher_dir);
    println!("launcher dir: {}", launcher_dir.display());

    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    let helper = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();

    let (backend_recv, backend_handle, mut frontend_recv, frontend_handle) = bridge::handle::create_pair();
    let quit = QuitCoordinator::new(Box::new(|| {}));

    backend::start(
        runtime,
        launcher_dir.clone().into(),
        frontend_handle,
        backend_handle.clone(),
        backend_recv,
        quit,
    );

    let name = if sync_mode {
        format!("smoke-generated-{version}")
    } else if switch_mode {
        "smoke-switch".to_string()
    } else if custom_mode {
        format!("smoke-custom-{version}")
    } else {
        format!("smoke-{}-{}", platform.pretty_name().to_lowercase(), version)
    };
    let seen = Arc::new(Mutex::new(Seen::default()));

    // The backend talks to the frontend over a bounded channel in debug builds, so it has to be
    // drained or the backend stalls
    {
        let seen = seen.clone();
        let name = name.clone();
        helper.spawn(async move {
            while let Some(message) = frontend_recv.recv().await {
                match message {
                    MessageToFrontend::InstanceAdded { id, name: added, .. } => {
                        let mut seen = seen.lock().unwrap();
                        seen.ids_by_name.insert(added.to_string(), id);
                        if added.as_str() == name {
                            seen.server_id = Some(id);
                        }
                    },
                    MessageToFrontend::InstanceModified {
                        id,
                        status,
                        configuration,
                        ..
                    } => {
                        let mut seen = seen.lock().unwrap();
                        if seen.server_id == Some(id) {
                            seen.configuration = Some(configuration);
                            if seen.status != Some(status) {
                                println!("  status -> {status:?}");
                            }
                            seen.status = Some(status);
                        }
                    },
                    MessageToFrontend::AddNotification {
                        notification_type,
                        message,
                    } => {
                        println!("  notification ({notification_type:?}): {message}");
                        if format!("{notification_type:?}").contains("Error") {
                            seen.lock().unwrap().errors.push(message.to_string());
                        }
                    },
                    _ => {},
                }
            }
        });
    }

    let step = |label: &str| println!("\n== {label}");
    let wait_for = |what: &str, timeout: Duration, mut done: Box<dyn FnMut() -> bool>| {
        let start = Instant::now();
        while !done() {
            if start.elapsed() > timeout {
                panic!("timed out waiting for {what}");
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        println!("  ok: {what} ({:.1}s)", start.elapsed().as_secs_f32());
    };
    let wait_modal = |what: &str, modal: &ModalAction, timeout: Duration| {
        let start = Instant::now();
        while modal.get_finished_at().is_none() {
            if start.elapsed() > timeout {
                panic!("timed out waiting for {what}");
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        if let Some(error) = modal.get_error_message() {
            panic!("{what} failed: {error}");
        }
        println!("  ok: {what} ({:.1}s)", start.elapsed().as_secs_f32());
    };

    if switch_mode {
        run_switch_scenario(&backend_handle, &seen, &launcher_dir, &name, &helper);
        println!("\nALL OK");
        std::process::exit(0);
    }

    if sync_mode {
        run_sync_scenario(&backend_handle, &seen, &launcher_dir, &name, &version, &helper);
        println!("\nALL OK");
        std::process::exit(0);
    }

    // Fetched before the server exists, the way a user would have a jar of their own
    let custom_jar = custom_mode.then(|| {
        let jar = launcher_dir.join("custom-input").join("my-own-server.jar");
        if !jar.is_file() {
            step(&format!("fetch the vanilla {version} jar to use as a custom jar"));
            helper.block_on(download_vanilla_server(&version, &jar));
        }
        jar
    });
    if custom_mode {
        let bad = launcher_dir.join("custom-input").join("not-a-jar.txt");
        std::fs::write(&bad, "hello").unwrap();
        step("refuse a custom jar that isn't a jar");
        let modal = ModalAction::default();
        backend_handle.send(MessageToBackend::CreateServerInstance {
            name: "smoke-custom-rejected".into(),
            version: version.as_str().into(),
            platform,
            eula_accepted: true,
            group: None,
            generate_from: None,
            custom_jar: Some(bad),
            modal_action: modal.clone(),
        });
        wait_for("create refused", Duration::from_secs(10), {
            let modal = modal.clone();
            Box::new(move || modal.get_finished_at().is_some())
        });
        let error = modal.get_error_message().expect("a non-jar should be refused");
        assert!(error.contains("isn't a .jar"), "unexpected error: {error}");
        assert!(!launcher_dir.join("servers").join("smoke-custom-rejected").exists());
        println!("  ok: refused with \"{error}\" and nothing was created");
    }

    // A typed name Mojang knows, and an account from the switcher that is opped but not
    // whitelisted, with the whitelist set to off
    const NOTCH_UUID: &str = "069a79f4-44e9-4726-a5be-fca90e38aaf5";
    let account_uuid = uuid::Uuid::from_u128(0x5a0c_e5e1_0000_4000_8000_0000_0000_0001);
    step("set the players and whitelist setting new servers start with");
    backend_handle.send(MessageToBackend::SetServerDefaults {
        defaults: ServerDefaults {
            players: vec![
                ServerDefaultPlayer::new("Notch".into(), None),
                ServerDefaultPlayer {
                    name: "SmokeAccount".into(),
                    uuid: Some(account_uuid),
                    operator: true,
                    whitelisted: false,
                },
            ],
            enable_whitelist,
        },
    });

    step(&format!("create {} {} server '{}'", platform.pretty_name(), version, name));
    let modal = ModalAction::default();
    backend_handle.send(MessageToBackend::CreateServerInstance {
        name: name.as_str().into(),
        version: version.as_str().into(),
        platform,
        eula_accepted: true,
        group: None,
        generate_from: None,
        custom_jar: custom_jar.clone(),
        modal_action: modal.clone(),
    });
    wait_modal("create", &modal, Duration::from_secs(30));
    wait_for("instance added", Duration::from_secs(10), {
        let seen = seen.clone();
        Box::new(move || seen.lock().unwrap().server_id.is_some())
    });
    let id = seen.lock().unwrap().server_id.unwrap();

    if platform == ServerPlatform::Pumpkin {
        run_pumpkin_scenario(&backend_handle, &helper, id, &launcher_dir, &name, &version);
        println!("ALL OK");
        return;
    }

    let server_dir: PathBuf = launcher_dir.join("servers").join(&name).join(".minecraft");
    assert_eq!(server_dir.join("eula.txt").is_file(), !schema::server::is_before_release(&version));

    let read = |file: &str| std::fs::read_to_string(server_dir.join(file)).unwrap_or_default();
    let ops_name = list_name(ServerListFile::Operators).unwrap();
    let has_operators = |ops: &str| {
        if has_uuids {
            ops.contains(NOTCH_UUID) && ops.contains(&account_uuid.to_string())
        } else {
            let ops = ops.to_lowercase();
            ops.lines().any(|line| line == "notch") && ops.lines().any(|line| line == "smokeaccount")
        }
    };
    let ops = read(ops_name);
    assert!(has_operators(&ops), "{ops_name}: {ops}");
    if let Some(whitelist_name) = list_name(ServerListFile::Whitelist) {
        let whitelist = read(whitelist_name);
        let notch = if has_uuids { NOTCH_UUID } else { "Notch" };
        assert!(whitelist.contains(notch), "{whitelist_name}: {whitelist}");
        assert!(!whitelist.contains("SmokeAccount"), "SmokeAccount isn't to be whitelisted: {whitelist}");
    }
    let whitelist_property = format!("white-list={enable_whitelist}");
    assert!(
        read("server.properties").contains(&whitelist_property),
        "server.properties should have {whitelist_property}"
    );
    println!("  ok: default players opped and whitelisted, {whitelist_property}");

    if custom_mode {
        assert!(
            server_dir.join("my-own-server.jar").is_file(),
            "the custom jar should be copied into the server"
        );
        let info = std::fs::read_to_string(launcher_dir.join("servers").join(&name).join("info_v1.json")).unwrap();
        assert!(info.contains("\"file\":\"my-own-server.jar\""), "custom jar not recorded: {info}");
        println!("  ok: custom jar copied into the server and recorded");
    }

    // Picks a port nothing is using, then holds it so the first start is guaranteed to clash
    let blocker = std::net::TcpListener::bind("0.0.0.0:0").expect("free port");
    let port = blocker.local_addr().unwrap().port();
    println!("  using port {port}");

    step("set server-port before the first start");
    backend_handle.send(MessageToBackend::SetServerProperties {
        id,
        properties: vec![
            ServerProperty {
                key: "server-port".into(),
                value: port.to_string().into(),
            },
            ServerProperty {
                key: "server-ip".into(),
                value: "127.0.0.1".into(),
            },
        ]
        .into(),
    });
    wait_for("server.properties seeded", Duration::from_secs(10), {
        let path = server_dir.join("server.properties");
        Box::new(move || {
            std::fs::read_to_string(&path)
                .map(|text| text.contains(&format!("server-port={port}")))
                .unwrap_or(false)
        })
    });

    step("start while the port is taken (downloads server jar and Java on first run)");
    let modal = ModalAction::default();
    backend_handle.send(MessageToBackend::StartServer {
        id,
        modal_action: modal.clone(),
    });
    wait_modal("start", &modal, Duration::from_secs(900));
    wait_for("port clash reported to the user", Duration::from_secs(300), {
        let seen = seen.clone();
        Box::new(move || seen.lock().unwrap().errors.iter().any(|error| error.contains("already in use")))
    });
    wait_for("server exited after the clash", Duration::from_secs(120), {
        let seen = seen.clone();
        Box::new(move || seen.lock().unwrap().status == Some(InstanceStatus::NotRunning))
    });
    seen.lock().unwrap().errors.clear();
    drop(blocker);

    step("start again with the port free");
    let modal = ModalAction::default();
    backend_handle.send(MessageToBackend::StartServer {
        id,
        modal_action: modal.clone(),
    });
    wait_modal("start", &modal, Duration::from_secs(300));

    step("attach console and wait for the server to finish starting");
    let (send, recv) = tokio::sync::oneshot::channel();
    backend_handle.send(MessageToBackend::SubscribeServerConsole { id, channel: send });
    let (history, mut live) = helper.block_on(recv).expect("console subscription");
    println!("  scrollback lines at attach: {}", history.len());

    let lines = Arc::new(Mutex::new(Vec::<String>::new()));
    for message in history {
        lines.lock().unwrap().extend(message.text.iter().map(|line| line.to_string()));
    }
    let console_closed = Arc::new(Mutex::new(false));
    {
        let lines = lines.clone();
        let console_closed = console_closed.clone();
        helper.spawn(async move {
            while let Some(message) = live.recv().await {
                for line in message.text.iter() {
                    lines.lock().unwrap().push(line.to_string());
                }
            }
            *console_closed.lock().unwrap() = true;
        });
    }
    let console_contains = |needle: &'static str| {
        let lines = lines.clone();
        Box::new(move || lines.lock().unwrap().iter().any(|line| line.contains(needle))) as Box<dyn FnMut() -> bool>
    };
    wait_for("'Done' in console", Duration::from_secs(600), console_contains("For help, type"));
    assert_eq!(
        seen.lock()
            .unwrap()
            .configuration
            .as_ref()
            .map(|configuration| configuration.minecraft_version.to_string()),
        Some(version.clone()),
        "the server should still be on the version it was created with"
    );

    // The server rewrites server.properties as it starts, and newer versions default the
    // whitelist to on, so this shows the value written at creation is the one it kept
    let properties = std::fs::read_to_string(server_dir.join("server.properties")).unwrap();
    assert!(properties.contains(&whitelist_property), "the server changed whether the whitelist is on");
    println!("  ok: still {whitelist_property} once the server has started");

    step("send a command");
    backend_handle.send(MessageToBackend::SendServerCommand {
        id,
        command: "list".into(),
    });
    wait_for("command echoed", Duration::from_secs(10), console_contains("> list"));
    let list_answer = if version_order(&version) < (1, 3, 0) {
        "Connected players"
    } else {
        "players online"
    };
    wait_for("server answered 'list'", Duration::from_secs(20), console_contains(list_answer));
    for command in [
        schema::server::set_day_command(&version),
        schema::server::clear_weather_command(&version),
    ] {
        if let Some(command) = command {
            backend_handle.send(MessageToBackend::SendServerCommand {
                id,
                command: command.into(),
            });
        }
    }

    step("read and edit server.properties");
    let (send, recv) = tokio::sync::oneshot::channel();
    backend_handle.send(MessageToBackend::GetServerProperties { id, channel: send });
    let mut properties: Vec<ServerProperty> = helper.block_on(recv).unwrap();
    println!("  {} properties", properties.len());
    assert!(properties.iter().any(|property| &*property.key == "max-players"));
    let (key, value) = if schema::server::is_before_release(&version) {
        ("max-players", "17")
    } else {
        ("motd", "Pandora smoke test")
    };
    properties.iter_mut().find(|property| &*property.key == key).unwrap().value = value.into();
    backend_handle.send(MessageToBackend::SetServerProperties {
        id,
        properties: properties.into(),
    });
    wait_for("property written to disk", Duration::from_secs(10), {
        let path = server_dir.join("server.properties");
        Box::new(move || {
            std::fs::read_to_string(&path)
                .map(|text| text.contains(&format!("{key}={value}")))
                .unwrap_or(false)
        })
    });

    step("whitelist a player and ban an address while running, then undo both");
    // A running server is asked over its console and saves the list in its own time. The
    // answer has to wait for that, or a page reloading on it still finds the list as it was.
    let listed = |file: ServerListFile, name: &str| {
        let (send, recv) = tokio::sync::oneshot::channel();
        backend_handle.send(MessageToBackend::GetServerList {
            id,
            file,
            channel: send,
        });
        let entries = helper.block_on(recv).unwrap();
        entries.iter().any(|entry| entry.name().eq_ignore_ascii_case(name))
    };
    for (file, name) in [
        (ServerListFile::Whitelist, "jeb_"),
        (ServerListFile::BannedIps, "10.0.0.1"),
    ] {
        let Some(what) = list_name(file) else {
            continue;
        };
        assert!(!listed(file, name), "{what} should start out without {name}");

        let start = Instant::now();
        let (send, recv) = tokio::sync::oneshot::channel();
        backend_handle.send(MessageToBackend::AddServerListEntries {
            id,
            file,
            names: Arc::from([Arc::from(name)]),
            reason: None,
            channel: send,
        });
        let outcome = helper.block_on(recv).unwrap();
        assert!(outcome.via_console, "a running server should be asked over its console");
        // The server looks the player up with Mojang itself, and when Mojang answers it with an
        // error page there is nothing to whitelist. That's Mojang, not the launcher.
        let log = std::fs::read_to_string(server_dir.join("logs").join("latest.log")).unwrap_or_default();
        if !listed(file, name) && log.contains(&format!("Couldn't find profile with name: {name}")) {
            println!("  skipped: the server couldn't look {name} up with Mojang");
            continue;
        }
        assert!(listed(file, name), "{what} should have {name} by the time the add is answered");
        println!("  ok: {name} added, and in {what} when answered ({:.1}s)", start.elapsed().as_secs_f32());

        let start = Instant::now();
        let (send, recv) = tokio::sync::oneshot::channel();
        backend_handle.send(MessageToBackend::RemoveServerListEntry {
            id,
            file,
            name: name.into(),
            uuid: None,
            channel: send,
        });
        helper.block_on(recv).unwrap();
        assert!(
            !listed(file, name),
            "{name} should be gone from {what} by the time the removal is answered"
        );
        println!(
            "  ok: {name} removed, and gone from {what} when answered ({:.1}s)",
            start.elapsed().as_secs_f32()
        );
    }
    assert!(
        !lines.lock().unwrap().iter().any(|line| {
            line.contains("Unknown or incomplete command")
                || line.contains("nknown command")
                || line.contains("Unknown console command")
                || line.contains("Unable to convert time value")
        }),
        "the server should have understood every command it was sent"
    );

    if custom_mode {
        assert!(
            lines
                .lock()
                .unwrap()
                .iter()
                .any(|line| line.contains(&format!("Starting minecraft server version {version}"))),
            "the custom jar should be what started"
        );
        let downloaded: Vec<_> = std::fs::read_dir(&server_dir)
            .unwrap()
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with("paper-"))
            .collect();
        assert!(downloaded.is_empty(), "Paper shouldn't have been downloaded: {downloaded:?}");
        println!("  ok: the custom jar ran and no Paper jar was downloaded");
    }

    step("restart with the console attached");
    // The same subscription has to carry on into the next session. It used to be left on the
    // old session's "Stopping" lines until the page was opened again.
    let before_restart = lines.lock().unwrap().len();
    let after_restart = |needle: &'static str| {
        let lines = lines.clone();
        Box::new(move || lines.lock().unwrap()[before_restart..].iter().any(|line| line.contains(needle)))
            as Box<dyn FnMut() -> bool>
    };
    let modal = ModalAction::default();
    backend_handle.send(MessageToBackend::RestartServer {
        id,
        modal_action: modal.clone(),
    });
    wait_for("old session stopping", Duration::from_secs(120), after_restart("Stopping"));
    wait_modal("restart", &modal, Duration::from_secs(300));
    wait_for(
        "next session's 'Done' on the same console",
        Duration::from_secs(600),
        after_restart("For help, type"),
    );
    assert!(!*console_closed.lock().unwrap(), "the console should stay attached through a restart");
    wait_for("status Running after restart", Duration::from_secs(30), {
        let seen = seen.clone();
        Box::new(move || seen.lock().unwrap().status == Some(InstanceStatus::Running))
    });

    if !custom_mode && !sync_mode {
        let seen = seen.lock().unwrap();
        let actual = seen.configuration.as_ref().unwrap().server.as_ref().unwrap().platform;
        assert_eq!(actual, platform, "server software changed after restart");
    }
    step("stop");
    let before_stop = lines.lock().unwrap().len();
    backend_handle.send(MessageToBackend::StopServer { id });
    wait_for("status back to NotRunning", Duration::from_secs(120), {
        let seen = seen.clone();
        Box::new(move || seen.lock().unwrap().status == Some(InstanceStatus::NotRunning))
    });
    assert!(
        lines.lock().unwrap()[before_stop..]
            .iter()
            .any(|line| line.contains("Stopping the server") || line.contains("Stopping server")),
        "the server should have shut down cleanly via the stop command"
    );
    println!("  ok: clean shutdown logged");

    // Saved by the server on the way out, which drops any entry it couldn't make sense of
    let ops = std::fs::read_to_string(server_dir.join(ops_name)).unwrap();
    assert!(has_operators(&ops), "{ops_name} after stop: {ops}");
    println!("  ok: the server kept the default operators");

    if custom_mode {
        step("switch back to the platform's own jar, keeping the pick");
        backend_handle.send(MessageToBackend::SetServerCustomJarEnabled { id, enabled: false });
        wait_for("custom jar switched off", Duration::from_secs(10), {
            let info = launcher_dir.join("servers").join(&name).join("info_v1.json");
            Box::new(move || {
                std::fs::read_to_string(&info)
                    .map(|text| text.contains("\"enabled\":false") && text.contains("my-own-server.jar"))
                    .unwrap_or(false)
            })
        });
    }

    let errors = seen.lock().unwrap().errors.clone();
    assert!(errors.is_empty(), "backend reported errors: {errors:?}");

    println!("\nALL OK");
    std::process::exit(0);
}

/// Fetches Mojang's own server jar, to stand in for a jar the user supplied.
async fn download_vanilla_server(version: &str, target: &std::path::Path) {
    let manifest: serde_json::Value = reqwest::get("https://piston-meta.mojang.com/mc/game/version_manifest_v2.json")
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let url = manifest["versions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["id"] == version)
        .and_then(|entry| entry["url"].as_str())
        .expect("version in manifest")
        .to_string();
    let info: serde_json::Value = reqwest::get(url).await.unwrap().json().await.unwrap();
    let jar_url = info["downloads"]["server"]["url"].as_str().expect("server download");
    let bytes = reqwest::get(jar_url).await.unwrap().bytes().await.unwrap();
    std::fs::create_dir_all(target.parent().unwrap()).unwrap();
    std::fs::write(target, bytes).unwrap();
}

/// Moves one server across platforms and versions from its settings, the way the Server software
/// card does, and checks each switch downloads the new server and only then changes the server.
fn run_switch_scenario(
    backend_handle: &bridge::handle::BackendHandle,
    seen: &Arc<Mutex<Seen>>,
    launcher_dir: &std::path::Path,
    name: &str,
    helper: &tokio::runtime::Runtime,
) {
    let wait = |what: &str, timeout: Duration, mut done: Box<dyn FnMut() -> bool>| {
        let start = Instant::now();
        while !done() {
            if start.elapsed() > timeout {
                panic!("timed out waiting for {what}");
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        println!("  ok: {what} ({:.1}s)", start.elapsed().as_secs_f32());
    };
    let finish = |what: &str, modal: &ModalAction, timeout: Duration| -> Option<String> {
        let start = Instant::now();
        while modal.get_finished_at().is_none() {
            if start.elapsed() > timeout {
                panic!("timed out waiting for {what}");
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        println!("  {what} finished ({:.1}s)", start.elapsed().as_secs_f32());
        modal.get_error_message().map(|error| error.to_string())
    };

    println!("\n== versions each platform offers");
    for platform in [
        ServerPlatform::Vanilla,
        ServerPlatform::Paper,
        ServerPlatform::Purpur,
        ServerPlatform::Sugarcane,
        ServerPlatform::SugarcaneCanvas,
        ServerPlatform::Fabric,
        ServerPlatform::Forge,
        ServerPlatform::NeoForge,
        ServerPlatform::Poseidon,
        ServerPlatform::Babric,
    ] {
        let (send, recv) = tokio::sync::oneshot::channel();
        backend_handle.send(MessageToBackend::GetServerPlatformVersions {
            platform,
            channel: send,
        });
        let versions = helper.block_on(recv).unwrap().expect("version list");
        let has = |version: &str| versions.iter().any(|candidate| candidate.as_str() == version);
        println!(
            "  {:<8} {:>3} versions, newest {}, oldest {}",
            platform.pretty_name(),
            versions.len(),
            versions.first().map(|v| v.as_str()).unwrap_or("-"),
            versions.last().map(|v| v.as_str()).unwrap_or("-"),
        );
        assert!(versions.iter().all(|version| !version.contains("pre") && !version.contains("rc")));
        match platform {
            ServerPlatform::Vanilla => {
                assert!(has("1.8.9") && has("1.21.1") && has("b1.7.3") && has("b1.0") && !has("a1.2.6"));
            },
            ServerPlatform::Babric
            | ServerPlatform::Poseidon
            | ServerPlatform::PoseidonV2
            | ServerPlatform::UberBukkit => assert!(versions.len() == 1 && has("b1.7.3")),
            ServerPlatform::Paper => assert!(has("1.20.1") && !has("1.21.2")),
            ServerPlatform::Purpur => assert!(has("1.21.1") && !has("1.12.2")),
            ServerPlatform::Sugarcane => assert!(has("26.4.1") && has("1.21.11") && !has("1.20.1")),
            ServerPlatform::SugarcaneCanvas => assert!(has("26.4.1") && !has("1.21.11")),
            ServerPlatform::Fabric => assert!(has("1.21.1") && has("1.14") && !has("1.13.2")),
            ServerPlatform::Forge => assert!(has("1.20.1") && has("1.12.2") && has("1.6.4") && !has("1.5.2")),
            ServerPlatform::NeoForge => assert!(has("1.21.1") && has("1.20.4") && !has("1.19.2")),
            ServerPlatform::Pumpkin => unreachable!("checked in its own scenario"),
        }
    }

    println!("\n== create Paper 1.20.1 server '{name}'");
    let modal = ModalAction::default();
    backend_handle.send(MessageToBackend::CreateServerInstance {
        name: name.into(),
        version: "1.20.1".into(),
        platform: ServerPlatform::Paper,
        eula_accepted: true,
        group: None,
        generate_from: None,
        custom_jar: None,
        modal_action: modal.clone(),
    });
    assert_eq!(finish("create", &modal, Duration::from_secs(30)), None);
    wait("server added", Duration::from_secs(15), {
        let seen = seen.clone();
        Box::new(move || seen.lock().unwrap().server_id.is_some())
    });
    let id = seen.lock().unwrap().server_id.unwrap();
    let server_dir = launcher_dir.join("servers").join(name).join(".minecraft");
    let jar_starting = |prefix: &str| {
        std::fs::read_dir(&server_dir).unwrap().flatten().any(|entry| {
            let file = entry.file_name();
            let file = file.to_string_lossy();
            file.starts_with(prefix) && file.ends_with(".jar")
        })
    };

    let switch = |platform: ServerPlatform, version: &str| {
        println!("\n== switch to {} {version}", platform.pretty_name());
        let modal = ModalAction::default();
        backend_handle.send(MessageToBackend::SetServerSoftware {
            id,
            platform,
            version: version.into(),
            modal_action: modal.clone(),
        });
        finish("switch", &modal, Duration::from_secs(600))
    };
    let configuration = || seen.lock().unwrap().configuration.clone().expect("server configuration");

    assert_eq!(switch(ServerPlatform::Purpur, "1.20.1"), None);
    wait("configuration says Purpur", Duration::from_secs(10), {
        let seen = seen.clone();
        Box::new(move || {
            let seen = seen.lock().unwrap();
            let server = seen.configuration.as_ref().and_then(|configuration| configuration.server.as_ref());
            server.is_some_and(|server| server.platform == ServerPlatform::Purpur && server.build.is_some())
        })
    });
    let switched = configuration();
    assert_eq!(switched.loader, schema::loader::Loader::Paper);
    assert_eq!(switched.minecraft_version, "1.20.1");
    assert!(jar_starting("purpur-1.20.1-"), "the Purpur jar should already be downloaded");
    println!("  ok: Purpur build {} downloaded", switched.server.as_ref().unwrap().build.unwrap());

    assert_eq!(switch(ServerPlatform::Fabric, "1.21.1"), None);
    wait("configuration says Fabric 1.21.1", Duration::from_secs(10), {
        let seen = seen.clone();
        Box::new(move || {
            let seen = seen.lock().unwrap();
            seen.configuration.as_ref().is_some_and(|configuration| {
                configuration.minecraft_version == "1.21.1"
                    && configuration
                        .server
                        .as_ref()
                        .is_some_and(|server| server.platform == ServerPlatform::Fabric)
            })
        })
    });
    let switched = configuration();
    assert_eq!(switched.loader, schema::loader::Loader::Fabric);
    assert!(jar_starting("fabric-1.21.1-"), "the Fabric launcher should already be downloaded");
    println!("  ok: Fabric loader {} downloaded", switched.server.as_ref().unwrap().build.unwrap());

    let error = switch(ServerPlatform::Purpur, "1.12.2").expect("Purpur has no 1.12.2, so the switch should fail");
    println!("  refused: {error}");
    std::thread::sleep(Duration::from_millis(500));
    let unchanged = configuration();
    assert_eq!(unchanged.minecraft_version, "1.21.1");
    assert_eq!(unchanged.server.as_ref().unwrap().platform, ServerPlatform::Fabric);
    println!("  ok: the server is still Fabric 1.21.1");

    println!("\n== start the switched server");
    // The user's own servers may hold 25565
    let port = std::net::TcpListener::bind("0.0.0.0:0").unwrap().local_addr().unwrap().port();
    backend_handle.send(MessageToBackend::SetServerProperties {
        id,
        properties: vec![
            ServerProperty {
                key: "server-port".into(),
                value: port.to_string().into(),
            },
            ServerProperty {
                key: "server-ip".into(),
                value: "127.0.0.1".into(),
            },
        ]
        .into(),
    });
    wait("server-port set", Duration::from_secs(10), {
        let path = server_dir.join("server.properties");
        Box::new(move || {
            std::fs::read_to_string(&path)
                .map(|text| text.contains(&format!("server-port={port}")))
                .unwrap_or(false)
        })
    });
    let modal = ModalAction::default();
    backend_handle.send(MessageToBackend::StartServer {
        id,
        modal_action: modal.clone(),
    });
    assert_eq!(finish("start", &modal, Duration::from_secs(900)), None);
    let (send, recv) = tokio::sync::oneshot::channel();
    backend_handle.send(MessageToBackend::SubscribeServerConsole { id, channel: send });
    let (history, mut live) = helper.block_on(recv).expect("console subscription");
    let mut done = history.iter().any(|message| message.text.iter().any(|line| line.contains("Done (")));
    let start = Instant::now();
    while !done {
        assert!(start.elapsed() < Duration::from_secs(300), "the server never finished starting");
        let message =
            helper.block_on(async { tokio::time::timeout(Duration::from_secs(5), live.recv()).await.ok().flatten() });
        if let Some(message) = message {
            done = message.text.iter().any(|line| line.contains("Done ("));
            if message
                .text
                .iter()
                .any(|line| line.contains("Fabric") || line.contains("Loading Minecraft"))
            {
                println!("  console: {}", message.text.join(" | "));
            }
        }
    }
    println!("  ok: Fabric 1.21.1 came up ({:.1}s)", start.elapsed().as_secs_f32());

    backend_handle.send(MessageToBackend::StopServer { id });
    wait("server stopped", Duration::from_secs(120), {
        let seen = seen.clone();
        Box::new(move || seen.lock().unwrap().status == Some(InstanceStatus::NotRunning))
    });
}

/// Generates a Fabric server from a Fabric client instance and checks that shared mods are copied,
/// client-only and disabled mods are left behind, and the pairing is recorded.
fn run_sync_scenario(
    backend_handle: &bridge::handle::BackendHandle,
    seen: &Arc<Mutex<Seen>>,
    launcher_dir: &std::path::Path,
    server_name: &str,
    version: &str,
    helper: &tokio::runtime::Runtime,
) {
    use std::io::Write;

    let wait = |what: &str, timeout: Duration, mut done: Box<dyn FnMut() -> bool>| {
        let start = Instant::now();
        while !done() {
            if start.elapsed() > timeout {
                panic!("timed out waiting for {what}");
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        println!("  ok: {what} ({:.1}s)", start.elapsed().as_secs_f32());
    };
    let id_of = |name: &str| seen.lock().unwrap().ids_by_name.get(name).copied();

    let client_name = format!("smoke-client-{version}");
    println!("\n== create client instance '{client_name}'");
    backend_handle.send(MessageToBackend::CreateInstance {
        name: client_name.as_str().into(),
        version: version.into(),
        loader: schema::loader::Loader::Fabric,
        icon: None,
        group: None,
    });
    wait("client instance added", Duration::from_secs(15), {
        let seen = seen.clone();
        let client_name = client_name.clone();
        Box::new(move || seen.lock().unwrap().ids_by_name.contains_key(&client_name))
    });
    let client_id = id_of(&client_name).unwrap();

    let client_mods = launcher_dir.join("instances").join(&client_name).join(".minecraft").join("mods");
    std::fs::create_dir_all(&client_mods).unwrap();
    let make_jar = |file: &str, environment: &str| {
        let mut zip = zip::ZipWriter::new(std::fs::File::create(client_mods.join(file)).unwrap());
        zip.start_file("fabric.mod.json", zip::write::SimpleFileOptions::default()).unwrap();
        write!(zip, r#"{{"id":"{file}","version":"1","environment":"{environment}"}}"#).unwrap();
        zip.finish().unwrap();
    };
    make_jar("shared-mod.jar", "*");
    make_jar("client-mod.jar", "client");
    make_jar("switched-off.jar.disabled", "*");
    println!("  client mods: shared-mod.jar (both), client-mod.jar (client), switched-off.jar.disabled");

    println!("\n== generate server '{server_name}' from it");
    let modal = ModalAction::default();
    backend_handle.send(MessageToBackend::CreateServerInstance {
        name: server_name.into(),
        version: version.into(),
        platform: ServerPlatform::Fabric,
        eula_accepted: true,
        group: None,
        generate_from: Some(client_id),
        custom_jar: None,
        modal_action: modal.clone(),
    });
    wait("create and sync finished", Duration::from_secs(30), {
        let modal = modal.clone();
        Box::new(move || modal.get_finished_at().is_some())
    });
    if let Some(error) = modal.get_error_message() {
        panic!("create failed: {error}");
    }

    let server_root = launcher_dir.join("servers").join(server_name);
    let server_mods = server_root.join(".minecraft").join("mods");
    assert!(server_mods.join("shared-mod.jar").is_file(), "the shared mod should be copied");
    assert!(!server_mods.join("client-mod.jar").exists(), "the client-only mod should be left out");
    assert!(
        !server_mods.join("switched-off.jar.disabled").exists(),
        "disabled mods should be left out"
    );
    println!("  ok: shared mod copied, client-only and disabled mods left out");

    let info = std::fs::read_to_string(server_root.join("info_v1.json")).unwrap();
    assert!(
        info.contains(&format!("\"linked_instance\":\"{client_name}\"")),
        "pairing not recorded: {info}"
    );
    println!("  ok: linked_instance recorded");

    println!("\n== plan again and check the review list");
    let server_id = id_of(server_name).expect("server loaded");
    let (send, recv) = tokio::sync::oneshot::channel();
    backend_handle.send(MessageToBackend::PlanServerSync {
        server_id,
        client_id,
        channel: send,
    });
    let plan = helper.block_on(recv).unwrap().expect("plan");
    for entry in plan.mods.iter() {
        println!(
            "  {:<22} {:<18} selected={} on_server={} only_on_server={}",
            entry.filename,
            entry.side.label(),
            entry.selected,
            entry.already_on_server,
            entry.only_on_server
        );
    }
    let client_mod = plan.mods.iter().find(|entry| &*entry.filename == "client-mod.jar").unwrap();
    assert!(!client_mod.selected && !client_mod.already_on_server);
    let shared = plan.mods.iter().find(|entry| &*entry.filename == "shared-mod.jar").unwrap();
    assert!(shared.selected && shared.already_on_server);
    assert!(plan.version_mismatch.is_none() && plan.loader_mismatch.is_none());
    println!("  ok: plan matches");
}

/// Boots a fresh official native server twice using the normal backend messages.
fn run_pumpkin_scenario(
    backend: &bridge::handle::BackendHandle,
    runtime: &tokio::runtime::Runtime,
    id: InstanceID,
    launcher_dir: &std::path::Path,
    name: &str,
    version: &str,
) {
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};

    let (send, versions) = tokio::sync::oneshot::channel();
    backend.send(MessageToBackend::GetServerPlatformVersions {
        platform: ServerPlatform::Pumpkin,
        channel: send,
    });
    assert!(runtime.block_on(versions).unwrap().unwrap().iter().any(|v| v.as_str() == version));

    let game = launcher_dir.join("servers").join(name).join(".minecraft");
    assert!(!game.join("eula.txt").exists());
    let folder = ServerPlatform::Pumpkin.working_directory(&game);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let path = folder.join("pumpkin.toml");
    let mut config = std::fs::read_to_string(&path).unwrap().parse::<toml_edit::DocumentMut>().unwrap();
    config["networking"]["java"]["address"] = toml_edit::value(address.to_string());
    config["telemetry"]["enabled"] = toml_edit::value(false);
    std::fs::write(&path, config.to_string()).unwrap();
    drop(listener);

    let (send, console) = tokio::sync::oneshot::channel();
    backend.send(MessageToBackend::SubscribeServerConsole { id, channel: send });
    let (_, mut console) = runtime.block_on(console).unwrap();
    let mut wait_console = |needle: &str| {
        runtime.block_on(async {
            tokio::time::timeout(Duration::from_secs(120), async {
                loop {
                    let message = console.recv().await.expect("console closed");
                    for line in message.text.iter() {
                        println!("{line}");
                    }
                    if message.text.iter().any(|line| line.to_ascii_lowercase().contains(needle)) {
                        break;
                    }
                }
            })
            .await
            .unwrap_or_else(|_| panic!("missing console message {needle:?}"));
        })
    };

    let mut executable = None;
    for boot in 0..2 {
        let modal = ModalAction::default();
        backend.send(MessageToBackend::StartServer {
            id,
            modal_action: modal.clone(),
        });
        let started = Instant::now();
        while modal.get_finished_at().is_none() {
            assert!(started.elapsed() < Duration::from_secs(300), "PumpkinMC launch timed out");
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(modal.get_error_message().is_none(), "{:?}", modal.get_error_message());
        wait_console("server is now running");

        // A Minecraft status handshake with a short ASCII host, followed by the status request.
        let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(2)).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let host = b"localhost";
        let mut request = vec![(host.len() + 6) as u8, 0, 0, host.len() as u8];
        request.extend(host);
        request.extend(address.port().to_be_bytes());
        request.extend([1, 1, 0]);
        stream.write_all(&request).unwrap();
        let varint = |stream: &mut TcpStream| {
            let mut value = 0;
            for shift in (0..35).step_by(7) {
                let mut byte = [0];
                stream.read_exact(&mut byte).unwrap();
                value |= usize::from(byte[0] & 127) << shift;
                if byte[0] & 128 == 0 {
                    return value;
                }
            }
            panic!("invalid Minecraft VarInt")
        };
        assert!(varint(&mut stream) < 1024 * 1024);
        assert_eq!(varint(&mut stream), 0);
        let len = varint(&mut stream);
        assert!(len < 1024 * 1024);
        let mut status = vec![0; len];
        stream.read_exact(&mut status).unwrap();
        let status: serde_json::Value = serde_json::from_slice(&status).unwrap();
        assert!(status["version"]["name"].as_str().unwrap().contains(version));
        drop(stream);

        let file = std::fs::read_dir(&folder)
            .unwrap()
            .filter_map(Result::ok)
            .find(|entry| entry.file_name().to_string_lossy().contains("-pumpkin-"))
            .expect("official Pumpkin executable")
            .path();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_ne!(file.metadata().unwrap().permissions().mode() & 0o111, 0);
        }
        if boot == 0 {
            executable = Some((file.clone(), file.metadata().unwrap().modified().unwrap()));
        } else {
            assert_eq!(executable, Some((file.clone(), file.metadata().unwrap().modified().unwrap())));
        }

        backend.send(MessageToBackend::SendServerCommand {
            id,
            command: "tps".into(),
        });
        wait_console("> tps");
        wait_console("tps:");
        backend.send(MessageToBackend::StopServer { id });
        let stopped = Instant::now();
        while TcpStream::connect_timeout(&address, Duration::from_millis(200)).is_ok() {
            assert!(stopped.elapsed() < Duration::from_secs(90), "Pumpkin's listener remained open");
            std::thread::sleep(Duration::from_millis(200));
        }
        wait_console("the server has stopped");
        // Allow the launcher to collect the exited process before the restart.
        std::thread::sleep(Duration::from_secs(2));
        assert!(folder.join("world").is_dir());
        assert!(std::fs::read_to_string(&path).unwrap().contains(&address.to_string()));
    }
}
