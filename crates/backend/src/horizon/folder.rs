//! What is in a Horizon instance's own folder. Its worlds, servers, screenshots, packs and Java
//! mods are laid out the way Minecraft's are, so they're read by the same code. What Horizon's
//! browser installed is still left to its launcher.
use std::{
    collections::BTreeSet,
    hash::{DefaultHasher, Hash, Hasher},
    path::{Path, PathBuf},
    sync::Arc,
};

use bridge::{
    horizon::{Content, FolderRequest, FolderResponse, GAME_VERSION, SkylineMods, UNSORTED_MODS},
    install::InstallTarget,
    instance::{
        ContentFolder, ContentSummary, ContentUpdateContext, ContentUpdateStatus, InstanceContentSummary, InstanceID,
    },
    modal_action::ModalAction,
    safe_path::SafePath,
};
use schema::{auxiliary::AuxiliaryContentMeta, content_label::ContentLabelEdit, loader::Loader};
use ustr::Ustr;

use crate::{
    BackendState,
    instance::Instance,
    mod_metadata::{ContentUpdateAction, ContentUpdateKey, ModMetadataManager},
    server::sync::ModFolders,
};

/// The folders a kind of content can be in, with what Skyline sorts into each.
fn folders(home: &Path, kind: ContentFolder) -> Vec<(PathBuf, Option<SkylineMods>)> {
    if kind != ContentFolder::Mods {
        return vec![(folder_of(home, kind), None)];
    }
    let unsorted = UNSORTED_MODS.into_iter().map(|folder| (home.join(folder), None));
    unsorted
        .chain(SkylineMods::ALL.into_iter().map(|mods| (home.join(mods.folder()), Some(mods))))
        .collect()
}

/// Where new files of a kind go. A server's datapacks are its world's, and an instance has its own to
/// add to worlds.
pub fn folder_of(home: &Path, kind: ContentFolder) -> PathBuf {
    match kind {
        ContentFolder::Datapacks if is_server(home) => home.join(server_world(home)).join("datapacks"),
        kind => home.join(kind.folder_name()),
    }
}

fn is_server(home: &Path) -> bool {
    home.join("server.toml").is_file()
}

/// The folder of a server's world, which its `server.toml` names.
fn server_world(home: &Path) -> String {
    let settings = std::fs::read_to_string(home.join("server.toml")).unwrap_or_default();
    let settings: toml::Table = settings.parse().unwrap_or_default();
    let name = settings.get("world").and_then(|world| world.get("name")).and_then(|name| name.as_str());
    match name {
        Some(name) if SafePath::new(name).is_some_and(|safe| safe.as_str() == name) && !name.contains('/') => {
            name.into()
        },
        _ => "world".into(),
    }
}

/// Which mods are on, one `mod.<id>:true` to a line.
const MODS_FILE: &str = "horizon-mods.txt";

fn mods_on(settings: &str) -> Vec<String> {
    let on = |line: &str| Some(line.trim().strip_prefix("mod.")?.strip_suffix(":true")?.to_owned());
    settings.lines().filter_map(on).collect()
}

pub fn content(home: &Path, kind: ContentFolder, metadata: &Arc<ModMetadataManager>) -> Vec<Content> {
    let mut found = Vec::new();
    for (folder, sorted) in folders(home, kind) {
        let (loader, version) = match sorted {
            Some(mods) => (mods.loader(), mods.version()),
            None => (Loader::Vanilla, GAME_VERSION),
        };
        let summaries = Instance::load_content_all(&folder, kind, metadata.clone(), loader, Ustr::from(version));
        found.extend(summaries.into_iter().map(|mut summary| {
            // The same file can be in two of the folders, and each is a row of its own
            let mut hasher = DefaultHasher::new();
            (folder.strip_prefix(home).ok(), summary.filename_hash).hash(&mut hasher);
            summary.filename_hash = hasher.finish();
            if let Some(aux) = label_file(home, kind, &summary) {
                let aux: AuxiliaryContentMeta = crate::fs::read_json(&aux).unwrap_or_default();
                summary.label = aux.label;
            }
            let mut content = Content {
                path: summary.relative_path.to_path(&folder).into(),
                sorted,
                loader,
                version: version.into(),
                summary,
            };
            // Not sorted yet, but it can say which of them it'll be
            if kind == ContentFolder::Mods
                && sorted.is_none()
                && let Some(mods) =
                    SkylineMods::pending(&content.summary.content_summary.extra, &content.summary.filename)
            {
                (content.loader, content.version) = (mods.loader(), mods.version().into());
            }
            let key = ContentUpdateKey {
                hash: content.summary.content_summary.hash,
                loader: content.loader,
                version: content.version,
            };
            let status = metadata.updates.read().get(&key).map(ContentUpdateAction::to_status);
            let status = status.unwrap_or(ContentUpdateStatus::Unknown);
            content.summary.update = ContentUpdateContext::new(status, content.loader, content.version.as_str());
            content
        }));
    }
    found
}

