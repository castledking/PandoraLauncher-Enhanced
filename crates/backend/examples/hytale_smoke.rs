//! Drives the Hytale server flow end to end without the GUI or the real server: importing official
//! server files, starting, the console, stopping (asked, then terminated), a crash, saving settings
//! (renaming included), editing the server's own config.json, managing mods and deleting.
//!
//! cargo run -p backend --example hytale_smoke
//!
//! The server is a stand-in `java` script, so this runs anywhere with `sh` and needs no Hytale
//! files. With `HYTALE_SMOKE_JAR=<a runnable jar>` it also starts an imported server whose
//! `HytaleServer.jar` is that jar, under automatically selected Java, so the real JVM
//! path is covered too. The jar should print its arguments and exit on `stop`.

use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use bridge::{
    hytale::{
        HytaleConfigRevision, HytaleModChange, HytaleModKind, HytaleModList, HytalePropertiesPatch, HytaleServerId,
        HytaleServerPropertiesFile, HytaleServerSettings, HytaleServerSummary,
    },
    instance::InstanceStatus,
    message::{GameOutputMsg, MessageToBackend, MessageToFrontend},
    modal_action::ModalAction,
    quit::QuitCoordinator,
};
use schema::hytale;

#[derive(Default)]
struct Seen {
    servers: Vec<HytaleServerSummary>,
    errors: Vec<String>,
    warnings: Vec<String>,
    minecraft_instances: Vec<String>,
}

const FAKE_JAVA: &str = r#"#!/bin/sh
# Stand-in for java. Answers Pandora's version probe, then behaves like a server.
case "$*" in
  *LaunchWrapper*) while IFS= read -r line && [ "$line" != exit ]; do :; done; echo 25; exit 0 ;;
esac
echo "fake-hytale cwd=$(pwd)"
echo "fake-hytale args=$*"
if [ -f ../Assets.zip ]; then echo "fake-hytale assets=found"; else echo "fake-hytale assets=missing"; fi
echo "fake-hytale a line on stderr" >&2
while IFS= read -r line; do
  echo "fake-hytale got=$line"
  case "$line" in
    stop) [ -f ignore-stop ] || { echo "fake-hytale saved, stopping"; exit 0; } ;;
    "/auth login device")
      # As the official server prints it (checked 2026-12-11), with a made-up code
      echo "[AbstractCommand] =================================================="
      echo "[AbstractCommand] DEVICE AUTHORIZATION"
      echo "[AbstractCommand] Visit: https://oauth.accounts.hytale.com/oauth2/device/verify"
      echo "[AbstractCommand] Enter code: TEST-0001"
      echo "[AbstractCommand] Or visit: https://oauth.accounts.hytale.com/oauth2/device/verify?user_code=TEST-0001"
      echo "[AbstractCommand] =================================================="
      echo "[AbstractCommand] Waiting for authorization (expires in 600 seconds)..."
      echo "access_token=private-smoke-value" >&2 ;;
    "/auth status") echo "Authentication successful! Mode: OAUTH_DEVICE" ;;
    update) exit 8 ;;
    crash) exit 3 ;;
  esac
done
"#;

fn official_layout(root: &Path, jar: Option<&Path>, with_aot: bool) {
    std::fs::create_dir_all(root.join(hytale::SERVER_DIR)).unwrap();
    let server_jar = root.join(hytale::SERVER_DIR).join(hytale::SERVER_JAR);
    match jar {
        Some(jar) => _ = std::fs::copy(jar, &server_jar).unwrap(),
        None => std::fs::write(&server_jar, b"not a real jar").unwrap(),
    }
    if with_aot {
        std::fs::write(root.join(hytale::SERVER_DIR).join(hytale::AOT_CACHE), b"aot").unwrap();
    }
    std::fs::write(root.join(hytale::ASSETS_ZIP), b"assets").unwrap();
}

