use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, atomic::Ordering},
    time::{Duration, Instant},
};

use bridge::{
    instance::InstanceID,
    message::MessageToFrontend,
    modal_action::{ModalAction, ProgressTracker},
};
use uuid::Uuid;
use walkdir::WalkDir;

use crate::{BackendState, BackendStateInstances, WatchTarget};

impl BackendState {
    pub(crate) fn delete_instance(self: &Arc<Self>, id: InstanceID) {
        let mut state = self.instance_state.write();
        let Some(instance) = state.instances.get_mut(id) else {
            return;
        };
        if instance.delete_when_stopped.is_some() {
            return;
        }

        let action = ModalAction::default();
        self.send.send(MessageToFrontend::InstanceDeletionStarted {
            name: instance.name,
            action: action.clone(),
        });

        if instance.is_stopped() {
            self.begin_instance_deletion(&mut state, id, action);
        } else {
            // Windows won't let us move or remove files the game still has open.
            action.push_tracker("Waiting for the instance to stop…".into());
            instance.delete_when_stopped = Some(action);
            self.kill_instance(instance);
        }
    }

    pub(crate) fn begin_instance_deletion(
        self: &Arc<Self>,
        state: &mut BackendStateInstances,
        id: InstanceID,
        action: ModalAction,
    ) {
        let Some(instance) = state.instances.get_mut(id) else {
            action.set_finished();
            return;
        };
        let path = instance.root_path.clone();

        // Retire the watched path before the move so its rename event can't turn
        // the hidden staging directory into a new instance.
        let mut watching = self.file_watching.write();
        watching.unwatch_instance(id, &path);
        let staging = stage_instance(&path);
        if staging.is_err() {
            watching.watch_filesystem(path.clone(), WatchTarget::InstanceDir { id });
            instance.rewatch_directories(&mut watching);
        }
        drop(watching);

        let staging = match staging {
            Ok(staging) => staging,
            Err(err) => {
                action.set_finished_with_error(format!("Could not move {} for deletion: {err}", path.display()).into());
                return;
            },
        };

        state.instances.remove(id);
        self.send.send(MessageToFrontend::InstanceDeleted { id });

        let Some(staging) = staging else {
            // An external deletion may have already removed the folder.
            action.set_finished();
            return;
        };

        action.clear_trackers();
        let progress = action.push_tracker("Counting files…".into());
        self.active_instance_deletions.fetch_add(1, Ordering::Relaxed);
        self.quit_coordinator.set_can_quit(false);

        let backend = self.clone();
        let staged_path = staging.root.clone();
        tokio::spawn(async move {
            match tokio::task::spawn_blocking(move || staging.delete(&progress)).await {
                Ok(Ok(())) => action.set_finished(),
                Ok(Err(err)) => action.set_finished_with_error(
                    format!("Cleanup stopped: {err}. Remaining files are in {}.", staged_path.display()).into(),
                ),
                Err(err) => action.set_finished_with_error(
                    format!("Cleanup was interrupted: {err}. Check {} for remaining files.", staged_path.display())
                        .into(),
                ),
            }
            backend.active_instance_deletions.fetch_sub(1, Ordering::Relaxed);
        });
    }
}

struct StagedInstance {
    root: PathBuf,
}

/// Move within the instance's parent so detaching it needs only a rename,
/// even when the launcher data was relocated to a different filesystem.
fn stage_instance(path: &Path) -> io::Result<Option<StagedInstance>> {
    match fs::symlink_metadata(path) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err),
        Ok(_) => {},
    }
    let parent = path.parent().ok_or_else(|| io::Error::other("instance directory has no parent"))?;
    let name = path.file_name().ok_or_else(|| io::Error::other("instance directory has no name"))?;
    let root = parent.join(format!(".pandora-deleting-{}", Uuid::new_v4()));
    fs::create_dir(&root)?;
    let instance = root.join(name);
    if let Err(err) = fs::rename(path, &instance) {
        let _ = fs::remove_dir(&root);
        if err.kind() == io::ErrorKind::NotFound
            && fs::symlink_metadata(path).is_err_and(|err| err.kind() == io::ErrorKind::NotFound)
        {
            return Ok(None);
        }
        return Err(err);
    }
    Ok(Some(StagedInstance { root }))
}