/// Where the category and colour of a file are kept. Not beside it, as Skyline moves the mods.
fn label_file(home: &Path, kind: ContentFolder, summary: &InstanceContentSummary) -> Option<PathBuf> {
    let file = crate::fs::pandora_relative_aux_path_for_content(summary)?;
    Some(file.to_path(&home.join(".pandora").join(kind.folder_name())))
}

fn set_label(
    home: &Path,
    kind: ContentFolder,
    paths: &[Arc<Path>],
    edit: &ContentLabelEdit,
    metadata: &Arc<ModMetadataManager>,
) -> Result<(), String> {
    // Two builds of the same mod share a file, which is edited once
    let files: BTreeSet<PathBuf> = content(home, kind, metadata)
        .iter()
        .filter(|content| paths.contains(&content.path))
        .filter_map(|content| label_file(home, kind, &content.summary))
        .collect();
    for file in files {
        if let Some(folder) = file.parent() {
            std::fs::create_dir_all(folder).map_err(|error| error.to_string())?;
        }
        crate::fs::edit_aux_file(&file, |aux| edit.apply_local(&mut aux.label)).map_err(|error| error.to_string())?;
    }
    Ok(())
}

/// The kind of content a file is, going by the folder it's right inside of.
fn kind_of(home: &Path, path: &Path) -> Option<ContentFolder> {
    let kinds = [
        ContentFolder::Mods,
        ContentFolder::ResourcePacks,
        ContentFolder::Shaders,
        ContentFolder::Datapacks,
    ];
    let inside =
        |kind: &ContentFolder| folders(home, *kind).iter().any(|(folder, _)| path.parent() == Some(folder.as_path()));
    kinds.into_iter().find(inside)
}

/// A file as its label knows it, by its kind rather than by the folder Skyline or a server has it in.
fn label_path(home: &Path, path: &Path) -> Option<SafePath> {
    SafePath::from_std_path(&Path::new(kind_of(home, path)?.folder_name()).join(path.file_name()?))
}

/// Only files right inside one of the content folders are Pandora's to change.
fn check_content(home: &Path, path: &Path) -> Result<(), String> {
    if kind_of(home, path).is_some() && path.file_name().is_some() {
        Ok(())
    } else {
        Err("This file isn’t part of the instance.".into())
    }
}

/// Replacing a pack must never overwrite a different file, including a registry pack.
/// A same-name download is staged first so a failed copy leaves the original intact.
pub(crate) fn replace_pack(
    home: &Path,
    source: &Path,
    old: &Path,
    new: &Path,
    expected: &[u8; 20],
    previous: &ContentSummary,
    next: &ContentSummary,
) -> std::io::Result<()> {
    use std::{fs, io};
    if &previous.hash != expected || check_content(home, old).is_err() || old.parent() != new.parent() || !old.is_file()
    {
        return Err(io::Error::other("The original Horizon pack is no longer available."));
    }
    let staged = if old == new {
        new.with_file_name(format!(".{}.tmp", uuid::Uuid::new_v4()))
    } else {
        new.to_owned()
    };
    let mut input = fs::File::open(source)?;
    let mut output = fs::File::create_new(&staged)?;
    let result = io::copy(&mut input, &mut output);
    drop(output);
    let result = result.and_then(|_| {
        if old == new {
            fs::rename(&staged, new)
        } else {
            fs::remove_file(old)
        }
    });
    if let Err(error) = result {
        _ = fs::remove_file(&staged);
        return Err(error);
    }

    // Horizon labels live under .pandora, separate from Minecraft's adjacent aux files.
    let label = |path: &Path, summary: &ContentSummary| {
        let path = label_path(home, path)?;
        let relative = crate::fs::pandora_relative_aux_path(&summary.id, &summary.name, &path)?;
        Some(relative.to_path(&home.join(".pandora")))
    };
    if let (Some(from), Some(to)) = (label(old, previous), label(new, next))
        && from != to
        && from.is_file()
        && !to.exists()
        && let Err(error) = fs::rename(&from, &to)
    {
        log::warn!("Unable to move Horizon label {from:?} to {to:?}: {error}");
    }
    Ok(())
}

