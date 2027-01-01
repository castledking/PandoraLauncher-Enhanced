use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Arc,
};

use bridge::{
    horizon::{SkylineMods, UNSORTED_MODS},
    instance::{ContentFolder, InstanceID},
    message::MessageToFrontend,
    modal_action::{ModalAction, ProgressTrackerFinishType},
    server_sync::{ServerSyncPlan, ServerSyncSide, SyncableMod},
};

use crate::BackendState;

/// Mods that are client-only but don't say so in their metadata. Forge in particular has no
/// reliable side declaration, so without a list like this a generated server would be handed
/// rendering mods it can't load.
const KNOWN_CLIENT_ONLY: &[&str] = &[
    "sodium",
    "iris",
    "oculus",
    "optifine",
    "embeddium",
    "rubidium",
    "indium",
    "lithium-fabric-client",
    "entityculling",
    "modernfix-client",
    "immediatelyfast",
    "reeses-sodium-options",
    "sodium-extra",
    "moreculling",
    "betterf3",
    "zoomify",
    "lambdynamiclights",
    "continuity",
    "iceberg",
    "controlling",
    "modmenu",
    "dynamic-fps",
    "enhanced-block-entities",
    "cull-less-leaves",
    "ferrite-core-client",
    "borderless-mining",
    "fabrishot",
    "capes",
    "skinlayers3d",
    "3dskinlayers",
    "notenoughanimations",
    "eating-animation",
    "visuality",
    "particle-rain",
    "ambientsounds",
    "soundphysics",
    "presencefootsteps",
    "drippyloadingscreen",
    "legendarytooltips",
    "appleskin-client",
    "jei-client",
    "wthit-client",
    "emi",
    "xaeros_minimap",
    "xaerobetterpvp",
    "journeymap",
    "replaymod",
    "distanthorizons",
];

impl BackendState {
    /// Resolve the exact server artifacts through Modrinth before creating anything.
    /// Never redistribute local jars, and don't silently substitute the latest release.
    pub(crate) async fn matching_client(
        self: &Arc<Self>,
        id: InstanceID,
    ) -> Result<bridge::install::ContentInstall, String> {
        use crate::metadata::items::{ModrinthProjectMetadataItem, ModrinthVersionsFromHashesMetadataItem};
        use bridge::install::{ContentDownload, ContentInstall, ContentInstallFile, ContentInstallPath, InstallTarget};
        use schema::{
            content::{ContentInstallReason, ContentSource},
            modrinth::{
                ModrinthDependencyType, ModrinthProjectRequest, ModrinthSideRequirement,
                ModrinthVersionsFromHashesRequest,
            },
            server::ServerPlatform,
        };
        let (name, configuration, dir) = {
            let mut state = self.instance_state.write();
            let instance = state.instances.get_mut(id).ok_or("Server not found")?;
            if !instance.processes.is_empty() {
                return Err("Stop the server before matching its mods".into());
            }
            (
                instance.name,
                instance.configuration.get().clone(),
                instance.content_state[ContentFolder::Mods].path.clone(),
            )
        };
        let server = configuration
            .server
            .filter(|s| s.platform == ServerPlatform::Babric && s.active_custom_jar().is_none())
            .ok_or("Select a managed Babric server")?;
        let mods = tokio::task::spawn_blocking(move || {
            let mut mods = Vec::new();
            for (filename, path) in try_read_mod_dir(&dir)? {
                if read_fabric_environment(&path) == Some(ServerSyncSide::ServerOnly) {
                    continue;
                }
                let hash = crate::fs::get_sha1_hash(&path)?;
                mods.push((filename, hash));
            }
            Ok::<_, std::io::Error>(mods)
        })
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())?;
        let mut files = Vec::new();

