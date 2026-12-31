//! What is in a Horizon instance's own folder. Its worlds, servers and screenshots are laid out the
//! way Minecraft's are, so they're read by the same code.
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use bridge::{
    horizon::{FolderRequest, FolderResponse},
    instance::InstanceID,
};
use ustr::Ustr;

use crate::{BackendState, instance::Instance};

/// The Minecraft version Horizon is, which its servers are asked as.
const GAME_VERSION: &str = "26.3";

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
    })
}

pub async fn run(
    backend: Arc<BackendState>,
    home: Arc<Path>,
    request: FolderRequest,
) -> Result<FolderResponse, String> {
    if !home.is_absolute() {
        return Err("Invalid Horizon instance folder".into());
    }
    // Reading a server list starts asking the servers, which needs the runtime this is on
    tokio::task::spawn_blocking(move || respond(&backend, &home, request))
        .await
        .map_err(|error| error.to_string())?
}