fn set_enabled(path: &Path, enabled: bool) -> Result<(), String> {
    let name = path.file_name().and_then(|name| name.to_str()).ok_or("Invalid file name")?;
    let plain = name.strip_suffix(".disabled").unwrap_or(name);
    let target = path.with_file_name(if enabled {
        plain.to_owned()
    } else {
        format!("{plain}.disabled")
    });
    if target == path {
        return Ok(());
    }
    if target.exists() {
        return Err(format!("There’s already a file called {}.", target.display()));
    }
    std::fs::rename(path, target).map_err(|error| format!("{name}: {error}"))
}

fn delete(path: &Path) -> Result<(), String> {
    let result = if path.is_dir() && !path.is_symlink() {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    };
    result.map_err(|error| format!("{}: {error}", path.display()))
}

fn set_server_eula(home: &Path, accepted: bool) -> Result<(), String> {
    if !home.is_dir() {
        return Err("The server folder is no longer available.".into());
    }
    crate::server::set_eula(home, accepted).map_err(|error| error.to_string())
}

fn respond(
    backend: &Arc<BackendState>,
    home: &Path,
    request: FolderRequest,
    modal_action: &ModalAction,
) -> Result<FolderResponse, String> {
    let servers: PathBuf = home.join("servers.dat");
    Ok(match request {
        FolderRequest::Worlds => FolderResponse::Worlds(Instance::load_worlds_all(&home.join("saves"))),
        FolderRequest::Servers => FolderResponse::Servers(Instance::load_servers_all(
            &servers,
            backend,
            Ustr::from(GAME_VERSION),
            // Nothing is told when a server has answered: the page asks again meanwhile
            InstanceID::dangling(),
        )),
        FolderRequest::MoveServer { from, to } => {
            crate::instance::move_server(&servers, from, to)?;
            FolderResponse::Done
        },
        FolderRequest::Screenshots => {
            FolderResponse::Screenshots(Instance::load_screenshots_all(&home.join("screenshots")))
        },
        FolderRequest::DeleteScreenshot(path) => {
            if path.parent() != Some(home.join("screenshots").as_path()) {
                return Err("This screenshot isn’t part of the instance.".into());
            }
            delete(&path)?;
            FolderResponse::Done
        },
        FolderRequest::Content(kind) => {
            let mods = match kind {
                ContentFolder::Mods => std::fs::read_to_string(home.join(MODS_FILE)).unwrap_or_default(),
                _ => String::new(),
            };
            FolderResponse::Content {
                files: content(home, kind, &backend.mod_metadata_manager).into(),
                mods_on: mods_on(&mods).into(),
            }
        },
        FolderRequest::Identify(_) | FolderRequest::CheckUpdates(_) | FolderRequest::Update { .. } => {
            return Err("This isn’t done from here.".into());
        },
        FolderRequest::SetEnabled { paths, enabled } => {
            paths.iter().try_for_each(|path| check_content(home, path))?;
            paths.iter().try_for_each(|path| set_enabled(path, enabled))?;
            FolderResponse::Done
        },
        FolderRequest::DeleteContent(paths) => {
            paths.iter().try_for_each(|path| check_content(home, path))?;
            paths.iter().try_for_each(|path| delete(path))?;
            FolderResponse::Done
        },
        FolderRequest::Eula => FolderResponse::Eula(crate::server::eula_accepted(home)),
        FolderRequest::AcceptEula(accepted) => {
            set_server_eula(home, accepted)?;
            FolderResponse::Done
        },
        FolderRequest::PlanSync { instance } => {
            FolderResponse::SyncPlan(ModFolders::Skyline.plan(&instance, home)?.into())
        },
        FolderRequest::Sync { instance, mods } => {
            let (copied, removed) = ModFolders::Skyline.apply(&instance, home, &mods, modal_action)?;
            backend.send.send_success(format!("Synced mods: {copied} copied, {removed} removed"));
            FolderResponse::Done
        },
        FolderRequest::AddToWorld { datapacks, world } => {
            let (folder, saves) = (home.join(ContentFolder::Datapacks.folder_name()), home.join("saves"));
            for datapack in &datapacks {
                let (name, world) = crate::datapacks::copy_to_world(datapack, &folder, &world, &saves)?;
                backend.send.send_success(format!("Added {name} to {world}"));
            }
            FolderResponse::Done
        },
        FolderRequest::SetLabel { folder, paths, edit } => {
            set_label(home, folder, &paths, &edit, &backend.mod_metadata_manager)?;
            FolderResponse::Done
        },
        FolderRequest::SetProject { hashes, source } => {
            // By hash alone, so it needs none of Pandora's instances
            backend.set_content_project(InstanceID::dangling(), ContentFolder::Mods, &hashes, source);
            FolderResponse::Done
        },
    })
}