        if !mods.is_empty() {
            let request = ModrinthVersionsFromHashesRequest {
                algorithm: "sha1".into(),
                hashes: mods.iter().map(|(_, hash)| hex::encode(hash).into()).collect(),
            };
            let results = self
                .meta
                .fetch(ModrinthVersionsFromHashesMetadataItem(&request))
                .await
                .map_err(|e| e.to_string())?;
            let mut versions = BTreeMap::new();
            for (filename, sha1) in mods {
                let hash: Arc<str> = hex::encode(sha1).into();
                let version = results
                    .0
                    .get(&hash)
                    .and_then(Option::as_ref)
                    .ok_or_else(|| format!("Cannot verify {filename} on Modrinth. No client was created."))?;
                let project = self
                    .meta
                    .fetch(ModrinthProjectMetadataItem(&ModrinthProjectRequest {
                        project_id: version.project_id.clone(),
                    }))
                    .await
                    .map_err(|e| e.to_string())?;
                if project.client_side == Some(ModrinthSideRequirement::Unsupported) {
                    continue;
                }
                let file = version
                    .files
                    .iter()
                    .find(|file| file.hashes.sha1 == hash)
                    .ok_or_else(|| format!("Missing exact artifact for {filename}"))?;
                if versions.insert(version.project_id.clone(), version).is_some() {
                    return Err(format!("Duplicate project for {filename}"));
                }
                files.push(ContentInstallFile {
                    replace_old: None,
                    path: ContentInstallPath::automatic(),
                    download: ContentDownload::Url {
                        url: file.url.clone(),
                        sha1,
                        size: file.size,
                    },
                    content_source: ContentSource::ModrinthProject {
                        project_id: version.project_id.clone(),
                    },
                    reason: ContentInstallReason::Standalone,
                });
            }
            for version in versions.values() {
                for dep in version
                    .dependencies
                    .iter()
                    .flatten()
                    .filter(|d| d.dependency_type == ModrinthDependencyType::Required)
                {
                    if (dep.project_id.is_none() && dep.version_id.is_none())
                        || !versions.values().any(|v| {
                            dep.project_id.as_ref().is_none_or(|p| *p == v.project_id)
                                && dep.version_id.as_ref().is_none_or(|id| *id == v.id)
                        })
                    {
                        return Err(format!("Cannot match a required dependency of {} exactly", version.project_id));
                    }
                }
            }
        }
        Ok(ContentInstall {
            target: InstallTarget::NewInstance {
                name: Some(format!("{name} Client").into()),
                group: configuration.group,
                icon: None,
                loader_version: configuration.preferred_loader_version.or(server.build),
            },
            loader: configuration.loader,
            minecraft_version: configuration.minecraft_version,
            files: files.into(),
        })
    }

    /// Works out what a server's `mods/` folder would need in order to match a client instance.
    ///
    /// Nothing is copied here. The plan is handed to the UI so the user can see what was detected
    /// and untick anything they disagree with, because side detection can only ever be a good
    /// guess: Fabric mods declare their side, Forge mods generally don't.
    pub fn plan_server_sync(self: &Arc<Self>, server_id: InstanceID, client_id: InstanceID) -> Option<ServerSyncPlan> {
        let mut state = self.instance_state.write();

        let (client_mods_dir, client_name, client_version, client_loader) = {
            let client = state.instances.get_mut(client_id)?;
            let configuration = client.configuration.get();
            (
                client.content_state[ContentFolder::Mods].path.clone(),
                client.name,
                configuration.minecraft_version,
                configuration.loader,
            )
        };

        let (server_mods_dir, server_name, server_version, server_loader) = {
            let server = state.instances.get_mut(server_id)?;
            let configuration = server.configuration.get();
            (
                server.content_state[ContentFolder::Mods].path.clone(),
                server.name,
                configuration.minecraft_version,
                configuration.loader,
            )
        };

        drop(state);

        let client_mods = read_mod_dir(&client_mods_dir);
        let server_mods = read_mod_dir(&server_mods_dir);

        let mods = compare_mods(&in_folder("", client_mods), &in_folder("", server_mods));

        Some(ServerSyncPlan {
            server_id,
            client_id,
            server_name: server_name.as_str().into(),
            client_name: client_name.as_str().into(),
            version_mismatch: (client_version != server_version)
                .then(|| format!("{client_version} -> {server_version}").into()),
            loader_mismatch: (client_loader != server_loader)
                .then(|| format!("{} -> {}", client_loader.pretty_name(), server_loader.pretty_name()).into()),
            mods,
        })
    }

    /// Applies a sync plan: copies in the selected mods the server is missing, and removes the
    /// selected mods that only exist on the server.
    ///
    /// Copies go through `fastcopy`, so a mod shared between a client instance and its server
    /// costs no extra disk space on filesystems that support reflinks or hard links.
    pub async fn apply_server_sync(self: &Arc<Self>, plan: ServerSyncPlan, modal_action: ModalAction) {
        let state = self.instance_state.read();
        let Some(server) = state.instances.get(plan.server_id) else {
            modal_action.set_finished_with_error("Unable to find that server".into());
            return;
        };
        let Some(client) = state.instances.get(plan.client_id) else {
            modal_action.set_finished_with_error("Unable to find that instance".into());
            return;
        };

        if !server.processes.is_empty() {
            modal_action.set_finished_with_error("Stop the server before syncing its mods".into());
            return;
        }

        let server_mods_dir = server.content_state[ContentFolder::Mods].path.to_path_buf();
        let client_mods_dir = client.content_state[ContentFolder::Mods].path.to_path_buf();
        drop(state);

        _ = std::fs::create_dir_all(&server_mods_dir);

        let (copied, removed) = sync_mods(&client_mods_dir, &server_mods_dir, &plan.mods, &modal_action);

        // Record the pairing so the server page can offer to sync again later
        if let Some(instance) = self.instance_state.write().instances.get_mut(plan.server_id) {
            let client_name = plan.client_name.clone();
            instance.configuration.modify(|cfg| {
                if let Some(server) = &mut cfg.server {
                    server.linked_instance = Some(client_name.clone());
                }
            });
            self.send.send(instance.create_modify_message());
        }

        modal_action.set_finished();

        self.send.send_success(format!("Synced mods: {copied} copied, {removed} removed"));
        self.send.send(MessageToFrontend::Refresh);

        tokio::task::spawn(crate::instance::Instance::load_content(self.clone(), plan.server_id, ContentFolder::Mods));
    }
}

