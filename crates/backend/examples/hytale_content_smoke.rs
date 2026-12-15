//! Installs Hytale mods from CurseForge and Modtale into a stand-in server and updates them, against
//! the live sites. Needs the internet; nothing runs.
//!
//! cargo run -p backend --example hytale_content_smoke
//!
//! The server is only a jar that reports version 0.8.1, which is what files are picked for. The
//! projects used are BetterMap on CurseForge and HideArmor on Modtale, checked on 2026-12-11. If
//! either site changes them, pick others that have files for 0.8.

use std::{
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use bridge::{
    hytale::{
        HytaleContentKind, HytaleContentQuery, HytaleContentResults, HytaleContentSort, HytaleContentSource,
        HytaleModChange, HytaleModList, HytaleModUpdate, HytaleServerId, HytaleServerSummary,
    },
    message::{MessageToBackend, MessageToFrontend},
    quit::QuitCoordinator,
};
use schema::hytale;

const BETTERMAP: &str = "1430352";
/// BetterMap 1.3.10, its file for 0.7, which 1.3.11 for 0.8 updates.
const BETTERMAP_OLD: &str = "https://edge.forgecdn.net/files/9266/412/BetterMap-1.3.10.jar";
const HIDEARMOR: &str = "6853b918-36bb-4d02-9500-76385f73ddda";

fn jar(path: &Path, entries: &[(&str, &str)]) {
    use std::io::Write;
    let mut writer = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
    for (name, contents) in entries {
        writer.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
        writer.write_all(contents.as_bytes()).unwrap();
    }
    writer.finish().unwrap();
}

fn main() {
    let launcher_dir = std::env::temp_dir().join("pandora_hytale_content_smoke");
    _ = std::fs::remove_dir_all(&launcher_dir);
    let root = launcher_dir.join("games/hytale/servers/modded");
    let server_dir = root.join(hytale::GAME_DIR).join(hytale::SERVER_DIR);
    std::fs::create_dir_all(&server_dir).unwrap();
    jar(
        &server_dir.join(hytale::SERVER_JAR),
        &[("META-INF/MANIFEST.MF", "Manifest-Version: 1.0\r\nImplementation-Version: 0.8.1\r\n")],
    );
    std::fs::write(root.join(hytale::GAME_DIR).join(hytale::ASSETS_ZIP), b"assets").unwrap();
    std::fs::write(root.join("info_v1.json"), r#"{"game":"hytale"}"#).unwrap();
    let mods = server_dir.join("mods");
    println!("launcher dir: {}", launcher_dir.display());

    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    let helper = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    let (backend_recv, backend_handle, mut frontend_recv, frontend_handle) = bridge::handle::create_pair();
    let quit = QuitCoordinator::new(Box::new(|| {}));
    backend::start(runtime, launcher_dir.clone().into(), frontend_handle, backend_handle.clone(), backend_recv, quit);

    let servers: Arc<Mutex<Vec<HytaleServerSummary>>> = Arc::default();
    {
        let servers = servers.clone();
        helper.spawn(async move {
            while let Some(message) = frontend_recv.recv().await {
                if let MessageToFrontend::HytaleServersUpdated { servers: updated } = message {
                    *servers.lock().unwrap() = updated.to_vec();
                }
            }
        });
    }
    let start = Instant::now();
    let id: HytaleServerId = loop {
        if let Some(server) = servers.lock().unwrap().first() {
            break server.id;
        }
        assert!(start.elapsed() < Duration::from_secs(10), "the server wasn't listed");
        std::thread::sleep(Duration::from_millis(100));
    };

    let step = |label: &str| println!("\n== {label}");
    let search = |source, kind, sort, search: &str| -> HytaleContentResults {
        let (send, recv) = tokio::sync::oneshot::channel();
        let query = HytaleContentQuery {
            source,
            search: search.into(),
            kind,
            sort,
            page: 0,
        };
        backend_handle.send(MessageToBackend::SearchHytaleContent { query, channel: send });
        helper.block_on(recv).unwrap().unwrap()
    };
    let change = |change: HytaleModChange| -> Result<HytaleModList, Arc<str>> {
        let (send, recv) = tokio::sync::oneshot::channel();
        backend_handle.send(MessageToBackend::ChangeHytaleMods {
            id,
            change,
            channel: send,
        });
        helper.block_on(recv).unwrap()
    };
    let check = || -> Arc<[HytaleModUpdate]> {
        let (send, recv) = tokio::sync::oneshot::channel();
        backend_handle.send(MessageToBackend::CheckHytaleModUpdates { id, channel: send });
        helper.block_on(recv).unwrap().unwrap()
    };
    let files = || -> Vec<String> {
        let mut files: Vec<String> = std::fs::read_dir(&mods)
            .map(|dir| dir.flatten().map(|entry| entry.file_name().to_string_lossy().into_owned()).collect())
            .unwrap_or_default();
        files.sort();
        files
    };

    step("search both sites");
    let found = search(
        HytaleContentSource::Curseforge,
        HytaleContentKind::Mods,
        HytaleContentSort::Relevance,
        "BetterMap",
    );
    assert!(found.hits.iter().any(|hit| &*hit.project_id == BETTERMAP), "{:?}", found.hits);
    let hit = found.hits.iter().find(|hit| &*hit.project_id == BETTERMAP).unwrap();
    assert!(hit.page_url.starts_with("https://www.curseforge.com/hytale/mods/"), "{}", hit.page_url);
    println!("  CurseForge: {} hits, {} by {} ({})", found.total, hit.title, hit.authors, hit.page_url);
    let popular = search(HytaleContentSource::Curseforge, HytaleContentKind::Mods, HytaleContentSort::Downloads, "");
    assert_eq!(popular.hits.len() as u32, popular.page_size);
    for kind in HytaleContentSource::Modtale.kinds() {
        let found = search(HytaleContentSource::Modtale, *kind, HytaleContentSort::Downloads, "");
        assert!(!found.hits.is_empty(), "{kind:?}");
        println!("  Modtale {kind:?}: {} projects, first {}", found.total, found.hits[0].title);
    }
    let found = search(
        HytaleContentSource::Modtale,
        HytaleContentKind::Mods,
        HytaleContentSort::Relevance,
        "HideArmor",
    );
    assert!(found.hits.iter().any(|hit| &*hit.project_id == HIDEARMOR), "{:?}", found.hits);

    step("install one from each");
    let list = change(HytaleModChange::Install {
        source: HytaleContentSource::Curseforge,
        project_id: BETTERMAP.into(),
    })
    .unwrap();
    let bettermap = list.mods.iter().find(|installed| installed.file_name.starts_with("BetterMap")).unwrap();
    assert_eq!(&*bettermap.file_name, "BetterMap-1.3.11.jar", "the file for 0.8");
    let origin = bettermap.origin.as_ref().unwrap();
    assert_eq!((origin.source, &*origin.project_id), (HytaleContentSource::Curseforge, BETTERMAP));
    println!("  installed {} ({:?})", bettermap.file_name, bettermap.id);
    let list = change(HytaleModChange::Install {
        source: HytaleContentSource::Modtale,
        project_id: HIDEARMOR.into(),
    })
    .unwrap();
    let hidearmor = list.mods.iter().find(|installed| installed.file_name.starts_with("HideArmor")).unwrap();
    assert_eq!(&*hidearmor.file_name, "HideArmor-0.8.0-alpha.jar", "named without Modtale's UUID");
    assert_eq!(hidearmor.origin.as_ref().unwrap().source, HytaleContentSource::Modtale);
    println!("  installed {} ({:?})", hidearmor.file_name, hidearmor.id);
    let error = change(HytaleModChange::Install {
        source: HytaleContentSource::Curseforge,
        project_id: BETTERMAP.into(),
    })
    .unwrap_err();
    assert!(error.contains("already"), "{error}");
    println!("  refused twice: {error}");
    assert!(root.join("mod_origins.json").is_file());
    assert!(!files().iter().any(|name| name.starts_with(".pandora")), "{:?}", files());

    step("nothing to update");
    let updates = check();
    assert!(updates.is_empty(), "{updates:?}");

    step("an older file added by hand is found by fingerprint and updated");
    change(HytaleModChange::Remove {
        file_name: "BetterMap-1.3.11.jar".into(),
    })
    .unwrap();
    let downloads = launcher_dir.join("downloads");
    std::fs::create_dir_all(&downloads).unwrap();
    let old = downloads.join("BetterMap-1.3.10.jar");
    let bytes = helper
        .block_on(async { reqwest::get(BETTERMAP_OLD).await?.error_for_status()?.bytes().await })
        .unwrap();
    std::fs::write(&old, bytes).unwrap();
    let list = change(HytaleModChange::Add {
        paths: Arc::from([old]),
    })
    .unwrap();
    let added = list
        .mods
        .iter()
        .find(|installed| &*installed.file_name == "BetterMap-1.3.10.jar")
        .unwrap();
    assert!(added.origin.is_none(), "not known until it's checked");
    let updates = check();
    assert_eq!(updates.len(), 1, "{updates:?}");
    let update = &updates[0];
    assert_eq!(
        (&*update.file_name, update.source, &*update.project_id, &*update.file_id),
        ("BetterMap-1.3.10.jar", HytaleContentSource::Curseforge, BETTERMAP, "10226216")
    );
    println!("  found: {} -> {}", update.file_name, update.label);
    let list = change(HytaleModChange::Update {
        updates: updates.clone(),
    })
    .unwrap();
    let updated = list.mods.iter().find(|installed| installed.file_name.starts_with("BetterMap")).unwrap();
    assert_eq!(&*updated.file_name, "BetterMap-1.3.11.jar");
    assert!(updated.origin.is_some());
    assert_eq!(files(), ["BetterMap-1.3.11.jar", "HideArmor-0.8.0-alpha.jar"]);

    step("a Modtale mod is checked from Pandora's record");
    let origins_path = root.join("mod_origins.json");
    let mut origins: serde_json::Value = serde_json::from_slice(&std::fs::read(&origins_path).unwrap()).unwrap();
    assert_eq!(origins["files"]["HideArmor-0.8.0-alpha.jar"]["file"], "0.8.0");
    // As if 0.7.2 were installed
    origins["files"]["HideArmor-0.8.0-alpha.jar"]["file"] = "0.7.2".into();
    std::fs::write(&origins_path, serde_json::to_vec(&origins).unwrap()).unwrap();
    let updates = check();
    assert_eq!(updates.len(), 1, "{updates:?}");
    assert_eq!((&*updates[0].file_name, &*updates[0].file_id), ("HideArmor-0.8.0-alpha.jar", "0.8.0"));
    // Replacing a file with one of the same name
    change(HytaleModChange::Update { updates }).unwrap();
    assert_eq!(files(), ["BetterMap-1.3.11.jar", "HideArmor-0.8.0-alpha.jar"]);
    assert!(check().is_empty());

    step("removing a mod forgets where it came from");
    change(HytaleModChange::Remove {
        file_name: "HideArmor-0.8.0-alpha.jar".into(),
    })
    .unwrap();
    let origins: serde_json::Value = serde_json::from_slice(&std::fs::read(&origins_path).unwrap()).unwrap();
    assert!(origins["files"].get("HideArmor-0.8.0-alpha.jar").is_none(), "{origins}");
    assert!(origins["files"].get("BetterMap-1.3.11.jar").is_some(), "{origins}");

    println!("\nALL OK");
    _ = std::fs::remove_dir_all(&launcher_dir);
}