impl StagedInstance {
    fn delete(self, progress: &ProgressTracker) -> io::Result<()> {
        // Walk the newly created container so even a dangling link at the
        // original instance root is treated as a link to unlink.
        let entries = || {
            WalkDir::new(&self.root)
                .follow_links(false)
                .follow_root_links(false)
                .same_file_system(true)
                .contents_first(true)
                .into_iter()
                .filter(|entry| !entry.as_ref().is_err_and(|err| err.io_error().is_some_and(is_missing)))
        };

        let mut total = 0;
        for entry in entries() {
            entry.map_err(io::Error::from)?;
            total += 1;
        }
        progress.set_title("Deleting files…".into());
        progress.set_total(total.max(1));

        let mut last_update = Instant::now();
        for (index, entry) in entries().enumerate() {
            let entry = entry.map_err(io::Error::from)?;
            let path = entry.path();
            let kind = entry.file_type();
            #[cfg(windows)]
            let directory_link = std::os::windows::fs::FileTypeExt::is_symlink_dir(&kind);
            #[cfg(not(windows))]
            let directory_link = false;
            let removal = if kind.is_dir() || directory_link {
                fs::remove_dir(path)
            } else {
                fs::remove_file(path)
            };
            removal.or_else(|err| {
                if is_missing(&err) {
                    Ok(())
                } else {
                    Err(io::Error::new(err.kind(), format!("{}: {err}", path.display())))
                }
            })?;

            // Throttle progress updates to avoid refreshing the UI for every file.
            if last_update.elapsed() >= Duration::from_millis(100) {
                progress.set_count(index + 1);
                last_update = Instant::now();
            }
        }

        progress.set_count(total.max(1));
        Ok(())
    }
}

fn is_missing(err: &io::Error) -> bool {
    err.kind() == io::ErrorKind::NotFound
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestDirectory(PathBuf);

    impl TestDirectory {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!("pandora-deletion-test-{}", Uuid::new_v4()));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn staging_frees_the_instance_name_before_background_cleanup() {
        let temp = TestDirectory::new();
        let original = temp.0.join("Example");
        let world = original.join(".minecraft/saves/world");
        fs::create_dir_all(&world).unwrap();
        fs::write(world.join("level.dat"), b"old world").unwrap();

        let staged = stage_instance(&original).unwrap().unwrap();
        assert!(!original.exists());
        assert!(staged.root.file_name().unwrap().as_encoded_bytes().starts_with(b"."));
        assert!(staged.root.join("Example/.minecraft/saves/world/level.dat").exists());
        fs::create_dir(&original).unwrap();
        fs::write(original.join("info_v1.json"), b"new instance").unwrap();

        let staged_path = staged.root.clone();
        let action = ModalAction::default();
        let progress = action.push_tracker("Delete".into());
        staged.delete(&progress).unwrap();
        assert_eq!(progress.get_float(), Some(1.0));
        assert!(!staged_path.exists());
        assert_eq!(fs::read(original.join("info_v1.json")).unwrap(), b"new instance");
    }

    #[test]
    fn missing_source_and_missing_staged_files_are_already_deleted() {
        let temp = TestDirectory::new();
        let original = temp.0.join("Missing");
        assert!(stage_instance(&original).unwrap().is_none());
        fs::create_dir(&original).unwrap();
        let staged = stage_instance(&original).unwrap().unwrap();
        fs::remove_dir_all(&staged.root).unwrap();
        staged.delete(&ModalAction::default().push_tracker("Delete".into())).unwrap();
        assert!(stage_instance(&original).unwrap().is_none());
    }

    #[cfg(unix)]
    #[test]
    fn cleanup_unlinks_symlinks_without_visiting_their_targets() {
        use std::os::unix::fs::symlink;

        let temp = TestDirectory::new();
        let target = temp.0.join("shared-world");
        fs::create_dir(&target).unwrap();
        fs::write(target.join("level.dat"), b"keep me").unwrap();
        let original = temp.0.join("Instance");
        fs::create_dir(&original).unwrap();
        symlink(&target, original.join("shared-world")).unwrap();
        symlink(temp.0.join("missing"), original.join("broken")).unwrap();
        let progress = ModalAction::default().push_tracker("Delete".into());
        stage_instance(&original).unwrap().unwrap().delete(&progress).unwrap();
        assert_eq!(fs::read(target.join("level.dat")).unwrap(), b"keep me");

        symlink(&target, &original).unwrap();
        stage_instance(&original).unwrap().unwrap().delete(&progress).unwrap();
        assert!(!original.exists());
        assert_eq!(fs::read(target.join("level.dat")).unwrap(), b"keep me");
    }
}