fn main() {
    let launcher_dir = std::env::temp_dir().join("pandora_hytale_smoke");
    _ = std::fs::remove_dir_all(&launcher_dir);
    std::fs::create_dir_all(&launcher_dir).unwrap();
    let fixtures = std::env::temp_dir().join("pandora_hytale_smoke_fixtures");
    _ = std::fs::remove_dir_all(&fixtures);
    std::fs::create_dir_all(&fixtures).unwrap();
    println!("launcher dir: {}", launcher_dir.display());

    // A stand-in java, and a server already on disk that uses it, as if added earlier
    let fake_java = fixtures.join("fake-java");
    std::fs::write(&fake_java, FAKE_JAVA).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fake_java, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let prepared = launcher_dir.join("games/hytale/servers/prepared");
    official_layout(&prepared.join(hytale::GAME_DIR), None, true);
    std::fs::write(
        prepared.join("info_v1.json"),
        serde_json::json!({
            "game": "hytale",
            "memory": { "enabled": true, "min": 512, "max": 1024 },
            "jvm_binary": { "enabled": true, "path": fake_java },
        })
        .to_string(),
    )
    .unwrap();
    // A Minecraft-looking record in the Hytale folder is not Hytale's and is skipped
    let stray = launcher_dir.join("games/hytale/servers/stray");
    std::fs::create_dir_all(&stray).unwrap();
    std::fs::write(stray.join("info_v1.json"), r#"{"game":"minecraft"}"#).unwrap();

    // An official install to import from
    let real_jar = std::env::var_os("HYTALE_SMOKE_JAR").map(PathBuf::from);
    let official = fixtures.join("Hytale/install/release/package/game/latest");
    official_layout(&official, real_jar.as_deref(), false);

    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    let helper = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    let (backend_recv, backend_handle, mut frontend_recv, frontend_handle) = bridge::handle::create_pair();
    let quit = QuitCoordinator::new(Box::new(|| {}));
    backend::start(runtime, launcher_dir.clone().into(), frontend_handle, backend_handle.clone(), backend_recv, quit);

    let seen = Arc::new(Mutex::new(Seen::default()));
    {
        let seen = seen.clone();
        helper.spawn(async move {
            while let Some(message) = frontend_recv.recv().await {
                match message {
                    MessageToFrontend::HytaleServersUpdated { servers } => {
                        seen.lock().unwrap().servers = servers.to_vec();
                    },
                    MessageToFrontend::InstanceAdded { name, .. } => {
                        seen.lock().unwrap().minecraft_instances.push(name.to_string());
                    },
                    MessageToFrontend::AddNotification {
                        notification_type,
                        message,
                    } => {
                        println!("  notification ({notification_type:?}): {message}");
                        let kind = format!("{notification_type:?}");
                        let mut seen = seen.lock().unwrap();
                        if kind.contains("Error") {
                            seen.errors.push(message.to_string());
                        } else if kind.contains("Warning") {
                            seen.warnings.push(message.to_string());
                        }
                    },
                    _ => {},
                }
            }
        });
    }

    let step = |label: &str| println!("\n== {label}");
    let wait = |what: &str, timeout: Duration, mut done: Box<dyn FnMut() -> bool>| {
        let start = Instant::now();
        while !done() {
            assert!(start.elapsed() < timeout, "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(100));
        }
        println!("  ok: {what} ({:.1}s)", start.elapsed().as_secs_f32());
    };
    let finish = |what: &str, modal: &ModalAction, timeout: Duration| -> Option<String> {
        let start = Instant::now();
        while modal.get_finished_at().is_none() {
            assert!(start.elapsed() < timeout, "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(100));
        }
        modal.get_error_message().map(|error| error.to_string())
    };
    let server = |name: &str| -> Option<HytaleServerSummary> {
        seen.lock().unwrap().servers.iter().find(|server| &*server.name == name).cloned()
    };
    let status_is = |name: &'static str, status: InstanceStatus| -> Box<dyn FnMut() -> bool> {
        let seen = seen.clone();
        Box::new(move || {
            seen.lock()
                .unwrap()
                .servers
                .iter()
                .any(|server| &*server.name == name && server.status == status)
        })
    };

    step("load the server that's already on disk");
    wait("prepared server listed", Duration::from_secs(10), {
        let seen = seen.clone();
        Box::new(move || seen.lock().unwrap().servers.iter().any(|server| &*server.name == "prepared"))
    });
    let prepared_summary = server("prepared").unwrap();
    assert!(prepared_summary.files_present);
    assert!(server("stray").is_none(), "a record for another game isn't a Hytale server");
    let id = prepared_summary.id;

    // Everything below talks to the console
    let console = |id: HytaleServerId| -> tokio::sync::mpsc::UnboundedReceiver<GameOutputMsg> {
        let (send, recv) = tokio::sync::oneshot::channel();
        backend_handle.send(MessageToBackend::SubscribeHytaleServerConsole { id, channel: send });
        helper.block_on(recv).unwrap().1
    };
    let lines = Arc::new(Mutex::new(Vec::<(String, String)>::new()));
    {
        let mut live = console(id);
        let lines = lines.clone();
        helper.spawn(async move {
            while let Some(message) = live.recv().await {
                for line in message.text.iter() {
                    lines.lock().unwrap().push((format!("{:?}", message.level), line.to_string()));
                }
            }
        });
    }
    let printed = |needle: &'static str| -> Box<dyn FnMut() -> bool> {
        let lines = lines.clone();
        Box::new(move || lines.lock().unwrap().iter().any(|(_, line)| line.contains(needle)))
    };

    let provision = |package| {
        let action = ModalAction::default();
        backend_handle.send(MessageToBackend::ProvisionHytaleServer {
            package,
            modal_action: action.clone(),
        });
        finish("provision", &action, Duration::from_secs(5))
    };
    let backup = |operation| {
        let action = ModalAction::default();
        backend_handle.send(MessageToBackend::ManageHytaleBackup {
            id,
            operation,
            modal_action: action.clone(),
        });
        finish("backup", &action, Duration::from_secs(5))
    };
    use bridge::hytale::ServerBackup;
    step("create and delete a local snapshot");
    assert_eq!(backup(ServerBackup::Create), None);
    wait("backup listed", Duration::from_secs(5), {
        let seen = seen.clone();
        Box::new(move || seen.lock().unwrap().servers.iter().any(|s| s.id == id && s.backups.len() == 1))
    });
    let stamp = server("prepared").unwrap().backups[0];
    assert_eq!(backup(ServerBackup::Delete(stamp)), None);
    let restore = || provision(bridge::hytale::ServerPackage::Restore { id });
    step("refuse an unavailable rollback without locking the server");
    assert!(restore().unwrap().contains("No previous"));
    step("start it");
    let modal = ModalAction::default();
    backend_handle.send(MessageToBackend::StartHytaleServer {
        id,
        modal_action: modal.clone(),
    });
    assert_eq!(finish("start", &modal, Duration::from_secs(30)), None);
    wait("running", Duration::from_secs(10), status_is("prepared", InstanceStatus::Running));
    wait("server printed its arguments", Duration::from_secs(10), printed("fake-hytale assets="));
    {
        let lines = lines.lock().unwrap();
        let find = |prefix: &str| lines.iter().find(|(_, line)| line.starts_with(prefix)).unwrap().1.clone();
        let cwd = find("fake-hytale cwd=");
        let args = find("fake-hytale args=");
        println!("  {cwd}\n  {args}");
        assert!(
            cwd.ends_with("games/hytale/servers/prepared/game/Server"),
            "runs in the Server folder: {cwd}"
        );
        assert_eq!(
            args,
            "fake-hytale args=-Xms512M -Xmx1024M -XX:AOTCache=HytaleServer.aot -jar HytaleServer.jar --assets ../Assets.zip"
        );
        assert_eq!(find("fake-hytale assets="), "fake-hytale assets=found");
        let stderr = lines.iter().find(|(_, line)| line.contains("on stderr")).unwrap();
        assert_eq!(stderr.0, "Error", "stderr is shown as errors");
    }

    assert!(restore().unwrap().contains("Stop the server"));
    assert!(backup(ServerBackup::Create).unwrap().contains("Stop the server"));
    step("send a command");
    backend_handle.send(MessageToBackend::SendHytaleServerCommand {
        id,
        command: "say hello".into(),
    });
    wait(
        "command echoed and received",
        Duration::from_secs(10),
        printed("fake-hytale got=say hello"),
    );
    assert!(lines.lock().unwrap().iter().any(|(_, line)| line == "> say hello"));

    step("keep the device code separate from console output and replay");
    let command = |text: &'static str| {
        backend_handle.send(MessageToBackend::SendHytaleServerCommand {
            id,
            command: text.into(),
        })
    };
    let has_code = |expected: bool| -> Box<dyn FnMut() -> bool> {
        let seen = seen.clone();
        Box::new(move || {
            seen.lock().unwrap().servers.iter().any(|s| {
                s.id == id && s.device_code.as_ref().map(|c| c.code.as_ref()) == expected.then_some("TEST-0001")
            })
        })
    };
    command("/auth login device");
    wait("private code shown", Duration::from_secs(5), has_code(true));
    let page = server("prepared").unwrap().device_code.unwrap().page;
    assert_eq!(
        &*page, "https://oauth.accounts.hytale.com/oauth2/device/verify",
        "the page the server named"
    );
    assert!(
        printed("Visit: https://oauth.accounts.hytale.com/oauth2/device/verify")(),
        "the page without a code stays in the console"
    );
    wait("prompt lines filtered", Duration::from_secs(5), {
        let lines = lines.clone();
        Box::new(move || {
            lines
                .lock()
                .unwrap()
                .iter()
                .filter(|(_, line)| line.contains("Private authentication details hidden"))
                .count()
                >= 3
        })
    });
    let private = |line: &str| line.contains("TEST-0001") || line.contains("private-smoke-value");
    assert!(!lines.lock().unwrap().iter().any(|(_, line)| private(line)));
    let (send, recv) = tokio::sync::oneshot::channel();
    backend_handle.send(MessageToBackend::SubscribeHytaleServerConsole { id, channel: send });
    let history = helper.block_on(recv).unwrap().0;
    assert!(!history.iter().any(|msg| msg.text.iter().any(|line| private(line))));
    command("/auth cancel");
    wait("cancel hides code", Duration::from_secs(5), has_code(false));
    command("/auth login device");
    wait("new code shown", Duration::from_secs(5), has_code(true));
    command("/auth status");
    wait("success hides code", Duration::from_secs(5), has_code(false));
    command("/auth persistence Encrypted");
    wait(
        "server receives encrypted storage request",
        Duration::from_secs(5),
        printed("fake-hytale got=/auth persistence Encrypted"),
    );

    step("deleting a running server is refused");
    backend_handle.send(MessageToBackend::DeleteHytaleServer { id });
    wait("warned", Duration::from_secs(10), {
        let seen = seen.clone();
        Box::new(move || !seen.lock().unwrap().warnings.is_empty())
    });
    assert!(prepared.exists());

    step("restart it");
    let modal = ModalAction::default();
    backend_handle.send(MessageToBackend::RestartHytaleServer {
        id,
        modal_action: modal.clone(),
    });
    assert_eq!(finish("restart", &modal, Duration::from_secs(30)), None);
    wait("running again", Duration::from_secs(10), status_is("prepared", InstanceStatus::Running));

    let save = |id: HytaleServerId, settings: HytaleServerSettings| -> Option<String> {
        let modal = ModalAction::default();
        backend_handle.send(MessageToBackend::SaveHytaleServerSettings {
            id,
            settings,
            modal_action: modal.clone(),
        });
        finish("save settings", &modal, Duration::from_secs(10))
    };
    let read_record = |root: &Path| -> serde_json::Value {
        serde_json::from_str(&std::fs::read_to_string(root.join("info_v1.json")).unwrap()).unwrap()
    };
    let last_args = || -> String {
        let lines = lines.lock().unwrap();
        lines
            .iter()
            .rev()
            .find(|(_, line)| line.starts_with("fake-hytale args="))
            .unwrap()
            .1
            .clone()
    };

    step("settings: renaming a running server is refused, and nothing is saved");
    let current = server("prepared").unwrap();
    let before = std::fs::read_to_string(prepared.join("info_v1.json")).unwrap();
    let error = save(
        id,
        HytaleServerSettings {
            name: "renamed".into(),
            port: Some(5599),
            ..HytaleServerSettings::of(current.name.clone(), &current.configuration)
        },
    );
    assert_eq!(error.as_deref(), Some("Stop the server before renaming it"));
    assert_eq!(std::fs::read_to_string(prepared.join("info_v1.json")).unwrap(), before);
    println!("  refused: {}", error.unwrap());

    step("settings: the port and address are saved while it runs, and used from the next start");
    let error = save(
        id,
        HytaleServerSettings {
            port: Some(5599),
            bind_address: Some("127.0.0.1".parse().unwrap()),
            ..HytaleServerSettings::of(current.name.clone(), &current.configuration)
        },
    );
    assert_eq!(error, None);
    let saved = read_record(&prepared);
    assert_eq!(saved["port"], 5599);
    assert_eq!(saved["bind_address"], "127.0.0.1");
    assert_eq!(saved["memory"]["max"], 1024, "the other settings are kept");
    assert!(saved["jvm_binary"]["path"].is_string());
    assert_eq!(server("prepared").unwrap().configuration.port, Some(5599));
    assert!(!last_args().contains("--bind"), "the running server keeps its arguments");
    let modal = ModalAction::default();
    backend_handle.send(MessageToBackend::RestartHytaleServer {
        id,
        modal_action: modal.clone(),
    });
    assert_eq!(finish("restart", &modal, Duration::from_secs(30)), None);
    wait("running again", Duration::from_secs(10), status_is("prepared", InstanceStatus::Running));
    wait("restarted server printed its arguments", Duration::from_secs(10), {
        let lines = lines.clone();
        Box::new(move || {
            lines
                .lock()
                .unwrap()
                .iter()
                .filter(|(_, line)| line.starts_with("fake-hytale args="))
                .count()
                >= 3
        })
    });
    let args = last_args();
    println!("  {args}");
    assert!(args.ends_with("--assets ../Assets.zip --bind 127.0.0.1:5599"), "bind passed: {args}");

    let get_properties = |id: HytaleServerId| -> Result<HytaleServerPropertiesFile, Arc<str>> {
        let (send, recv) = tokio::sync::oneshot::channel();
        backend_handle.send(MessageToBackend::GetHytaleServerProperties { id, channel: send });
        helper.block_on(recv).unwrap()
    };
    let save_properties = |id: HytaleServerId,
                           revision: HytaleConfigRevision,
                           patch: HytalePropertiesPatch|
     -> Result<HytaleServerPropertiesFile, Arc<str>> {
        let (send, recv) = tokio::sync::oneshot::channel();
        backend_handle.send(MessageToBackend::SaveHytaleServerProperties {
            id,
            revision,
            patch,
            channel: send,
        });
        helper.block_on(recv).unwrap()
    };
    let patch = |name: &str, motd: &str, max_players: i32| HytalePropertiesPatch {
        server_name: Some(name.into()),
        motd: Some(motd.into()),
        max_players: Some(max_players),
    };

    step("properties: read while it runs, but not saved");
    let config = prepared.join(hytale::GAME_DIR).join(hytale::SERVER_DIR).join("config.json");
    let file = get_properties(id).unwrap();
    assert_eq!(file.revision, HytaleConfigRevision(None), "this server has never written one");
    assert_eq!(&*file.properties.server_name, "Hytale Server");
    let error = save_properties(id, file.revision, patch("Smoke", "", 5)).unwrap_err();
    assert!(error.contains("Stop the server"), "{error}");
    assert!(!config.exists());
    println!("  refused: {error}");

    let get_mods = |id: HytaleServerId| -> Result<HytaleModList, Arc<str>> {
        let (send, recv) = tokio::sync::oneshot::channel();
        backend_handle.send(MessageToBackend::GetHytaleMods { id, channel: send });
        helper.block_on(recv).unwrap()
    };
    let change_mods = |id: HytaleServerId, change: HytaleModChange| -> Result<HytaleModList, Arc<str>> {
        let (send, recv) = tokio::sync::oneshot::channel();
        backend_handle.send(MessageToBackend::ChangeHytaleMods {
            id,
            change,
            channel: send,
        });
        helper.block_on(recv).unwrap()
    };
    // An asset pack as a mod site would offer it
    let banners = fixtures.join("Banners.zip");
    {
        use std::io::Write;
        let mut writer = zip::ZipWriter::new(std::fs::File::create(&banners).unwrap());
        writer.start_file("manifest.json", zip::write::SimpleFileOptions::default()).unwrap();
        writer
            .write_all(br#"{"Group": "Smoke", "Name": "Banners", "Version": "1.0.0", "ServerVersion": "*"}"#)
            .unwrap();
        writer.finish().unwrap();
    }

    step("mods: listed while it runs, but not changed");
    let list = get_mods(id).unwrap();
    assert!(list.mods.is_empty() && list.switches_error.is_none(), "{list:?}");
    let error = change_mods(
        id,
        HytaleModChange::Add {
            paths: Arc::from([banners.clone()]),
        },
    )
    .unwrap_err();
    assert!(error.contains("Stop the server"), "{error}");
    assert!(!prepared.join(hytale::GAME_DIR).join(hytale::SERVER_DIR).join("mods").exists());
    println!("  refused: {error}");

    step("stop it");
    backend_handle.send(MessageToBackend::StopHytaleServer { id });
    wait("stopped", Duration::from_secs(15), status_is("prepared", InstanceStatus::NotRunning));
    assert!(printed("fake-hytale saved, stopping")());
    assert!(printed("The server stopped (exitcode=0)")());
    assert!(seen.lock().unwrap().errors.is_empty(), "a requested stop isn't a failure");

    step("a crash is reported");
    let modal = ModalAction::default();
    backend_handle.send(MessageToBackend::StartHytaleServer {
        id,
        modal_action: modal.clone(),
    });
    assert_eq!(finish("start", &modal, Duration::from_secs(30)), None);
    wait("running", Duration::from_secs(10), status_is("prepared", InstanceStatus::Running));
    backend_handle.send(MessageToBackend::SendHytaleServerCommand {
        id,
        command: "crash".into(),
    });
    wait("crashed", Duration::from_secs(15), status_is("prepared", InstanceStatus::NotRunning));
    wait("error shown", Duration::from_secs(5), {
        let seen = seen.clone();
        Box::new(move || seen.lock().unwrap().errors.iter().any(|error| error.contains("stopped unexpectedly")))
    });
    assert!(printed("The server stopped (exitcode=3)")());
    seen.lock().unwrap().errors.clear();

    assert!(server("prepared").unwrap().retry_at.is_none());
    let start_prepared = || {
        let modal = ModalAction::default();
        backend_handle.send(MessageToBackend::StartHytaleServer {
            id,
            modal_action: modal.clone(),
        });
        assert_eq!(finish("start", &modal, Duration::from_secs(30)), None);
        wait("running", Duration::from_secs(10), status_is("prepared", InstanceStatus::Running));
    };
    let enable_recovery = |enabled| {
        let current = server("prepared").unwrap();
        let mut settings = HytaleServerSettings::of(current.name, &current.configuration);
        settings.auto_restart = enabled;
        assert_eq!(save(id, settings), None);
        let record = read_record(&prepared);
        assert_eq!(record.get("auto_restart").and_then(|v| v.as_bool()).unwrap_or(false), enabled);
        wait("recovery setting applied", Duration::from_secs(5), {
            let seen = seen.clone();
            Box::new(move || {
                seen.lock()
                    .unwrap()
                    .servers
                    .iter()
                    .any(|s| s.id == id && s.configuration.auto_restart == enabled)
            })
        });
    };
    let stopped = || {
        wait("offline", Duration::from_secs(10), status_is("prepared", InstanceStatus::NotRunning));
        server("prepared").unwrap().retry_at
    };

    step("enable crash recovery while running, then let it restart");
    start_prepared();
    enable_recovery(true);
    command("crash");
    let first = stopped().expect("a crash schedules a retry");
    assert!(first > Instant::now());
    assert!(restore().unwrap().contains("cancel pending restarts"));
    assert!(backup(ServerBackup::Create).unwrap().contains("cancel pending restarts"));
    wait(
        "automatic restart",
        Duration::from_secs(12),
        status_is("prepared", InstanceStatus::Running),
    );
    assert!(Instant::now() >= first);
    assert!(server("prepared").unwrap().retry_at.is_none());
    let (send, recv) = tokio::sync::oneshot::channel();
    backend_handle.send(MessageToBackend::SubscribeHytaleServerConsole { id, channel: send });
    assert!(
        helper
            .block_on(recv)
            .unwrap()
            .0
            .iter()
            .any(|msg| msg.text.iter().any(|line| line.contains("exitcode=3")))
    );

    step("a second crash backs off, and only its own cancel button can cancel it");
    command("crash");
    let second = stopped().unwrap();
    assert!(second.saturating_duration_since(Instant::now()) > Duration::from_secs(10));
    backend_handle.send(MessageToBackend::CancelHytaleAutoRestart { id, retry_at: first });
    // A round trip through the handler makes sure the stale message has been handled.
    let _ = console(id);
    assert_eq!(server("prepared").unwrap().retry_at, Some(second));
    backend_handle.send(MessageToBackend::CancelHytaleAutoRestart { id, retry_at: second });
    wait("cancelled", Duration::from_secs(5), {
        let seen = seen.clone();
        Box::new(move || seen.lock().unwrap().servers.iter().any(|s| s.id == id && s.retry_at.is_none()))
    });
    assert!(server("prepared").unwrap().configuration.auto_restart);

    step("manual start supersedes the countdown, and disabling recovery clears it");
    start_prepared();
    command("crash");
    let cancelled = stopped().unwrap();
    start_prepared();
    backend_handle.send(MessageToBackend::CancelHytaleAutoRestart {
        id,
        retry_at: cancelled,
    });
    command("say still running");
    wait(
        "previous cancellation cannot stop a new process",
        Duration::from_secs(5),
        printed("got=say still running"),
    );
    command("crash");
    assert!(stopped().is_some());
    enable_recovery(false);
    assert!(server("prepared").unwrap().retry_at.is_none());

    step("clean console stop, Stop button and updater exit never auto-restart");
    enable_recovery(true);
    start_prepared();
    command("stop");
    assert!(stopped().is_none());
    start_prepared();
    backend_handle.send(MessageToBackend::StopHytaleServer { id });
    assert!(stopped().is_none());
    start_prepared();
    command("update");
    assert!(stopped().is_none());
    wait("update recognized", Duration::from_secs(5), printed("Update requested"));
    assert!(seen.lock().unwrap().errors.is_empty());

    step(&format!("a server that ignores stop is terminated after {}s", hytale::STOP_GRACE_SECONDS));
    std::fs::write(prepared.join(hytale::GAME_DIR).join(hytale::SERVER_DIR).join("ignore-stop"), b"").unwrap();
    let modal = ModalAction::default();
    backend_handle.send(MessageToBackend::StartHytaleServer {
        id,
        modal_action: modal.clone(),
    });
    assert_eq!(finish("start", &modal, Duration::from_secs(30)), None);
    wait("running", Duration::from_secs(10), status_is("prepared", InstanceStatus::Running));
    let restart = ModalAction::default();
    backend_handle.send(MessageToBackend::RestartHytaleServer {
        id,
        modal_action: restart.clone(),
    });
    wait("stopping", Duration::from_secs(5), status_is("prepared", InstanceStatus::Stopping));
    wait(
        "terminated",
        Duration::from_secs(hytale::STOP_GRACE_SECONDS + 10),
        status_is("prepared", InstanceStatus::NotRunning),
    );
    assert!(printed("The server stopped (signal=15)")());
    assert_eq!(
        finish("refused restart", &restart, Duration::from_secs(5)).as_deref(),
        Some("Restart requires a clean server shutdown")
    );
    assert!(seen.lock().unwrap().errors.is_empty(), "terminating a stopping server isn't a failure");

    step("import from an official install");
    for (name, source, expected) in [
        ("bad/name", official.clone(), "can't be used as a server name"),
        ("missing", fixtures.clone(), "doesn't have the Hytale server files"),
        ("prepared", official.clone(), "already a Hytale server called"),
    ] {
        let modal = ModalAction::default();
        backend_handle.send(MessageToBackend::ImportHytaleServer {
            name: name.into(),
            source,
            modal_action: modal.clone(),
        });
        let error = finish("import", &modal, Duration::from_secs(10)).expect("refused");
        assert!(error.contains(expected), "{name}: {error}");
        println!("  refused {name:?}: {error}");
    }
    let modal = ModalAction::default();
    backend_handle.send(MessageToBackend::ImportHytaleServer {
        name: "imported".into(),
        source: official.clone(),
        modal_action: modal.clone(),
    });
    assert_eq!(finish("import", &modal, Duration::from_secs(60)), None);
    wait("imported server listed", Duration::from_secs(10), {
        let seen = seen.clone();
        Box::new(move || seen.lock().unwrap().servers.iter().any(|server| &*server.name == "imported"))
    });
    let imported = launcher_dir.join("games/hytale/servers/imported");
    for file in ["game/Server/HytaleServer.jar", "game/Assets.zip", "info_v1.json"] {
        assert!(imported.join(file).is_file(), "{file} copied");
    }
    let record: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(imported.join("info_v1.json")).unwrap()).unwrap();
    assert_eq!(record["game"], "hytale");
    assert_eq!(record["imported_from"], official.to_string_lossy().as_ref());
    assert_eq!(record["memory"]["max"], 4096);
    println!("  ok: files copied and the record says where they came from");

    if real_jar.is_some() {
        step("start the imported server under automatically selected Java");
        let imported_id = server("imported").unwrap().id;
        lines.lock().unwrap().clear();
        let mut live = console(imported_id);
        let modal = ModalAction::default();
        backend_handle.send(MessageToBackend::StartHytaleServer {
            id: imported_id,
            modal_action: modal.clone(),
        });
        assert_eq!(finish("start", &modal, Duration::from_secs(900)), None);
        let mut printed_lines = Vec::new();
        let start = Instant::now();
        while !printed_lines.iter().any(|line: &String| line.contains("assets")) {
            assert!(start.elapsed() < Duration::from_secs(60), "the jar printed nothing: {printed_lines:?}");
            if let Some(message) = helper
                .block_on(async { tokio::time::timeout(Duration::from_secs(5), live.recv()).await.ok().flatten() })
            {
                printed_lines.extend(message.text.iter().map(|line| line.to_string()));
            }
        }
        for line in &printed_lines {
            println!("  console: {line}");
        }
        backend_handle.send(MessageToBackend::StopHytaleServer { id: imported_id });
        wait("stopped", Duration::from_secs(30), status_is("imported", InstanceStatus::NotRunning));
    }

    step("delete the imported server");
    let imported_id = server("imported").unwrap().id;
    backend_handle.send(MessageToBackend::DeleteHytaleServer { id: imported_id });
    wait("removed from the list", Duration::from_secs(10), {
        let seen = seen.clone();
        Box::new(move || !seen.lock().unwrap().servers.iter().any(|server| &*server.name == "imported"))
    });
    assert!(!imported.exists(), "its folder is gone");
    assert!(official.join(hytale::ASSETS_ZIP).is_file(), "the official install is untouched");

    step("settings: refusals once stopped");
    let current = server("prepared").unwrap();
    let base = HytaleServerSettings::of(current.name.clone(), &current.configuration);
    for (settings, expected) in [
        (
            HytaleServerSettings {
                name: "bad/name".into(),
                ..base.clone()
            },
            "can't be used as a server name",
        ),
        (
            HytaleServerSettings {
                memory: Some(schema::instance::InstanceMemoryConfiguration {
                    enabled: true,
                    min: 4096,
                    max: 1024,
                }),
                ..base.clone()
            },
            "minimum memory",
        ),
    ] {
        let error = save(id, settings).expect("refused");
        assert!(error.contains(expected), "{error}");
        println!("  refused: {error}");
    }
    // A folder of that name that isn't a server still blocks the rename
    let squatter = launcher_dir.join("games/hytale/servers/Squatter");
    std::fs::create_dir_all(&squatter).unwrap();
    let error = save(
        id,
        HytaleServerSettings {
            name: "Squatter".into(),
            ..base.clone()
        },
    )
    .expect("refused");
    assert!(error.contains("already a Hytale server called"), "{error}");
    println!("  refused: {error}");

    step("settings: a stopped server is renamed with its folder, and starts from there");
    std::fs::remove_file(prepared.join(hytale::GAME_DIR).join(hytale::SERVER_DIR).join("ignore-stop")).unwrap();
    let error = save(
        id,
        HytaleServerSettings {
            name: "Renamed".into(),
            port: None,
            bind_address: None,
            ..base
        },
    );
    assert_eq!(error, None);
    let renamed = launcher_dir.join("games/hytale/servers/Renamed");
    assert!(!prepared.exists(), "the old folder is gone");
    assert!(renamed.join("game/Server/HytaleServer.jar").is_file(), "the files moved with it");
    let saved = read_record(&renamed);
    assert!(saved.get("port").is_none() && saved.get("bind_address").is_none());
    wait("listed under its new name, with the same id", Duration::from_secs(5), {
        let seen = seen.clone();
        Box::new(move || {
            let seen = seen.lock().unwrap();
            seen.servers.iter().any(|server| &*server.name == "Renamed" && server.id == id)
                && !seen.servers.iter().any(|server| &*server.name == "prepared")
        })
    });
    let modal = ModalAction::default();
    backend_handle.send(MessageToBackend::StartHytaleServer {
        id,
        modal_action: modal.clone(),
    });
    assert_eq!(finish("start", &modal, Duration::from_secs(30)), None);
    wait("running", Duration::from_secs(10), status_is("Renamed", InstanceStatus::Running));
    wait("renamed server printed its folder", Duration::from_secs(10), {
        let lines = lines.clone();
        Box::new(move || {
            lines
                .lock()
                .unwrap()
                .iter()
                .any(|(_, line)| line.ends_with("games/hytale/servers/Renamed/game/Server"))
        })
    });
    assert!(!last_args().contains("--bind"), "back on the default address and port");
    backend_handle.send(MessageToBackend::StopHytaleServer { id });
    wait("stopped", Duration::from_secs(15), status_is("Renamed", InstanceStatus::NotRunning));
    std::fs::remove_dir_all(&squatter).unwrap();

    step("properties: saved into the server's own config.json once it's stopped");
    let config = renamed.join(hytale::GAME_DIR).join(hytale::SERVER_DIR).join("config.json");
    let file = get_properties(id).unwrap();
    let saved = save_properties(id, file.revision, patch("Smoke Test", "Hello from the smoke", 12)).unwrap();
    assert_eq!(&*saved.properties.server_name, "Smoke Test");
    assert_eq!(saved.properties.max_players, 12);
    assert_eq!(
        std::fs::read_to_string(&config).unwrap(),
        "{\n  \"Version\": 4,\n  \"ServerName\": \"Smoke Test\",\n  \"MOTD\": \"Hello from the smoke\",\n  \"MaxPlayers\": 12\n}"
    );
    assert_eq!(get_properties(id).unwrap(), saved);

    step("properties: an edit of a file that changed since is refused, and the rest of the file is kept");
    // As the server writes it when it stops: everything, in its own order
    let rewritten = "{\n  \"Version\": 4,\n  \"ServerName\": \"Smoke Test\",\n  \"MOTD\": \"Hello from the smoke\",\n  \"Password\": \"secret\",\n  \"MaxPlayers\": 40,\n  \"Defaults\": {\n    \"World\": \"default\"\n  }\n}";
    std::fs::write(&config, rewritten).unwrap();
    let error = save_properties(id, saved.revision, patch("Stale", "", 3)).unwrap_err();
    assert!(error.contains("changed since"), "{error}");
    assert_eq!(std::fs::read_to_string(&config).unwrap(), rewritten);
    println!("  refused: {error}");
    let file = get_properties(id).unwrap();
    assert_eq!(file.properties.max_players, 40);
    save_properties(
        id,
        file.revision,
        HytalePropertiesPatch {
            max_players: Some(20),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(std::fs::read_to_string(&config).unwrap(), rewritten.replace("40", "20"));

    step("mods: added, turned off and removed once it's stopped, keeping the rest of config.json");
    let list = change_mods(
        id,
        HytaleModChange::Add {
            paths: Arc::from([banners.clone()]),
        },
    )
    .unwrap();
    assert_eq!(list.mods.len(), 1);
    let pack = &list.mods[0];
    assert_eq!(
        (pack.id.as_deref(), pack.kind, pack.enabled),
        (Some("Smoke:Banners"), HytaleModKind::AssetPack, true)
    );
    assert!(pack.problems.is_empty(), "{pack:?}");
    let mods_dir = renamed.join(hytale::GAME_DIR).join(hytale::SERVER_DIR).join("mods");
    assert!(mods_dir.join("Banners.zip").is_file());
    let error = change_mods(
        id,
        HytaleModChange::Add {
            paths: Arc::from([banners.clone()]),
        },
    )
    .unwrap_err();
    assert!(error.contains("already"), "{error}");
    println!("  a second copy refused: {error}");

    let list = change_mods(
        id,
        HytaleModChange::SetEnabled {
            file_name: "Banners.zip".into(),
            enabled: false,
        },
    )
    .unwrap();
    assert!(!list.mods[0].enabled);
    let switched = rewritten.replace("40", "20").replace(
        "\n  }\n}",
        "\n  },\n  \"Mods\": {\n    \"Smoke:Banners\": {\n      \"Enabled\": false\n    }\n  }\n}",
    );
    assert_eq!(std::fs::read_to_string(&config).unwrap(), switched);
    assert!(!server("Renamed").unwrap().updating, "the server is unlocked afterwards");

    let list = change_mods(
        id,
        HytaleModChange::Remove {
            file_name: "Banners.zip".into(),
        },
    )
    .unwrap();
    assert!(list.mods.is_empty());
    assert!(!mods_dir.join("Banners.zip").exists() && banners.exists());
    let error = change_mods(
        id,
        HytaleModChange::Remove {
            file_name: "../config.json".into(),
        },
    )
    .unwrap_err();
    assert!(config.exists(), "{error}");
    println!("  outside the mods folder refused: {error}");

    step("properties: a file the server can't read either is refused");
    std::fs::write(&config, "{\"Version\": 4, \"ServerName\": ").unwrap();
    let error = get_properties(id).unwrap_err();
    assert!(error.contains("can't be read"), "{error}");
    println!("  refused: {error}");
    let switches_error = get_mods(id).unwrap().switches_error.unwrap();
    assert!(switches_error.contains("can't be read"), "{switches_error}");

    step("none of it reached the Minecraft side");
    assert!(seen.lock().unwrap().minecraft_instances.is_empty());
    assert!(!launcher_dir.join("servers/prepared").exists() && !launcher_dir.join("instances/prepared").exists());
    println!("  ok: no Minecraft instance was created or loaded");

    println!("\nALL OK");
    std::process::exit(0);
}
