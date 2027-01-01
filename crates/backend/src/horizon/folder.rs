//! What is in a Horizon instance's own folder. Its worlds, servers, screenshots and packs are laid out
//! the way Minecraft's are, so they're read by the same code. Its mods are left to its launcher.
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use bridge::{
    horizon::{Content, FolderRequest, FolderResponse},
    install::InstallTarget,
    instance::{ContentFolder, InstanceContentSummary, InstanceID, InstancePath},
    modal_action::ModalAction,
    safe_path::SafePath,
};
use schema::{auxiliary::AuxiliaryContentMeta, content_label::ContentLabelEdit, loader::Loader};
use ustr::Ustr;

use crate::{BackendState, instance::Instance, mod_metadata::ModMetadataManager};

/// The Minecraft version Horizon is, which its servers are asked as.
const GAME_VERSION: &str = "26.3";

/// The kinds of content that are files here.
const PACKS: [ContentFolder; 2] = [ContentFolder::ResourcePacks, ContentFolder::Shaders];

/// Which mods are on, one `mod.<id>:true` to a line.
const MODS_FILE: &str = "horizon-mods.txt";

fn mods_on(settings: &str) -> Vec<String> {
    let on = |line: &str| Some(line.trim().strip_prefix("mod.")?.strip_suffix(":true")?.to_owned());
    settings.lines().filter_map(on).collect()
}

fn content(home: &Path, kind: ContentFolder, metadata: &Arc<ModMetadataManager>) -> Vec<Content> {
    if !PACKS.contains(&kind) {
        return Vec::new();
    }
    let folder = home.join(kind.folder_name());
    let version = Ustr::from(GAME_VERSION);
    let summaries = Instance::load_content_all(&folder, kind, metadata.clone(), Loader::Vanilla, version);
    let files = summaries.into_iter().map(|mut summary| {
        if let Some(aux) = label_file(home, kind, &summary) {
            let aux: AuxiliaryContentMeta = crate::fs::read_json(&aux).unwrap_or_default();
            summary.label = aux.label;
        }
        Content {
            path: summary.relative_path.to_path(&folder).into(),
            summary,
        }
    });
    files.collect()
}

/// Where the category and colour of a file are kept, out of the way of the game.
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
    for content in content(home, kind, metadata) {
        if !paths.contains(&content.path) {
            continue;
        }
        let Some(file) = label_file(home, kind, &content.summary) else {
            continue;
        };
        if let Some(folder) = file.parent() {
            std::fs::create_dir_all(folder).map_err(|error| error.to_string())?;
        }
        crate::fs::edit_aux_file(&file, |aux| edit.apply_local(&mut aux.label)).map_err(|error| error.to_string())?;
    }
    Ok(())
}

/// Only files right inside one of the pack folders are Pandora's to change.
fn check_content(home: &Path, path: &Path) -> Result<(), String> {
    let known = PACKS.iter().any(|kind| path.parent() == Some(home.join(kind.folder_name()).as_path()));
    if known && path.file_name().is_some() {
        Ok(())
    } else {
        Err("This file isn’t part of the instance.".into())
    }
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

fn respond(backend: &Arc<BackendState>, home: &Path, request: FolderRequest) -> Result<FolderResponse, String> {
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
            std::fs::remove_file(&path).map_err(|error| format!("{}: {error}", path.display()))?;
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
        FolderRequest::SetProject { hashes, source } => {
            // By hash alone, so it needs none of Pandora's instances
            backend.set_content_project(InstanceID::dangling(), ContentFolder::Mods, &hashes, source);
            FolderResponse::Done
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
        FolderRequest::SetLabel { folder, paths, edit } => {
            set_label(home, folder, &paths, &edit, &backend.mod_metadata_manager)?;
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
    let version = Ustr::from(GAME_VERSION);
    match request {
        FolderRequest::Identify(kind) => {
            let files = files(&backend, &home, kind).await?;
            let summaries: Vec<_> = files.iter().map(|file| file.summary.clone()).collect();
            let found = crate::content_links::link_files(&backend, &files).await;
            crate::content_tags::after_content_loaded(&backend, &summaries);
            return Ok(FolderResponse::Identified(found));
        },
        FolderRequest::CheckUpdates(kind) => {
            let files = files(&backend, &home, kind).await?;
            let content = files.iter().map(|file| (file.summary.content_summary.clone(), Loader::Vanilla, version));
            backend.check_updates(content.collect(), Default::default(), modal_action).await;
            return Ok(FolderResponse::Done);
        },
        FolderRequest::Update { folder, paths } => {
            let files: Vec<_> = files(&backend, &home, folder)
                .await?
                .into_iter()
                .filter(|file| paths.contains(&file.path))
                .filter_map(|file| {
                    let path = SafePath::from_std_path(file.path.strip_prefix(&home).ok()?)?;
                    Some((file.summary, InstancePath::InDotMinecraft(path), Loader::Vanilla, version))
                })
                .collect();
            for install in backend.update_installs(InstallTarget::Folder(home.clone()), &files) {
                backend.install_content(install, modal_action.clone()).await;
            }
            return Ok(FolderResponse::Done);
        },
        _ => {},
    }
    // Reading a server list starts asking the servers, which needs the runtime this is on
    tokio::task::spawn_blocking(move || respond(&backend, &home, request))
        .await
        .map_err(|error| error.to_string())?
}
