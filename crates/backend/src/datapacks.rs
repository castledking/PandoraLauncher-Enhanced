//! Moving datapacks from an instance's datapacks folder into its worlds.
//!
//! Vanilla only reads datapacks from inside a world, so a client instance's `datapacks/` folder is
//! a library: nothing loads from it until a datapack is copied into a world. A world picks a new
//! datapack up the next time it's opened.

use std::path::Path;

use bridge::instance::{ContentFolder, InstanceID};

use crate::BackendState;

impl BackendState {
    pub fn add_datapack_to_world(&self, id: InstanceID, datapack: &Path, world: &Path) {
        let Some((datapacks_dir, saves_dir)) = self.instance_state.read().instances.get(id).map(|instance| {
            (instance.content_state[ContentFolder::Datapacks].path.clone(), instance.saves_path.clone())
        }) else {
            return;
        };

        match copy_to_world(datapack, &datapacks_dir, world, &saves_dir) {
            Ok((name, world)) => self.send.send_success(format!("Added {name} to {world}")),
            Err(error) => self.send.send_error(error),
        }
    }
}

/// Copies a datapack into a world, and says what both are called. Only ever from the instance's own
/// `datapacks_dir` into one of the worlds in its `saves_dir`.
pub fn copy_to_world(
    datapack: &Path,
    datapacks_dir: &Path,
    world: &Path,
    saves_dir: &Path,
) -> Result<(String, String), String> {
    let file_name = datapack.file_name().and_then(|name| name.to_str());
    let world_name = world.file_name().map(|name| name.to_string_lossy().into_owned());
    let (Some(file_name), Some(world_name), true) = (
        file_name,
        world_name,
        datapack.parent() == Some(datapacks_dir) && world.parent() == Some(saves_dir) && world.is_dir(),
    ) else {
        log::warn!("Refusing to copy {datapack:?} into {world:?}: not this instance's datapack and world");
        return Err("This datapack or world isn’t part of the instance.".into());
    };
    // A datapack switched off in the library still goes in switched on
    let target_name = file_name.strip_suffix(".disabled").unwrap_or(file_name);
    if matches!(target_name, "" | "." | "..") {
        return Err("Invalid datapack name.".into());
    }
    let target = world.join("datapacks").join(target_name);
    let result = std::fs::create_dir_all(world.join("datapacks")).and_then(|_| {
        if datapack.is_dir() {
            copy_dir(datapack, &target)
        } else {
            // A copy of its own, so the world keeps working if the library's is updated or removed
            crate::fs::copy_replace(datapack, &target, false)
        }
    });
    match result {
        Ok(()) => Ok((target_name.to_owned(), world_name)),
        Err(error) => {
            log::error!("Unable to copy {datapack:?} into {target:?}: {error}");
            Err(format!("Unable to add {target_name} to {world_name}: {error}"))
        },
    }
}

fn copy_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    for entry in walkdir::WalkDir::new(from) {
        let entry = entry.map_err(std::io::Error::other)?;
        let Ok(relative) = entry.path().strip_prefix(from) else {
            continue;
        };
        let target = to.join(relative);
        if entry.file_type().is_dir() {
            std::fs::create_dir_all(&target)?;
        } else if entry.file_type().is_file() {
            crate::fs::copy_replace(entry.path(), &target, false)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn a_world_keeps_its_own_enabled_copy_if_the_library_pack_disappears() {
        let home = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        let library = home.join("datapacks");
        let saves = home.join("saves");
        let world = saves.join("Test");
        fs::create_dir_all(&world).unwrap();
        fs::create_dir(&library).unwrap();
        let pack = library.join("test.zip.disabled");
        let installed = world.join("datapacks/test.zip");
        fs::write(&pack, "existing").unwrap();
        assert!(copy_to_world(&pack, &library, &home, &saves).is_err());
        copy_to_world(&pack, &library, &world, &saves).unwrap();
        fs::write(&pack, "different").unwrap();
        assert_eq!(fs::read_to_string(&installed).unwrap(), "existing");
        fs::remove_file(&pack).unwrap();
        assert!(copy_to_world(&pack, &library, &world, &saves).is_err());
        assert_eq!(fs::read_to_string(&installed).unwrap(), "existing");
        assert_eq!(fs::read_dir(world.join("datapacks")).unwrap().count(), 1);
        fs::remove_dir_all(home).unwrap();
    }
}
