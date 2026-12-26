//! Run against live Modrinth. The two projects pull in StationAPI, Glass Config API
//! and Glass Networking. Keep the temporary instance for a real client launch.
use std::{
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use bridge::{
    install::{ContentDownload, ContentInstall, ContentInstallFile, ContentInstallPath, InstallTarget},
    instance::{ContentFolder, InstanceContentSummary, InstanceID},
    message::{MessageToBackend, MessageToFrontend},
    modal_action::ModalAction,
    quit::QuitCoordinator,
};
use schema::{
    content::{ContentInstallReason, ContentSource},
    loader::Loader,
    server::ServerPlatform,
};

#[derive(Default)]
struct Seen {
    ids_by_name: std::collections::HashMap<String, InstanceID>,
    content: std::collections::HashMap<(InstanceID, ContentFolder), Arc<[InstanceContentSummary]>>,
    errors: Vec<String>,
}

fn main() {
    let version = std::env::args().nth(1).unwrap_or_else(|| "b1.7.3".into());

    let launcher_dir = std::env::temp_dir().join(format!("pandora-babric-{}", uuid::Uuid::new_v4()));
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

    let seen = Arc::new(Mutex::new(Seen::default()));
    {
        let seen = seen.clone();
        helper.spawn(async move {
            while let Some(message) = frontend_recv.recv().await {
                match message {
                    MessageToFrontend::InstanceAdded { id, name, .. } => {
                        seen.lock().unwrap().ids_by_name.insert(name.to_string(), id);
                    },
                    MessageToFrontend::InstanceContentUpdated {
                        id,
                        content_folder,
                        content,
                    } => {
                        seen.lock().unwrap().content.insert((id, content_folder), content);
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

    let wait_modal = |what: &str, modal: &ModalAction| {
        let start = Instant::now();
        while modal.get_finished_at().is_none() {
            if start.elapsed() > Duration::from_secs(120) {
                panic!("timed out waiting for {what}");
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        if let Some(error) = modal.get_error_message() {
            panic!("{what} failed: {error}");
        }
        println!("  ok: {what} ({:.1}s)", start.elapsed().as_secs_f32());
    };
    let instance_id = |name: &str| {
        let start = Instant::now();
        loop {
            if let Some(id) = seen.lock().unwrap().ids_by_name.get(name) {
                return *id;
            }
            assert!(start.elapsed() < Duration::from_secs(20), "{name} was never added");
            std::thread::sleep(Duration::from_millis(200));
        }
    };
    let install = |id: InstanceID, project: &str, loader: Loader, version_id: Option<&str>| {
        let modal = ModalAction::default();
        backend_handle.send(MessageToBackend::InstallContent {
            content: ContentInstall {
                target: InstallTarget::Instance(id),
                loader,
                minecraft_version: version.as_str().into(),
                files: [ContentInstallFile {
                    replace_old: None,
                    path: ContentInstallPath::automatic(),
                    download: ContentDownload::Modrinth {
                        project_id: project.into(),
                        version_id: version_id.map(Arc::from),
                        install_dependencies: true,
                        only_loaders: None,
                    },
                    content_source: ContentSource::ModrinthProject {
                        project_id: project.into(),
                    },
                    reason: ContentInstallReason::Standalone,
                }]
                .into(),
            },
            modal_action: modal.clone(),
        });
        modal
    };
    let files_in = |dir: &Path| -> Vec<String> {
        let mut files: Vec<String> = std::fs::read_dir(dir)
            .map(|entries| {
                entries
                    .filter_map(|e| e.ok())
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        files.sort();
        files
    };

    backend_handle.send(MessageToBackend::CreateInstance {
        name: "babric".into(),
        version: version.as_str().into(),
        loader: Loader::Babric,
        icon: None,
        group: None,
    });
    let client = instance_id("babric");
    let reject = |action: ModalAction| {
        let start = Instant::now();
        while action.get_finished_at().is_none() {
            assert!(start.elapsed() < Duration::from_secs(60));
            std::thread::sleep(Duration::from_millis(100));
        }
        println!("  rejected: {}", action.get_error_message().expect("incompatible file accepted"));
    };
    reject(install(client, "rFeWTq4G", Loader::Babric, Some("JkTIrrTV")));
    wait_modal("BetaLAN", &install(client, "R08OwijS", Loader::Babric, None));
    wait_modal("ModMenu Babric", &install(client, "vf3X9pHM", Loader::Babric, None));
    let files = files_in(&launcher_dir.join("instances/babric/.minecraft/mods"));
    println!("{files:?}");
    for required in [
        "BetaLAN-",
        "GlassConfigAPI-",
        "StationAPI-",
        "glass-networking-",
        "modmenu-",
    ] {
        assert!(
            files.iter().any(|name| name.starts_with(required) && name.ends_with(".jar")),
            "missing {required}"
        );
    }
    let create_server = |name: &str, platform| {
        let modal = ModalAction::default();
        backend_handle.send(MessageToBackend::CreateServerInstance {
            name: name.into(),
            version: version.as_str().into(),
            platform,
            eula_accepted: false,
            group: None,
            generate_from: None,
            custom_jar: None,
            modal_action: modal.clone(),
        });
        wait_modal(name, &modal);
        instance_id(name)
    };
    let server = create_server("Station", ServerPlatform::Babric);
    reject(install(server, "vf3X9pHM", Loader::Babric, None));
    wait_modal("StationAPI on server", &install(server, "472oW63Q", Loader::Babric, None));
    let modal = ModalAction::default();
    backend_handle.send(MessageToBackend::CreateMatchingClient {
        server_id: server,
        modal_action: modal.clone(),
    });
    wait_modal("matching client", &modal);
    let matched = files_in(&launcher_dir.join("instances/Station Client/.minecraft/mods"));
    assert_eq!(matched, files_in(&launcher_dir.join("servers/Station/.minecraft/mods")));
    assert!(matched.iter().any(|name| name.starts_with("StationAPI")));
    let poseidon = create_server("Bukkit", ServerPlatform::Poseidon);
    wait_modal("Apple Leaves", &install(poseidon, "DXFxolEl", Loader::Paper, None));
    assert!(
        files_in(&launcher_dir.join("servers/Bukkit/.minecraft/plugins"))
            .iter()
            .any(|n| n.starts_with("Apple-Leaves"))
    );
    // Opt in separately because CurseForge availability and distribution permissions
    // are independent of Modrinth.
    if std::env::args().any(|arg| arg == "--curseforge") {
        let modal = ModalAction::default();
        let project_id = 645969; // BukkitVersion
        backend_handle.send(MessageToBackend::InstallContent {
            content: ContentInstall {
                target: InstallTarget::Instance(poseidon),
                loader: Loader::Paper,
                minecraft_version: version.as_str().into(),
                files: [ContentInstallFile {
                    replace_old: None,
                    path: ContentInstallPath::automatic(),
                    download: ContentDownload::Curseforge {
                        project_id,
                        install_dependencies: true,
                    },
                    content_source: ContentSource::CurseforgeProject { project_id },
                    reason: ContentInstallReason::Standalone,
                }]
                .into(),
            },
            modal_action: modal.clone(),
        });
        // 0.3.1 lists Beta 1.7.3 but throws NoClassDefFoundError for
        // YamlConfiguration during onEnable on Poseidon.
        reject(modal.clone());
        assert!(modal.get_error_message().unwrap().contains("newer configuration API"));
        assert!(
            !files_in(&launcher_dir.join("servers/Bukkit/.minecraft/plugins"))
                .iter()
                .any(|n| n.to_ascii_lowercase().starts_with("bukkitversion"))
        );
    }
    assert!(seen.lock().unwrap().errors.is_empty());
}