/// A mod by the folder it's in and its name.
pub(crate) type ModFile = (&'static str, Arc<str>, PathBuf);

fn in_folder(folder: &'static str, mods: BTreeMap<Arc<str>, PathBuf>) -> Vec<ModFile> {
    mods.into_iter().map(|(filename, path)| (folder, filename, path)).collect()
}

/// The mods in each of the folders a Horizon instance or server has them in.
pub(crate) fn horizon_mods(home: &Path) -> Vec<ModFile> {
    let folders = UNSORTED_MODS.into_iter().chain(SkylineMods::ALL.map(SkylineMods::folder));
    folders.flat_map(|folder| in_folder(folder, read_mod_dir(&home.join(folder)))).collect()
}

/// What a server's mods need in order to match a client's.
pub(crate) fn compare_mods(client: &[ModFile], server: &[ModFile]) -> Arc<[SyncableMod]> {
    // One that's still to be sorted can be any of those of that name
    let same = |a: &ModFile, b: &ModFile| {
        a.1 == b.1 && (a.0 == b.0 || UNSORTED_MODS.contains(&a.0) || UNSORTED_MODS.contains(&b.0))
    };
    let mut mods = Vec::new();
    for entry in client {
        let (folder, filename, path) = entry;
        let side = detect_mod_side(path);
        let there = server.iter().find(|other| same(entry, other));
        mods.push(SyncableMod {
            filename: filename.clone(),
            folder,
            server_folder: there.map_or(folder, |there| there.0),
            side,
            // Client-only mods start unticked; the user can override
            selected: side != ServerSyncSide::ClientOnly,
            already_on_server: there.is_some(),
            only_on_server: false,
        });
    }
    // Mods the server has that the client doesn't, which syncing would remove
    for entry in server.iter().filter(|entry| !client.iter().any(|other| same(entry, other))) {
        mods.push(SyncableMod {
            filename: entry.1.clone(),
            folder: entry.0,
            server_folder: entry.0,
            side: ServerSyncSide::Unknown,
            selected: true,
            already_on_server: true,
            only_on_server: true,
        });
    }
    mods.sort_by(|a, b| a.filename.cmp(&b.filename));
    mods.into()
}

/// Copies and removes the selected mods, and says how many of each.
pub(crate) fn sync_mods(client: &Path, server: &Path, mods: &[SyncableMod], modal: &ModalAction) -> (usize, usize) {
    let tracker = modal.push_tracker("Syncing mods".into());
    tracker.set_total(mods.len());
    let (mut copied, mut removed) = (0, 0);
    for entry in mods {
        tracker.add_count(1);
        if !entry.selected {
            continue;
        }
        let folder = server.join(entry.server_folder);
        let target = folder.join(&*entry.filename);
        if entry.only_on_server {
            if std::fs::remove_file(&target).is_ok() {
                removed += 1;
            }
            continue;
        }
        let source = client.join(entry.folder).join(&*entry.filename);
        if !source.is_file() {
            continue;
        }
        _ = std::fs::create_dir_all(&folder);
        match crate::fs::fastcopy(&source, &target, true, true) {
            Ok(()) => copied += 1,
            Err(err) => log::error!("Unable to sync {:?}: {err}", entry.filename),
        }
    }
    tracker.set_finished(ProgressTrackerFinishType::Normal);
    (copied, removed)
}

fn read_mod_dir(dir: &Path) -> BTreeMap<Arc<str>, PathBuf> {
    try_read_mod_dir(dir).unwrap_or_default()
}

fn try_read_mod_dir(dir: &Path) -> std::io::Result<BTreeMap<Arc<str>, PathBuf>> {
    let mut mods = BTreeMap::new();
    let entries = match std::fs::read_dir(dir) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(mods),
        other => other?,
    };
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        if !path.metadata()?.is_file() {
            continue;
        }
        // `.disabled` mods are deliberately switched off, so they aren't part of the mod set
        if path.extension().is_none_or(|extension| extension != "jar") {
            continue;
        }
        let Some(filename) = path.file_name().map(|name| name.to_string_lossy().into_owned()) else {
            continue;
        };
        mods.insert(filename.into(), path);
    }

    Ok(mods)
}