async fn files(backend: &Arc<BackendState>, home: &Arc<Path>, kind: ContentFolder) -> Result<Vec<Content>, String> {
    let (home, metadata) = (home.clone(), backend.mod_metadata_manager.clone());
    let files = tokio::task::spawn_blocking(move || content(&home, kind, &metadata)).await;
    files.map_err(|error| error.to_string())
}

pub async fn run(
    backend: Arc<BackendState>,
    home: Arc<Path>,
    request: FolderRequest,
    modal_action: &ModalAction,
) -> Result<FolderResponse, String> {
    if !home.is_absolute() {
        return Err("Invalid Horizon instance folder".into());
    }
    match request {
        FolderRequest::Identify(files) => {
            files.iter().try_for_each(|file| check_content(&home, &file.path))?;
            let summaries: Vec<_> = files.iter().map(|file| file.summary.clone()).collect();
            let found = crate::content_links::link_files(&backend, &files).await;
            crate::content_tags::after_content_loaded(&backend, &summaries);
            return Ok(FolderResponse::Identified(found));
        },
        FolderRequest::CheckUpdates(content) => {
            backend.check_updates(content, Default::default(), modal_action).await;
            return Ok(FolderResponse::Done);
        },
        FolderRequest::Update { folder, packs } => {
            let files: Vec<_> = files(&backend, &home, folder)
                .await?
                .into_iter()
                .filter(|file| {
                    file.summary.can_toggle
                        && packs
                            .iter()
                            .any(|(path, hash)| *path == file.path && *hash == file.summary.content_summary.hash)
                })
                .filter_map(|file| {
                    let path = file.instance_path(&home)?;
                    Some((file.summary, path, file.loader, file.version))
                })
                .collect();
            if files.len() != packs.len() {
                return Err("The selected packs changed. Check for updates again.".into());
            }
            let target = |expected| InstallTarget::ReplacePack {
                home: home.clone(),
                expected,
            };
            for install in backend.update_installs(target, &files) {
                backend.install_content(install, modal_action.clone()).await;
            }
            return Ok(FolderResponse::Done);
        },
        _ => {},
    }
    let modal = modal_action.clone();
    // Reading a server list starts asking the servers, which needs the runtime this is on
    tokio::task::spawn_blocking(move || respond(&backend, &home, request, &modal))
        .await
        .map_err(|error| error.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;
    use bridge::instance::UNKNOWN_CONTENT_SUMMARY;
    use std::fs;

    #[test]
    fn server_datapacks_follow_the_configured_world_while_instance_packs_stay_in_the_library() {
        let home = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        fs::create_dir(&home).unwrap();
        let folder = || folder_of(&home, ContentFolder::Datapacks);
        assert_eq!(folder(), home.join("datapacks"));
        fs::write(home.join("server.toml"), "[world]\nname = 'My World'").unwrap();
        assert_eq!(folder(), home.join("My World/datapacks"));
        fs::write(home.join("server.toml"), "[world]\nname = '../Other'").unwrap();
        assert_eq!(folder(), home.join("world/datapacks"));
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn eula_changes_require_an_existing_folder_and_report_write_errors() {
        let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        assert!(set_server_eula(&dir, true).is_err());
        assert!(!dir.exists());
        fs::create_dir(&dir).unwrap();
        set_server_eula(&dir, true).unwrap();
        assert!(crate::server::eula_accepted(&dir));
        set_server_eula(&dir, false).unwrap();
        assert!(!crate::server::eula_accepted(&dir));
        fs::remove_file(dir.join("eula.txt")).unwrap();
        fs::create_dir(dir.join("eula.txt")).unwrap();
        assert!(set_server_eula(&dir, true).is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn updating_a_pack_does_not_overwrite_a_neighbour_or_recreate_a_missing_pack() {
        let home = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        let folder = home.join("resourcepacks");
        fs::create_dir_all(&folder).unwrap();
        let old = folder.join("v1.zip");
        let new = folder.join("v2.zip");
        let source = home.join("download");
        fs::write(&source, "new").unwrap();
        fs::write(&old, "original").unwrap();
        fs::write(&new, "registry").unwrap();
        let update =
            || replace_pack(&home, &source, &old, &new, &[0; 20], &UNKNOWN_CONTENT_SUMMARY, &UNKNOWN_CONTENT_SUMMARY);
        assert!(update().is_err());
        assert_eq!(fs::read(&old).unwrap(), b"original");
        assert_eq!(fs::read(&new).unwrap(), b"registry");
        fs::remove_file(&old).unwrap();
        fs::remove_file(&new).unwrap();
        assert!(update().is_err());
        assert!(!new.exists());
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn changing_a_pack_during_download_cancels_the_replacement() {
        let home = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        let folder = home.join("resourcepacks");
        fs::create_dir_all(&folder).unwrap();
        let old = folder.join("pack.zip");
        let source = home.join("download");
        fs::write(&old, "changed").unwrap();
        fs::write(&source, "new").unwrap();
        let replace = |expected| {
            replace_pack(&home, &source, &old, &old, expected, &UNKNOWN_CONTENT_SUMMARY, &UNKNOWN_CONTENT_SUMMARY)
        };
        assert!(replace(&[1; 20]).is_err());
        assert_eq!(fs::read(&old).unwrap(), b"changed");
        replace(&[0; 20]).unwrap();
        assert_eq!(fs::read(&old).unwrap(), b"new");
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn disabled_shader_keeps_its_horizon_label_when_changing_version() {
        let home = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        let folder = home.join("shaderpacks");
        let labels = home.join(".pandora/shaderpacks");
        fs::create_dir_all(&folder).unwrap();
        fs::create_dir_all(&labels).unwrap();
        let source = home.join("download");
        let old = folder.join("v1.zip.disabled");
        let new = folder.join("v2.zip.disabled");
        fs::write(&source, "new").unwrap();
        fs::write(&old, "previous").unwrap();
        fs::write(labels.join(".v1.zip.aux.json"), "label").unwrap();
        replace_pack(&home, &source, &old, &new, &[0; 20], &UNKNOWN_CONTENT_SUMMARY, &UNKNOWN_CONTENT_SUMMARY).unwrap();
        assert_eq!(fs::read(&new).unwrap(), b"new");
        assert!(!old.exists());
        assert_eq!(fs::read(labels.join(".v2.zip.aux.json")).unwrap(), b"label");
        assert!(!labels.join(".v1.zip.aux.json").exists());
        assert!(
            replace_pack(&home, &old, &new, &new, &[0; 20], &UNKNOWN_CONTENT_SUMMARY, &UNKNOWN_CONTENT_SUMMARY)
                .is_err()
        );
        assert_eq!(fs::read(&new).unwrap(), b"new");
        fs::remove_dir_all(home).unwrap();
    }
}