/// Guesses which side a mod jar belongs on.
///
/// Fabric mods declare this in `fabric.mod.json`, which is authoritative. Forge and NeoForge have
/// no equivalent, so the only signal left is the name, which is why the result is presented to the
/// user for confirmation rather than acted on silently.
fn detect_mod_side(path: &Path) -> ServerSyncSide {
    if let Some(side) = read_fabric_environment(path) {
        return side;
    }

    let stem = path
        .file_stem()
        .map(|stem| stem.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let normalized = stem.replace(['_', ' '], "-");

    for known in KNOWN_CLIENT_ONLY {
        // Matches "sodium-fabric-0.5.11" for "sodium" without matching unrelated names that
        // merely contain the word
        if normalized == *known
            || normalized.starts_with(&format!("{known}-"))
            || normalized.starts_with(&format!("{known}+"))
        {
            return ServerSyncSide::ClientOnly;
        }
    }

    if crate::KNOWN_SHADER_MODS.iter().any(|shader_mod| normalized.starts_with(shader_mod)) {
        return ServerSyncSide::ClientOnly;
    }

    ServerSyncSide::Unknown
}

fn read_fabric_environment(path: &Path) -> Option<ServerSyncSide> {
    #[derive(serde::Deserialize)]
    struct Environment {
        id: Option<String>,
        environment: Option<String>,
    }

    let file = std::fs::File::open(path).ok()?;
    let mut archive = zip::ZipArchive::new(file).ok()?;
    let entry = archive.by_name("fabric.mod.json").ok()?;
    let parsed: Environment = serde_json::from_reader(entry).ok()?;

    match parsed.environment?.as_str() {
        "client" => Some(ServerSyncSide::ClientOnly),
        "server" => Some(ServerSyncSide::ServerOnly),
        // These Beta mods declare "*" but their projects require the client.
        "*" if matches!(parsed.id.as_deref(), Some("betalan" | "modmenu")) => Some(ServerSyncSide::ClientOnly),
        "*" => Some(ServerSyncSide::Both),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::{io::Write, path::PathBuf};

    use bridge::server_sync::ServerSyncSide;

    use super::{detect_mod_side, read_mod_dir};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("pandora_server_sync_{name}"));
            _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn jar(&self, name: &str, fabric_mod_json: Option<&str>) -> PathBuf {
            let path = self.0.join(name);
            let mut zip = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
            let options = zip::write::SimpleFileOptions::default();
            if let Some(json) = fabric_mod_json {
                zip.start_file("fabric.mod.json", options).unwrap();
                zip.write_all(json.as_bytes()).unwrap();
            } else {
                zip.start_file("META-INF/MANIFEST.MF", options).unwrap();
                zip.write_all(b"Manifest-Version: 1.0\n").unwrap();
            }
            zip.finish().unwrap();
            path
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn fabric_environment_is_authoritative() {
        let dir = TempDir::new("environment");
        let client = dir.jar("a.jar", Some(r#"{"id":"a","version":"1","environment":"client"}"#));
        let server = dir.jar("b.jar", Some(r#"{"id":"b","version":"1","environment":"server"}"#));
        let both = dir.jar("c.jar", Some(r#"{"id":"c","version":"1","environment":"*"}"#));
        // Declared as both, even though the name looks like a known client mod
        let named = dir.jar("sodium-fabric-0.6.0.jar", Some(r#"{"id":"sodium","version":"1","environment":"*"}"#));

        assert_eq!(detect_mod_side(&client), ServerSyncSide::ClientOnly);
        assert_eq!(detect_mod_side(&server), ServerSyncSide::ServerOnly);
        assert_eq!(detect_mod_side(&both), ServerSyncSide::Both);
        assert_eq!(detect_mod_side(&named), ServerSyncSide::Both);
    }

    #[test]
    fn falls_back_to_known_client_mod_names() {
        let dir = TempDir::new("names");
        let sodium = dir.jar("sodium-neoforge-0.6.0.jar", None);
        let iris = dir.jar("iris-1.8.0+1.21.1.jar", None);
        let jei = dir.jar("jei-1.21.1-neoforge-19.0.0.jar", None);
        // Must not match just because the name starts with a known mod's name
        let lookalike = dir.jar("sodiumcore-1.0.jar", None);

        assert_eq!(detect_mod_side(&sodium), ServerSyncSide::ClientOnly);
        assert_eq!(detect_mod_side(&iris), ServerSyncSide::ClientOnly);
        assert_eq!(detect_mod_side(&jei), ServerSyncSide::Unknown);
        assert_eq!(detect_mod_side(&lookalike), ServerSyncSide::Unknown);
    }

    #[test]
    fn disabled_mods_are_not_part_of_the_mod_set() {
        let dir = TempDir::new("disabled");
        dir.jar("enabled.jar", None);
        dir.jar("switched-off.jar.disabled", None);
        std::fs::write(dir.0.join("notes.txt"), b"not a mod").unwrap();

        let mods = read_mod_dir(&dir.0);
        assert_eq!(mods.keys().map(|name| &**name).collect::<Vec<_>>(), vec!["enabled.jar"]);
    }
}
