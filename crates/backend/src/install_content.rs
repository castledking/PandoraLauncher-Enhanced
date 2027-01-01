use std::{
    ffi::{OsStr, OsString},
    io::Write,
    path::Path,
    sync::Arc,
};

use bridge::{
    install::{ContentDownload, ContentInstall, ContentInstallFile, ContentInstallPath, InstallTarget},
    instance::{ContentFolder, ContentSummary, ContentType, InstanceContentSummary, InstancePath, ModpackFileSource},
    manual_download::ManualCurseforgeDownload,
    modal_action::{ModalAction, ProgressTrackerFinishType},
    safe_path::SafePath,
};
use enum_map::EnumMap;
use enumset::EnumSet;
use parking_lot::Mutex;
use reqwest::StatusCode;
use rustc_hash::FxHashSet;
use schema::{
    auxiliary::AuxiliaryContentMeta,
    content::{ContentInstallReason, ContentSource},
    curseforge::{
        CURSEFORGE_API_KEY, CURSEFORGE_RELATION_TYPE_REQUIRED_DEPENDENCY, CachedCurseforgeFileInfo,
        CurseforgeGetFilesRequest, CurseforgeGetModFilesRequest, CurseforgeHashAlgo, CurseforgeModLoaderType,
    },
    loader::{Loader, bridged_curseforge_dependency, bridged_modrinth_dependency},
    modrinth::{ModrinthDependencyType, ModrinthLoader, ModrinthProjectVersionsRequest},
};
use serde::Serialize;
use sha1::{Digest, Sha1};
use strum::IntoEnumIterator;
use ustr::Ustr;

mod legacy;

use crate::{
    BackendState,
    fs::FolderChanges,
    instance::{Instance, InstanceContentDirectories},
    metadata::{
        items::{
            CurseforgeGetFilesMetadataItem, CurseforgeGetModFilesMetadataItem, CurseforgeProjectItem,
            ModrinthProjectVersionsMetadataItem, ModrinthVersionMetadataItem,
        },
        manager::MetaLoadError,
    },
};

#[derive(thiserror::Error, Debug)]
pub enum ContentInstallError {
    #[error("{0}")]
    Incompatible(String),
    #[error("Unable to find appropriate version")]
    UnableToFindVersion,
    #[error("Invalid filename: {0}")]
    InvalidFilename(Arc<str>),
    #[error("Unable to determine content type")]
    UnableToDetermineContentType,
    #[error("Failed to download remote content")]
    Reqwest(#[from] reqwest::Error),
    #[error("Remote server returned non-200 status code: {0}")]
    NotOK(StatusCode),
    #[error("Downloaded file had the wrong size")]
    WrongFilesize,
    #[error("Downloaded file had the wrong hash")]
    WrongHash,
    #[error("Missing required sha1 hash")]
    MissingHash,
    #[error("Hash isn't a valid sha1 hash:\n{0}")]
    InvalidHash(Arc<str>),
    #[error("Failed to perform I/O operation:\n{0}")]
    IoError(#[from] std::io::Error),
    #[error("Failed to load metadata:\n{0}")]
    MetaLoadError(#[from] MetaLoadError),
    #[error("Mismatched project id for version {0}, expected {1} got {2}")]
    MismatchedProjectIdForVersion(Arc<str>, Arc<str>, Arc<str>),
    #[error("Invalid url: {0}")]
    InvalidUrl(#[from] url::ParseError),
    #[error("No filename")]
    NoFilename,
    #[error("Content already installed")]
    ContentAlreadyInstalled,
    #[error("The mod author has blocked downloads from third-party launchers")]
    NoThirdPartyDownloads,
}

struct InstallFromContentLibrary {
    from: Arc<Path>,
    replace: Option<InstancePath>,
    install_path: InstancePath,
    mod_summary: Arc<ContentSummary>,
    dependencies: Vec<ContentInstallFile>,
}

#[derive(Clone)]
struct FilenameAndExtension {
    filename: Option<OsString>,
    extension: Option<OsString>,
}

#[derive(Serialize, Clone)]
struct ModrinthDownloadMeta {
    reason: ContentInstallReason,
    game_version: Ustr,
    loader: Loader,
}

impl From<&SafePath> for FilenameAndExtension {
    fn from(value: &SafePath) -> Self {
        FilenameAndExtension {
            filename: value.file_name().map(OsString::from),
            extension: value.extension().map(OsString::from),
        }
    }
}

impl From<&Path> for FilenameAndExtension {
    fn from(value: &Path) -> Self {
        FilenameAndExtension {
            filename: value.file_name().map(OsString::from),
            extension: value.extension().map(OsString::from),
        }
    }
}

#[derive(Default)]
struct InstalledContentIds {
    modrinth_projects: FxHashSet<Arc<str>>,
    curseforge_projects: FxHashSet<u32>,
    summary_ids: FxHashSet<Arc<str>>,
    enabled_hashes: FxHashSet<[u8; 20]>,
    required_versions: FxHashSet<Arc<str>>,
}

impl InstalledContentIds {
    fn add(&mut self, summary: &InstanceContentSummary, with_hash: bool) {
        if summary.enabled && with_hash {
            self.enabled_hashes.insert(summary.content_summary.hash);
        }
        match summary.content_source {
            ContentSource::ModrinthProject { ref project_id } => {
                self.modrinth_projects.insert(project_id.clone());
            },
            ContentSource::CurseforgeProject { project_id } => {
                self.curseforge_projects.insert(project_id);
            },
            _ => {},
        }
        if let Some(id) = &summary.content_summary.id {
            self.summary_ids.insert(id.clone());
        }
    }
}

impl BackendState {
    async fn horizon_mods(self: &Arc<Self>, home: Arc<Path>) -> Vec<bridge::horizon::Content> {
        let metadata = self.mod_metadata_manager.clone();
        tokio::task::spawn_blocking(move || crate::horizon::folder::content(&home, ContentFolder::Mods, &metadata))
            .await
            .unwrap_or_default()
    }

    pub async fn install_content(self: &Arc<Self>, content: ContentInstall, modal_action: ModalAction) {
        let _in_use = self.content_library_in_use.read().await;

        let needs_installed_content_ids = content.files.iter().any(|content_file| {
            match content_file.download {
                ContentDownload::Modrinth {
                    install_dependencies, ..
                }
                | ContentDownload::Curseforge {
                    install_dependencies, ..
                } => {
                    if install_dependencies {
                        return true;
                    }
                },
                _ => {},
            }
            false
        });

        // Picking a version means knowing whether the instance runs another loader's mods through a
        // bridge such as Sinytra Connector, so its mods are read for that too
        let needs_version_lookup = content.files.iter().any(|content_file| {
            matches!(
                content_file.download,
                ContentDownload::Modrinth { version_id: None, .. } | ContentDownload::Curseforge { .. }
            )
        });

        let mut installed_content_ids = needs_installed_content_ids.then(InstalledContentIds::default);
        let mut bridged_loaders = EnumSet::empty();

        if let InstallTarget::Instance(instance) = content.target
            && (needs_installed_content_ids || needs_version_lookup)
        {
            let folders: Vec<ContentFolder> = if needs_installed_content_ids {
                ContentFolder::iter().collect()
            } else {
                vec![ContentFolder::Mods]
            };
            let content_futures = folders.iter().map(|folder| Instance::load_content(self.clone(), instance, *folder));
            let content_summaries = futures::future::join_all(content_futures).await;
            for (folder, summaries) in folders.iter().zip(content_summaries) {
                let Some(summaries) = summaries else {
                    continue;
                };
                if *folder == ContentFolder::Mods {
                    let mod_ids = summaries
                        .iter()
                        .filter(|summary| summary.enabled)
                        .filter_map(|summary| summary.content_summary.id.as_deref());
                    bridged_loaders = content.loader.bridged_loaders(content.minecraft_version.as_str(), mod_ids);
                }
                let Some(installed_content_ids) = &mut installed_content_ids else {
                    continue;
                };
                for summary in summaries.iter() {
                    installed_content_ids.add(summary, legacy::strict_target(&content));
                }
            }
        }

        if let InstallTarget::Folder(home) = &content.target
            && let Some(ids) = &mut installed_content_ids
        {
            // Only what's sorted for this loader and version counts, with what hasn't been yet. The
            // same project for another version says nothing about this one.
            let (loader, version) = (content.loader, content.minecraft_version);
            let mods = self.horizon_mods(home.clone()).await;
            for installed in &mods {
                if installed.is_for(loader, &version) {
                    ids.add(&installed.summary, false);
                }
            }
        }

        let installed_content_ids: Option<Mutex<InstalledContentIds>> = installed_content_ids.map(Mutex::new);

        let mut tasks = Vec::new();

        for content_file in content.files.iter() {
            tasks.push(self.install_into_content_library(
                &content,
                &modal_action,
                content_file,
                installed_content_ids.as_ref(),
                bridged_loaders,
                false,
            ));
        }

        let result: Result<Vec<InstallFromContentLibrary>, ContentInstallError> =
            futures::future::try_join_all(tasks).await;

        let mut files = match result {
            Ok(files) => files,
            Err(error) => {
                modal_action.set_finished_with_error(Arc::from(format!("{}", error).as_str()));
                return;
            },
        };

        let mut dependencies = Vec::new();
        for file in &mut files {
            dependencies.extend(std::mem::take(&mut file.dependencies));
        }

        while !dependencies.is_empty() {
            let mut new_tasks = Vec::new();

            for dependency in &dependencies {
                if legacy::strict_target(&content)
                    && let ContentDownload::Modrinth {
                        version_id: Some(pin), ..
                    } = &dependency.download
                    && let Some(ids) = &installed_content_ids
                {
                    ids.lock().required_versions.insert(pin.clone());
                }
                new_tasks.push(self.install_into_content_library(
                    &content,
                    &modal_action,
                    dependency,
                    installed_content_ids.as_ref(),
                    bridged_loaders,
                    true,
                ));
            }

            let new_results = futures::future::join_all(new_tasks).await;

            dependencies.clear();

            for result in new_results {
                let mut file = match result {
                    Ok(file) => file,
                    Err(ContentInstallError::ContentAlreadyInstalled) => continue,
                    Err(error) if legacy::strict_target(&content) => {
                        modal_action.set_finished_with_error(format!("Required dependency failed: {error}").into());
                        return;
                    },
                    Err(_) => continue,
                };
                dependencies.extend(std::mem::take(&mut file.dependencies));
                files.push(file);
            }
        }

        // Project deduplication can skip a pinned transitive dependency if another
        // version is already installed or was requested by an earlier dependency.
        if let Some(ids) = installed_content_ids.map(Mutex::into_inner)
            && !ids.required_versions.is_empty()
        {
            let mut hashes = ids.enabled_hashes;
            hashes.extend(files.iter().map(|file| file.mod_summary.hash));
            for pin in ids.required_versions {
                let version = self.meta.fetch(ModrinthVersionMetadataItem(pin.clone())).await;
                if !version.is_ok_and(|version| {
                    version.files.iter().any(|f| {
                        let mut hash = [0u8; 20];
                        hex::decode_to_slice(&*f.hashes.sha1, &mut hash).is_ok() && hashes.contains(&hash)
                    })
                }) {
                    modal_action.set_finished_with_error(format!("A required Modrinth version ({pin}) is missing, disabled or conflicts with another version.").into());
                    return;
                }
            }
        }

        let mut instance_running = false;
        let loader = content.loader;
        let minecraft_version = content.minecraft_version;

        let mut instance_lock_guard = None;

        let content_directories = if let bridge::install::InstallTarget::Instance(instance_id) = content.target {
            let mut instance_state = self.instance_state.write();
            if let Some(instance) = instance_state.instances.get_mut(instance_id) {
                if instance.configuration.get().loader == Loader::Vanilla {
                    instance.configuration.modify(|config| {
                        config.loader = loader;
                    });
                }

                instance_running = !instance.processes.is_empty();
                let content_directories = instance.get_active_content_directories();
                instance_lock_guard = Some(instance_state);
                Some(content_directories)
            } else {
                instance_lock_guard = Some(instance_state);
                None
            }
        } else if let bridge::install::InstallTarget::NewInstance {
            name,
            icon,
            group,
            loader_version,
        } = &content.target
        {
            let mut name = name.clone();
            if name.is_none() {
                // todo: remove this
                name = determine_name_from_content(&files);
            }
            let name = name.as_deref().unwrap_or("New Instance");

            // todo: use icon of mod/modpack/etc. for icon of instance
            let dot_minecraft_dir = self
                .create_instance_sanitized(
                    &name,
                    &minecraft_version,
                    loader,
                    *loader_version,
                    icon.clone(),
                    group.clone(),
                )
                .map(|v| v.join(".minecraft"));

            dot_minecraft_dir.map(|dot_minecraft_dir| InstanceContentDirectories {
                content_folders: EnumMap::from_fn(|folder: ContentFolder| {
                    dot_minecraft_dir.join(folder.folder_name()).into()
                }),
                dot_minecraft: dot_minecraft_dir.into(),
            })
        } else if let InstallTarget::Folder(home) | InstallTarget::ReplacePack { home, .. } = &content.target {
            Some(InstanceContentDirectories {
                content_folders: EnumMap::from_fn(|kind| crate::horizon::folder::folder_of(home, kind).into()),
                dot_minecraft: home.clone(),
            })
        } else {
            None
        };

        if let Some(content_directories) = content_directories {
            let mut cannot_modify_while_running = false;
            let mut instance_state = instance_lock_guard.unwrap_or_else(|| self.instance_state.write());

            for install in files {
                let target_path = content_directories.resolve(install.install_path.clone());

                if let InstallTarget::ReplacePack { home, expected } = &content.target {
                    let Some(replace) = &install.replace else {
                        modal_action.set_finished_with_error("Missing original Horizon pack.".into());
                        continue;
                    };
                    let old = content_directories.resolve(replace.clone());
                    let previous = self.mod_metadata_manager.get_path(&old);
                    match crate::horizon::folder::replace_pack(
                        home,
                        &install.from,
                        &old,
                        &target_path,
                        expected,
                        &previous,
                        &install.mod_summary,
                    ) {
                        Ok(()) if matches!(install.mod_summary.extra, ContentType::ShaderPack) => {
                            Self::replace_shaderpack_settings_path(&old, &target_path);
                        },
                        Ok(()) => {},
                        Err(error) => modal_action.set_finished_with_error(
                            format!("Could not update {}: {error}", target_path.display()).into(),
                        ),
                    }
                    continue;
                }

                _ = std::fs::create_dir_all(target_path.parent().unwrap());

                if instance_running
                    && matches!(
                        install.install_path,
                        InstancePath::InContentFolder {
                            folder: ContentFolder::Mods,
                            ..
                        }
                    )
                    && !self.config.lock().get().allow_modify_while_running
                {
                    cannot_modify_while_running = true;
                    continue;
                }

                if let Some(parent) = target_path.parent()
                    && let bridge::install::InstallTarget::Instance(instance_id) = content.target
                    && let InstancePath::InContentFolder { folder, path } = install.install_path
                    && let Some(instance) = instance_state.instances.get_mut(instance_id)
                    && self.file_watching.read().get_target(parent).is_none()
                {
                    // Not watching, maybe in frozen (original_mods) mod directory, manually mark as dirty
                    instance.mark_content_dirty(self, folder, FolderChanges::single(path), false);
                }

                let is_reinstall = target_path.exists();
                match crate::fs::fastcopy(&install.from, &target_path, true, true) {
                    Ok(()) => {
                        if let Some(replace) = install.replace {
                            let replace = content_directories.resolve(replace);

                            self.replace_aux_path(&replace, &install.mod_summary, &target_path);
                            if matches!(install.mod_summary.extra, ContentType::ShaderPack) {
                                Self::replace_shaderpack_settings_path(&replace, &target_path);
                            }
                            let replace_path: &Path = &replace;
                            if replace_path != target_path.as_path() {
                                let _ = std::fs::remove_file(&replace);
                            }
                        } else if is_reinstall && install.mod_summary.extra.is_modpack() {
                            // Reinstall case: clear aux file to restore deleted mods
                            self.clear_aux_for_modpack_reinstall(&install.mod_summary, &target_path);
                        }
                    },
                    Err(err) => {
                        log::error!("Failed to install content to {:?}: {err}", target_path);
                        let message = format!("Failed to install content to {}: {err}", target_path.display());
                        modal_action.set_finished_with_error(Arc::from(message.as_str()));
                    },
                }
            }

            if cannot_modify_while_running {
                self.send.send_warning("Cannot modify mods folder while instance is running");
            }
            instance_lock_guard = Some(instance_state);
        }

        drop(instance_lock_guard);
    }

    async fn install_into_content_library(
        &self,
        content: &ContentInstall,
        modal_action: &ModalAction,
        content_file: &ContentInstallFile,
        installed_content_ids: Option<&Mutex<InstalledContentIds>>,
        bridged_loaders: EnumSet<Loader>,
        skip_if_already_installed: bool,
    ) -> Result<InstallFromContentLibrary, ContentInstallError> {
        // A mod for a loader the instance runs through a bridge mod is no less usable than one for
        // its own loader
        let loads_through_bridge = |summary: &ContentSummary| {
            summary.extra.mod_loader().is_some_and(|loader| bridged_loaders.contains(loader))
        };

        let download_meta = ModrinthDownloadMeta {
            reason: content_file.reason,
            game_version: content.minecraft_version,
            loader: content.loader,
        };

        let content_install_file = match content_file.download {
            ContentDownload::Modrinth {
                ref project_id,
                ref version_id,
                install_dependencies,
                ref only_loaders,
            } => {
                if let Some(installed_content_ids) = installed_content_ids {
                    let unique = installed_content_ids.lock().modrinth_projects.insert(project_id.clone());
                    if skip_if_already_installed && !unique {
                        return Err(ContentInstallError::ContentAlreadyInstalled);
                    }
                }

                let permit = crate::limits::content_install().await;

                let title = format!("Fetching versions for Modrinth project {}", project_id);
                let tracker = modal_action.push_tracker(title.into());
                tracker.add_total(1);

                let mut is_wrong_version = false;
                let mut is_wrong_loader = false;

                let version = if let Some(version_id) = version_id {
                    let version = self.meta.fetch(ModrinthVersionMetadataItem(version_id.clone())).await?;

                    tracker.add_count(1);
                    tracker.set_finished(ProgressTrackerFinishType::Normal);
                    drop(tracker);

                    Some(version)
                } else if let Some(only_loaders) = only_loaders {
                    // The user picked the loader, so only its builds will do: for the instance's own
                    // version if there are any, otherwise the newest of any version, as below
                    let fetch = |game_versions: Option<Arc<[Arc<str>]>>| {
                        self.meta.fetch(ModrinthProjectVersionsMetadataItem(ModrinthProjectVersionsRequest {
                            project_id: project_id.clone(),
                            game_versions,
                            loaders: Some(only_loaders.clone()),
                        }))
                    };
                    let is_empty =
                        |result: &Result<Arc<schema::modrinth::ModrinthProjectVersionsResult>, MetaLoadError>| {
                            matches!(result, Err(MetaLoadError::NonOK(404)))
                                || result.as_ref().ok().map(|r| r.0.is_empty()).unwrap_or(false)
                        };

                    let mut result = fetch(Some(Arc::new([content.minecraft_version.into()]))).await;
                    tracker.add_count(1);
                    if is_empty(&result) && !legacy::strict_target(content) {
                        tracker.add_total(1);
                        result = fetch(None).await;
                        is_wrong_version = true;
                        tracker.add_count(1);
                    }

                    let not_found = is_empty(&result);
                    tracker.set_finished(ProgressTrackerFinishType::from_err(not_found || result.is_err()));
                    drop(tracker);

                    result?.0.first().map(|v| Arc::new(v.clone()))
                } else {
                    let modrinth_loader = content.loader.as_modrinth_loader();
                    let compatible = content.loader.modrinth_candidates(&content.minecraft_version);
                    let loaders = if !compatible.is_empty() {
                        Some(Arc::from(compatible))
                    } else {
                        None
                    };

                    let mut result = self
                        .meta
                        .fetch(ModrinthProjectVersionsMetadataItem(ModrinthProjectVersionsRequest {
                            project_id: project_id.clone(),
                            game_versions: Some(Arc::new([content.minecraft_version.into()])),
                            loaders,
                        }))
                        .await;

                    tracker.add_count(1);

                    let mut not_found = matches!(result, Err(MetaLoadError::NonOK(404)))
                        || result.as_ref().ok().map(|r| r.0.is_empty()).unwrap_or(false);
                    // Builds for the instance's own loader come first, then those for any loader it
                    // runs through a bridge mod
                    if not_found && !bridged_loaders.is_empty() {
                        tracker.add_total(1);

                        let bridged: Arc<[ModrinthLoader]> =
                            bridged_loaders.iter().map(Loader::as_modrinth_loader).collect();
                        result = self
                            .meta
                            .fetch(ModrinthProjectVersionsMetadataItem(ModrinthProjectVersionsRequest {
                                project_id: project_id.clone(),
                                game_versions: Some(Arc::new([content.minecraft_version.into()])),
                                loaders: Some(bridged),
                            }))
                            .await;
                        not_found = matches!(result, Err(MetaLoadError::NonOK(404)))
                            || result.as_ref().ok().map(|r| r.0.is_empty()).unwrap_or(false);

                        tracker.add_count(1);
                    }
                    if not_found && modrinth_loader != ModrinthLoader::Unknown {
                        tracker.add_total(1);

                        result = self
                            .meta
                            .fetch(ModrinthProjectVersionsMetadataItem(ModrinthProjectVersionsRequest {
                                project_id: project_id.clone(),
                                game_versions: Some(Arc::new([content.minecraft_version.into()])),
                                loaders: None,
                            }))
                            .await;
                        not_found = matches!(result, Err(MetaLoadError::NonOK(404)))
                            || result.as_ref().ok().map(|r| r.0.is_empty()).unwrap_or(false);
                        is_wrong_loader = true;

                        tracker.add_count(1);
                    }
                    if not_found && !legacy::strict_target(content) {
                        tracker.add_total(1);

                        result = self
                            .meta
                            .fetch(ModrinthProjectVersionsMetadataItem(ModrinthProjectVersionsRequest {
                                project_id: project_id.clone(),
                                game_versions: None,
                                loaders: None,
                            }))
                            .await;
                        not_found = matches!(result, Err(MetaLoadError::NonOK(404)))
                            || result.as_ref().ok().map(|r| r.0.is_empty()).unwrap_or(false);
                        is_wrong_loader = true;
                        is_wrong_version = true;

                        tracker.add_count(1);
                    }

                    tracker.set_finished(ProgressTrackerFinishType::from_err(not_found || result.is_err()));
                    drop(tracker);

                    let versions = result?;
                    // Prefer explicit Babric releases over historical Fabric-only candidates.
                    let native = content.loader.ambiguous_modrinth_loader().and_then(|_| {
                        versions
                            .0
                            .iter()
                            .find(|v| v.loaders.as_deref().unwrap_or_default().contains(&modrinth_loader))
                    });
                    native.or_else(|| versions.0.first()).cloned().map(Arc::new)
                };

                drop(permit);

                let Some(version) = version else {
                    return Err(ContentInstallError::UnableToFindVersion);
                };

                if &version.project_id != project_id {
                    return Err(ContentInstallError::MismatchedProjectIdForVersion(
                        version.id.clone(),
                        project_id.clone(),
                        version.project_id.clone(),
                    ));
                }

                let install_file = version
                    .files
                    .iter()
                    .find(|file| file.primary)
                    .or(version.files.first())
                    .ok_or(ContentInstallError::UnableToFindVersion)?;

                let url = &install_file.url;
                let sha1 = &install_file.hashes.sha1;
                let size = install_file.size;

                let Some(safe_filename) = SafePath::new(&install_file.filename) else {
                    return Err(ContentInstallError::InvalidFilename(install_file.filename.clone()));
                };

                let mut hash = [0u8; 20];
                let Ok(_) = hex::decode_to_slice(&**sha1, &mut hash) else {
                    log::warn!("File {} has invalid sha1: {}", install_file.filename, sha1);
                    return Err(ContentInstallError::InvalidHash(sha1.clone()));
                };

                let source = ContentSource::ModrinthProject {
                    project_id: project_id.clone(),
                };
                let (path, mod_summary) = self
                    .download_file_into_library(
                        &modal_action,
                        (&safe_filename).into(),
                        url,
                        hash,
                        size,
                        Some(source),
                        download_meta,
                    )
                    .await?;

                if is_wrong_version && mod_summary.extra.is_strict_minecraft_version() {
                    return Err(ContentInstallError::UnableToFindVersion);
                }
                if is_wrong_loader && mod_summary.extra.is_strict_loader() && !loads_through_bridge(&mod_summary) {
                    return Err(ContentInstallError::UnableToFindVersion);
                }

                self.check_legacy_file(content, &version, &path, &mod_summary.extra).await?;

                let dependencies = if install_dependencies {
                    if let Some(dependencies) = &version.dependencies {
                        dependencies
                            .iter()
                            .filter_map(|dep| {
                                if let Some(project_id) = &dep.project_id
                                    && dep.dependency_type == ModrinthDependencyType::Required
                                {
                                    // A dependency that can't load through the instance's bridge is
                                    // swapped for the one standing in for it there, such as
                                    // Forgified Fabric API for Fabric API under Sinytra Connector
                                    let (project_id, version_id) = match bridged_modrinth_dependency(
                                        project_id,
                                        content.loader,
                                        bridged_loaders,
                                    ) {
                                        Some(replacement) => (Arc::<str>::from(replacement), None),
                                        None => (project_id.clone(), dep.version_id.clone()),
                                    };
                                    Some(ContentInstallFile {
                                        replace_old: None,
                                        path: ContentInstallPath::automatic(),
                                        download: ContentDownload::Modrinth {
                                            project_id: project_id.clone(),
                                            version_id,
                                            install_dependencies: true,
                                            only_loaders: None,
                                        },
                                        content_source: ContentSource::ModrinthProject {
                                            project_id: project_id.clone(),
                                        },
                                        reason: ContentInstallReason::Dependency,
                                    })
                                } else {
                                    None
                                }
                            })
                            .collect()
                    } else {
                        Default::default()
                    }
                } else {
                    Default::default()
                };

                // A build Modrinth files under the datapack loader is a datapack, even when its zip
                // also carries assets and so reads as a resource pack. One that's a mod jar (the same
                // project's Fabric build, say) is still a mod.
                let datapack_build = version
                    .loaders
                    .as_ref()
                    .is_some_and(|loaders| loaders.contains(&ModrinthLoader::Datapack))
                    && matches!(
                        mod_summary.extra,
                        ContentType::Datapack | ContentType::ResourcePack | ContentType::Unknown
                    );

                let mut install_path = content_file.path.clone();
                if let ContentInstallPath::InContentFolder { folder, .. } = &mut install_path {
                    if folder.is_none()
                        && mod_summary.extra.content_folder().is_none()
                        && let Some(loaders) = &version.loaders
                    {
                        for loader in loaders.iter() {
                            let folder_from_loader = match loader {
                                ModrinthLoader::Fabric
                                | ModrinthLoader::Forge
                                | ModrinthLoader::NeoForge
                                | ModrinthLoader::Babric
                                | ModrinthLoader::Ornithe
                                | ModrinthLoader::LegacyFabric => Some(ContentFolder::Mods),
                                ModrinthLoader::Minecraft => Some(ContentFolder::ResourcePacks),
                                ModrinthLoader::Iris | ModrinthLoader::Optifine => Some(ContentFolder::Shaders),
                                ModrinthLoader::Canvas => Some(ContentFolder::ResourcePacks),
                                ModrinthLoader::Datapack => Some(ContentFolder::Datapacks),
                                ModrinthLoader::Paper
                                | ModrinthLoader::Spigot
                                | ModrinthLoader::Bukkit
                                | ModrinthLoader::Purpur
                                | ModrinthLoader::Folia => Some(ContentFolder::Plugins),
                                ModrinthLoader::Unknown => None,
                            };

                            if let Some(folder_from_loader) = folder_from_loader {
                                *folder = Some(folder_from_loader);
                                break;
                            }
                        }
                    }
                }
                let install_path = resolve_install_path(install_path, &mod_summary, move || Ok(safe_filename))?;

                // Vanilla/Paper placement overrides, as the old folder-base selection did: a
                // datapack build stays a datapack, and a non-pack file installed onto a Paper
                // server (a universal jar with a plugin descriptor, say) goes to its plugins.
                let install_path = match install_path {
                    InstancePath::InContentFolder { path, .. } if datapack_build => InstancePath::InContentFolder {
                        folder: ContentFolder::Datapacks,
                        path,
                    },
                    InstancePath::InContentFolder { path, .. }
                        if content.loader == Loader::Paper
                            && !matches!(
                                mod_summary.extra,
                                ContentType::ResourcePack | ContentType::ShaderPack | ContentType::Datapack
                            ) =>
                    {
                        InstancePath::InContentFolder {
                            folder: ContentFolder::Plugins,
                            path,
                        }
                    },
                    other => other,
                };

                InstallFromContentLibrary {
                    from: path,
                    replace: content_file.replace_old.clone(),
                    install_path,
                    mod_summary,
                    dependencies,
                }
            },
            ContentDownload::Curseforge {
                project_id,
                install_dependencies,
            } => {
                if let Some(installed_content_ids) = installed_content_ids {
                    let unique = installed_content_ids.lock().curseforge_projects.insert(project_id);
                    if skip_if_already_installed && !unique {
                        return Err(ContentInstallError::ContentAlreadyInstalled);
                    }
                }

                let permit = crate::limits::content_install().await;

                let title = format!("Fetching versions for Curseforge project {}", project_id);
                let tracker = modal_action.push_tracker(title.into());
                tracker.add_total(1);

                let mod_loader_type = match content.loader {
                    Loader::Vanilla | Loader::Paper => None,
                    Loader::Fabric
                    | Loader::Babric
                    | Loader::OrnitheFabric
                    | Loader::OrnitheQuilt
                    | Loader::LegacyFabric => Some(CurseforgeModLoaderType::Fabric as u32),
                    Loader::Forge => Some(CurseforgeModLoaderType::Forge as u32),
                    Loader::NeoForge => Some(CurseforgeModLoaderType::NeoForge as u32),
                };

                let mut is_wrong_version = false;
                let mut is_wrong_loader = false;

                let mut result = self
                    .meta
                    .fetch(CurseforgeGetModFilesMetadataItem(&CurseforgeGetModFilesRequest {
                        mod_id: project_id,
                        game_version: content.minecraft_version.into(),
                        mod_loader_type,
                        release_types: None,
                        page_size: Some(1),
                    }))
                    .await;

                tracker.add_count(1);

                let mut not_found = matches!(result, Err(MetaLoadError::NonOK(404)))
                    || result.as_ref().ok().map(|r| r.data.is_empty()).unwrap_or(false);
                // Files for the instance's own loader come first, then those for any loader it runs
                // through a bridge mod
                for bridged in bridged_loaders {
                    if !not_found {
                        break;
                    }
                    tracker.add_total(1);

                    result = self
                        .meta
                        .fetch(CurseforgeGetModFilesMetadataItem(&CurseforgeGetModFilesRequest {
                            mod_id: project_id,
                            game_version: content.minecraft_version.into(),
                            mod_loader_type: Some(bridged.as_curseforge_loader() as u32),
                            release_types: None,
                            page_size: Some(1),
                        }))
                        .await;
                    not_found = matches!(result, Err(MetaLoadError::NonOK(404)))
                        || result.as_ref().ok().map(|r| r.data.is_empty()).unwrap_or(false);

                    tracker.add_count(1);
                }
                if not_found && mod_loader_type.is_some() {
                    tracker.add_total(1);

                    result = self
                        .meta
                        .fetch(CurseforgeGetModFilesMetadataItem(&CurseforgeGetModFilesRequest {
                            mod_id: project_id,
                            game_version: content.minecraft_version.into(),
                            mod_loader_type: None,
                            release_types: None,
                            page_size: Some(1),
                        }))
                        .await;
                    not_found = matches!(result, Err(MetaLoadError::NonOK(404)))
                        || result.as_ref().ok().map(|r| r.data.is_empty()).unwrap_or(false);
                    is_wrong_loader = true;

                    tracker.add_count(1);
                }
                if not_found && !legacy::strict_target(content) {
                    tracker.add_total(1);

                    result = self
                        .meta
                        .fetch(CurseforgeGetModFilesMetadataItem(&CurseforgeGetModFilesRequest {
                            mod_id: project_id,
                            game_version: None,
                            mod_loader_type: None,
                            release_types: None,
                            page_size: Some(1),
                        }))
                        .await;
                    not_found = matches!(result, Err(MetaLoadError::NonOK(404)))
                        || result.as_ref().ok().map(|r| r.data.is_empty()).unwrap_or(false);
                    is_wrong_loader = true;
                    is_wrong_version = true;

                    tracker.add_count(1);
                }

                tracker.set_finished(ProgressTrackerFinishType::from_err(not_found || result.is_err()));
                drop(tracker);

                drop(permit);

                let versions = result?;
                let Some(file) = versions.data.first() else {
                    return Err(ContentInstallError::UnableToFindVersion);
                };

                if file.mod_id != project_id {
                    return Err(ContentInstallError::MismatchedProjectIdForVersion(
                        file.file_name.clone(),
                        format!("{}", project_id.clone()).into(),
                        format!("{}", file.mod_id).into(),
                    ));
                }

                let sha1 = file
                    .hashes
                    .iter()
                    .find(|hash| hash.algo == CurseforgeHashAlgo::Sha1)
                    .map(|hash| &hash.value);
                let size = file.file_length as usize;

                let Some(url) = file.download_url.as_ref() else {
                    return Err(ContentInstallError::NoThirdPartyDownloads);
                };

                let Some(sha1) = sha1 else {
                    return Err(ContentInstallError::MissingHash);
                };

                let Some(safe_filename) = SafePath::new(&file.file_name) else {
                    return Err(ContentInstallError::InvalidFilename(file.file_name.clone()));
                };

                let mut hash = [0u8; 20];
                let Ok(_) = hex::decode_to_slice(&**sha1, &mut hash) else {
                    log::warn!("File {} has invalid sha1: {}", file.file_name, sha1);
                    return Err(ContentInstallError::InvalidHash(sha1.clone()));
                };

                let source = ContentSource::CurseforgeProject { project_id };
                let (path, mod_summary) = self
                    .download_file_into_library(
                        &modal_action,
                        (&safe_filename).into(),
                        url,
                        hash,
                        size,
                        Some(source),
                        download_meta,
                    )
                    .await?;

                if is_wrong_version && mod_summary.extra.is_strict_minecraft_version() {
                    return Err(ContentInstallError::UnableToFindVersion);
                }
                if is_wrong_loader && mod_summary.extra.is_strict_loader() && !loads_through_bridge(&mod_summary) {
                    return Err(ContentInstallError::UnableToFindVersion);
                }

                legacy::check_curseforge(content, &mod_summary.extra, file)?;
                let dependencies = if install_dependencies {
                    file.dependencies
                        .iter()
                        .filter_map(|dep| {
                            if dep.relation_type == CURSEFORGE_RELATION_TYPE_REQUIRED_DEPENDENCY {
                                // As for Modrinth: Forgified Fabric API stands in for Fabric API
                                // under Sinytra Connector
                                let dependency =
                                    bridged_curseforge_dependency(dep.mod_id, content.loader, bridged_loaders)
                                        .unwrap_or(dep.mod_id);
                                Some(ContentInstallFile {
                                    replace_old: None,
                                    path: ContentInstallPath::automatic(),
                                    download: ContentDownload::Curseforge {
                                        project_id: dependency,
                                        install_dependencies: true,
                                    },
                                    content_source: ContentSource::CurseforgeProject { project_id },
                                    reason: ContentInstallReason::Dependency,
                                })
                            } else {
                                None
                            }
                        })
                        .collect()
                } else {
                    Default::default()
                };

                let install_path =
                    resolve_install_path(content_file.path.clone(), &mod_summary, move || Ok(safe_filename))?;

                // A non-pack file installed onto a Paper server goes to its plugins folder.
                let install_path = match install_path {
                    InstancePath::InContentFolder { path, .. }
                        if content.loader == Loader::Paper
                            && !matches!(
                                mod_summary.extra,
                                ContentType::ResourcePack | ContentType::ShaderPack | ContentType::Datapack
                            ) =>
                    {
                        InstancePath::InContentFolder {
                            folder: ContentFolder::Plugins,
                            path,
                        }
                    },
                    other => other,
                };

                InstallFromContentLibrary {
                    from: path,
                    replace: content_file.replace_old.clone(),
                    install_path,
                    mod_summary,
                    dependencies,
                }
            },
            ContentDownload::Url {
                ref url,
                ref sha1,
                size,
            } => {
                let url_filename;
                let name: FilenameAndExtension = match &content_file.path {
                    ContentInstallPath::InDotMinecraft(safe_path) => safe_path.into(),
                    ContentInstallPath::InContentFolder { path, .. } => {
                        if let Some(path) = path {
                            path.into()
                        } else {
                            url_filename = Some(url_to_filename(url)?);
                            url_filename.as_ref().unwrap().into()
                        }
                    },
                };

                let mut source = content_file.content_source.clone();
                if source.can_be_replaced() {
                    if let Some(automatic_source) = content_source_from_url(&*url) {
                        if source.should_replace_with(&automatic_source) {
                            source = automatic_source;
                        }
                    }
                }
                let (path, mod_summary) = self
                    .download_file_into_library(&modal_action, name, url, *sha1, size, Some(source), download_meta)
                    .await?;

                if legacy::needs_check(content, &mod_summary.extra)
                    && let ContentSource::ModrinthProject { project_id } = &content_file.content_source
                {
                    // Version changes and updates arrive as URLs. Resolve the actual file, since
                    // a project can publish multiple sets of mappings for the same game.
                    let versions = self
                        .meta
                        .fetch(ModrinthProjectVersionsMetadataItem(ModrinthProjectVersionsRequest {
                            project_id: project_id.clone(),
                            game_versions: Some([content.minecraft_version.into()].into()),
                            loaders: None,
                        }))
                        .await?;
                    let hash = hex::encode(sha1);
                    let version = versions
                        .0
                        .iter()
                        .find(|v| v.files.iter().any(|f| *f.hashes.sha1 == hash))
                        .ok_or(ContentInstallError::UnableToFindVersion)?;
                    self.check_legacy_file(content, version, &path, &mod_summary.extra).await?;
                }

                if legacy::needs_check(content, &mod_summary.extra)
                    && let ContentSource::CurseforgeProject { project_id } = &content_file.content_source
                {
                    let files = self
                        .meta
                        .fetch(CurseforgeGetModFilesMetadataItem(&CurseforgeGetModFilesRequest {
                            mod_id: *project_id,
                            game_version: Some(content.minecraft_version),
                            mod_loader_type: None,
                            release_types: None,
                            page_size: None,
                        }))
                        .await?;
                    let hash = hex::encode(sha1);
                    let file = files
                        .data
                        .iter()
                        .find(|file| {
                            file.mod_id == *project_id
                                && file
                                    .hashes
                                    .iter()
                                    .any(|h| h.algo == CurseforgeHashAlgo::Sha1 && h.value.eq_ignore_ascii_case(&hash))
                        })
                        .ok_or(ContentInstallError::UnableToFindVersion)?;
                    legacy::check_curseforge(content, &mod_summary.extra, file)?;
                }
                let url = url.clone();
                let install_path =
                    resolve_install_path(content_file.path.clone(), &mod_summary, move || url_to_filename(&*url))?;

                InstallFromContentLibrary {
                    from: path,
                    replace: content_file.replace_old.clone(),
                    install_path,
                    mod_summary,
                    dependencies: Default::default(),
                }
            },
            ContentDownload::File { path: ref copy_path } => {
                let title = format!("Copying {}", copy_path.file_name().unwrap().to_string_lossy());
                let tracker = modal_action.push_tracker(title.into());

                tracker.set_total(3);

                let data = tokio::fs::read(copy_path).await?;

                tracker.set_count(1);

                let mut hasher = Sha1::new();
                hasher.update(&data);
                let hash: [u8; 20] = hasher.finalize().into();

                // A file brought in by hand that's already known to be a project's build, such as
                // one identified when it was dropped onto the launcher
                if content_file.content_source != ContentSource::Manual {
                    self.mod_metadata_manager.set_content_source(hash, content_file.content_source.clone());
                }

                let hash_as_str = hex::encode(hash);

                let hash_folder = self.directories.content_library_dir.join(&hash_as_str[..2]);
                let _ = tokio::fs::create_dir_all(&hash_folder).await;
                let mut path = hash_folder.join(hash_as_str);

                let extension = match &content_file.path {
                    ContentInstallPath::InDotMinecraft(safe_path) => safe_path.extension().map(OsStr::new),
                    ContentInstallPath::InContentFolder { path, .. } => {
                        if let Some(path) = path {
                            path.extension().map(OsStr::new)
                        } else {
                            copy_path.extension()
                        }
                    },
                };

                if let Some(extension) = extension {
                    path.set_extension(extension);
                }

                let path: Arc<Path> = path.into();

                let mod_summary = {
                    let path = path.clone();
                    let mod_metadata_manager = self.mod_metadata_manager.clone();
                    let tracker = tracker.clone();
                    let extension = extension.map(OsString::from);
                    tokio::task::spawn_blocking(move || {
                        let valid_hash_on_disk = crate::fs::check_sha1_hash(&path, hash).unwrap_or(false);

                        tracker.set_count(2);

                        if !valid_hash_on_disk {
                            std::fs::write(&path, &data)?;
                        }

                        std::io::Result::Ok(mod_metadata_manager.get_bytes(&data, extension.as_deref()))
                    })
                    .await
                    .unwrap()?
                };

                tracker.set_count(3);

                let install_path = resolve_install_path(content_file.path.clone(), &mod_summary, || {
                    let Some(file_name) = copy_path.file_name() else {
                        return Err(ContentInstallError::NoFilename);
                    };
                    let Some(safe) = SafePath::from_std_path(Path::new(file_name)) else {
                        return Err(ContentInstallError::InvalidFilename(file_name.to_string_lossy().into()));
                    };
                    Ok(safe)
                })?;

                InstallFromContentLibrary {
                    from: path,
                    replace: content_file.replace_old.clone(),
                    install_path,
                    mod_summary,
                    dependencies: Default::default(),
                }
            },
        };

        if legacy::strict_target(content)
            && content.loader == Loader::Paper
            && matches!(content_install_file.mod_summary.extra, ContentType::BukkitPlugin)
            && !matches!(content_file.download, ContentDownload::File { .. })
        {
            legacy::check_beta_bukkit(&content_install_file.from).await?;
        }

        if let Some(installed_content_ids) = installed_content_ids
            && let Some(id) = &content_install_file.mod_summary.id
        {
            let unique = installed_content_ids.lock().summary_ids.insert(id.clone());
            if skip_if_already_installed && !unique {
                return Err(ContentInstallError::ContentAlreadyInstalled);
            }
        }

        Ok(content_install_file)
    }

    fn replace_aux_path(&self, replace: &Path, new_summary: &Arc<ContentSummary>, new_path: &Path) {
        let old_summary = self.mod_metadata_manager.get_path(&replace);
        if ContentSummary::is_unknown(&old_summary) {
            return;
        }

        let Some(old_aux_path) = crate::fs::pandora_aux_path(&old_summary.id, &old_summary.name, &replace) else {
            return;
        };

        if !old_aux_path.exists() {
            return;
        }

        if ContentSummary::is_unknown(&new_summary) {
            _ = std::fs::remove_file(&old_aux_path);
            return;
        }

        let Some(new_aux_path) = crate::fs::pandora_aux_path(&new_summary.id, &new_summary.name, new_path) else {
            _ = std::fs::remove_file(&old_aux_path);
            return;
        };

        if old_aux_path != new_aux_path {
            _ = std::fs::rename(&old_aux_path, &new_aux_path);
        }

        // Clear disabled_children when reinstalling a modpack to restore deleted mods
        if new_summary.extra.is_modpack()
            && let Ok(mut aux) = crate::fs::read_json::<AuxiliaryContentMeta>(&new_aux_path)
            && aux.disabled_children != Default::default()
        {
            aux.disabled_children = Default::default();
            if let Ok(bytes) = serde_json::to_vec(&aux) {
                _ = crate::fs::write_safe(&new_aux_path, &bytes);
            }
        }
    }

    /// Reinstalling a modpack should bring back any of its mods the user had deleted or disabled,
    /// so the record of those per-child overrides is dropped.
    fn clear_aux_for_modpack_reinstall(&self, mod_summary: &Arc<ContentSummary>, target_path: &Path) {
        if !mod_summary.extra.is_modpack() {
            return;
        }

        let Some(aux_path) = crate::fs::pandora_aux_path(&mod_summary.id, &mod_summary.name, target_path) else {
            return;
        };

        if !aux_path.exists() {
            return;
        }

        if let Ok(mut aux) = crate::fs::read_json::<AuxiliaryContentMeta>(&aux_path)
            && aux.disabled_children != Default::default()
        {
            log::info!("Clearing disabled_children for modpack reinstall at {:?}", target_path);
            aux.disabled_children = Default::default();
            if let Ok(bytes) = serde_json::to_vec(&aux) {
                _ = crate::fs::write_safe(&aux_path, &bytes);
            }
        }
    }

    fn replace_shaderpack_settings_path(old_path: &Path, new_path: &Path) {
        let old_txt = {
            let mut p = old_path.to_path_buf();
            p.add_extension("txt");
            p
        };
        let new_txt = {
            let mut p = new_path.to_path_buf();
            p.add_extension("txt");
            p
        };

        if old_txt != new_txt && old_txt.exists() && !new_txt.exists() {
            if let Err(err) = std::fs::rename(&old_txt, &new_txt) {
                log::error!("Failed to rename shaderpack settings file from {:?} to {:?}: {err}", old_txt, new_txt);
            }
        }
    }

    async fn download_file_into_library(
        &self,
        modal_action: &ModalAction,
        name: FilenameAndExtension,
        url: &Arc<str>,
        sha1: [u8; 20],
        size: usize,
        source: Option<ContentSource>,
        download_meta: ModrinthDownloadMeta,
    ) -> Result<(Arc<Path>, Arc<ContentSummary>), ContentInstallError> {
        let mut result = self
            .download_file_into_library_inner(
                modal_action,
                name,
                url.clone(),
                sha1,
                size,
                source,
                download_meta.clone(),
            )
            .await?;

        let mut curseforge_file_ids = Vec::new();

        let files = if let ContentType::ModrinthModpack { files, .. } = &result.1.extra {
            Some(files)
        } else if let ContentType::CurseforgeModpack {
            unknown_files, files, ..
        } = &result.1.extra
        {
            for unknown_file in unknown_files.iter() {
                curseforge_file_ids.push(unknown_file.file_id);
            }

            Some(files)
        } else {
            return Ok(result);
        };

        let mut tasks = Vec::new();
        let mut manual_downloads: Vec<ManualCurseforgeDownload> = Vec::new();

        if let Some(files) = files {
            for file in files.iter() {
                if let Some(summary) = &file.summary
                    && summary.hash == file.hash
                {
                    match &file.source {
                        ModpackFileSource::DownloadUrl { url, .. } => {
                            let source = content_source_from_url(&*url);
                            if let Some(source) = source {
                                self.mod_metadata_manager.set_content_source(file.hash, source);
                            }
                        },
                        ModpackFileSource::DownloadCurseforge { .. } => {},
                        ModpackFileSource::Builtin { .. } => {},
                    }
                    continue;
                }

                match &file.source {
                    ModpackFileSource::DownloadUrl { url, size } => {
                        let name = FilenameAndExtension {
                            filename: file.path.file_name().map(OsString::from),
                            extension: file.path.extension().map(OsString::from),
                        };

                        let meta = ModrinthDownloadMeta {
                            reason: ContentInstallReason::Modpack,
                            game_version: download_meta.game_version,
                            loader: download_meta.loader,
                        };
                        let source = content_source_from_url(&*url);
                        tasks.push(self.download_file_into_library_inner(
                            modal_action,
                            name,
                            url.clone(),
                            file.hash,
                            *size,
                            source,
                            meta,
                        ));
                    },
                    ModpackFileSource::DownloadCurseforge { file_id } => {
                        curseforge_file_ids.push(*file_id);
                    },
                    ModpackFileSource::Builtin { .. } => {},
                }
            }
        }

        if !curseforge_file_ids.is_empty() {
            // todo: grab semaphore and add progress bar to modal_action while fetching

            let files_result = self
                .meta
                .fetch(CurseforgeGetFilesMetadataItem(&CurseforgeGetFilesRequest {
                    file_ids: curseforge_file_ids,
                }))
                .await;

            if let Ok(files) = files_result {
                let mut manual_download_files = Vec::new();
                let mut manual_download_tasks = Vec::new();

                for file in files.data.iter() {
                    let sha1 = file
                        .hashes
                        .iter()
                        .find(|hash| hash.algo == CurseforgeHashAlgo::Sha1)
                        .map(|hash| &hash.value);
                    let Some(sha1) = sha1 else {
                        continue;
                    };

                    let mut hash = [0u8; 20];
                    let Ok(_) = hex::decode_to_slice(&**sha1, &mut hash) else {
                        log::warn!("File {} has invalid sha1: {}", file.file_name, sha1);
                        continue;
                    };

                    self.mod_metadata_manager.set_cached_curseforge_info(
                        file.id,
                        CachedCurseforgeFileInfo {
                            hash,
                            filename: file.file_name.clone(),
                            disabled_third_party_downloads: file.download_url.is_none(),
                        },
                    );

                    let Some(path) = SafePath::new(&file.file_name) else {
                        log::warn!("Skipping file because of invalid filename: {}", file.file_name);
                        continue;
                    };

                    let name = FilenameAndExtension {
                        filename: path.file_name().map(OsString::from),
                        extension: path.extension().map(OsString::from),
                    };

                    let meta = ModrinthDownloadMeta {
                        reason: ContentInstallReason::Modpack,
                        game_version: download_meta.game_version,
                        loader: download_meta.loader,
                    };
                    if let Some(download_url) = &file.download_url {
                        let source = ContentSource::CurseforgeProject {
                            project_id: file.mod_id,
                        };
                        tasks.push(self.download_file_into_library_inner(
                            modal_action,
                            name,
                            download_url.clone(),
                            hash,
                            file.file_length as usize,
                            Some(source),
                            meta,
                        ));
                    } else {
                        manual_download_files.push((file.clone(), hash));
                        manual_download_tasks.push(self.meta.fetch(CurseforgeProjectItem {
                            project_id: file.mod_id,
                        }));
                    }
                }

                if !manual_download_tasks.is_empty() {
                    let curseforge_projects = futures::future::join_all(manual_download_tasks).await;

                    let zipped = curseforge_projects.into_iter().zip(manual_download_files.into_iter());
                    for (project, (file, hash)) in zipped {
                        let Ok(project) = project else {
                            continue;
                        };

                        manual_downloads.push(ManualCurseforgeDownload::new(&file, &project, hash));
                    }
                }
            }
        }

        if manual_downloads.is_empty() {
            _ = futures::future::try_join_all(tasks).await;
        } else {
            _ = futures::join! {
                futures::future::try_join_all(tasks),
                self.create_manual_curseforge_download_session(manual_downloads),
            };
        }

        result.1 = self.mod_metadata_manager.get_path(&result.0);

        Ok(result)
    }

    async fn download_file_into_library_inner(
        &self,
        modal_action: &ModalAction,
        name: FilenameAndExtension,
        url: Arc<str>,
        sha1: [u8; 20],
        size: usize,
        source: Option<ContentSource>,
        download_meta: ModrinthDownloadMeta,
    ) -> Result<(Arc<Path>, Arc<ContentSummary>), ContentInstallError> {
        let hash_as_str = hex::encode(sha1);

        let hash_folder = self.directories.content_library_dir.join(&hash_as_str[..2]);
        let _ = tokio::fs::create_dir_all(&hash_folder).await;
        let mut path = hash_folder.join(hash_as_str);

        if let Some(extension) = name.extension {
            path.set_extension(extension);
        }

        let path: Arc<Path> = path.into();

        let _permit = crate::limits::content_install().await;

        let _signal = crate::fs::lock_file(path.clone()).await;

        let file_name = name.filename.clone();

        if let Some(source) = source {
            self.mod_metadata_manager.set_content_source(sha1, source);
        }

        let title = format!(
            "Downloading {}",
            file_name
                .as_deref()
                .map(|s| s.to_string_lossy())
                .unwrap_or(std::borrow::Cow::Borrowed("???"))
        );
        let tracker = modal_action.push_tracker(title.into());

        tracker.set_total(size);

        let valid_hash_on_disk = {
            let path = path.clone();
            tokio::task::spawn_blocking(move || crate::fs::check_sha1_hash(&path, sha1).unwrap_or(false))
                .await
                .unwrap()
        };

        if valid_hash_on_disk {
            tracker.set_count(size);
            tracker.set_finished(ProgressTrackerFinishType::Normal);
            let summary = self.mod_metadata_manager.get_path(&path);
            return Ok((path, summary));
        }

        let mut builder = self
            .http_client_provider
            .redirecting()
            .get(&*url)
            .header("modrinth-download-meta", serde_json::to_string(&download_meta).unwrap_or_default());

        if let Ok(url) = url::Url::parse(&*url) {
            if let Some(host) = url.host_str()
                && host.ends_with("forgecdn.net")
            {
                builder = builder.header("x-api-key", CURSEFORGE_API_KEY);
            }
        }

        let response = builder.send().await?;

        if response.status() != StatusCode::OK {
            return Err(ContentInstallError::NotOK(response.status()));
        }

        let mut file = std::fs::File::create(&path)?;

        use futures::StreamExt;
        let mut stream = response.bytes_stream();

        let mut total_bytes = 0;

        let mut hasher = Sha1::new();
        while let Some(item) = stream.next().await {
            let item = item?;

            total_bytes += item.len();
            tracker.add_count(item.len());

            hasher.write_all(&item)?;
            file.write_all(&item)?;
        }

        tracker.set_finished(ProgressTrackerFinishType::Normal);

        let actual_hash = hasher.finalize();

        let wrong_hash = *actual_hash != sha1;
        let wrong_size = total_bytes != size;

        if wrong_hash || wrong_size {
            let _ = file.set_len(0);
            drop(file);
            let _ = std::fs::remove_file(&path);

            if wrong_hash {
                log::warn!("Expected hash {}, got {}", hex::encode(sha1), hex::encode(actual_hash));
                return Err(ContentInstallError::WrongHash);
            } else if wrong_size {
                return Err(ContentInstallError::WrongFilesize);
            } else {
                unreachable!();
            }
        }

        let summary = self.mod_metadata_manager.get_path(&path);
        Ok((path, summary))
    }
}

fn determine_name_from_content(content: &[InstallFromContentLibrary]) -> Option<Arc<str>> {
    for content in content {
        if let Some(name) = &content.mod_summary.name {
            return Some(name.clone());
        }
    }
    None
}

fn url_to_filename(url: &str) -> Result<SafePath, ContentInstallError> {
    let parsed = url::Url::parse(url)?;

    let filename = parsed.path_segments().and_then(|s| s.last()).to_owned();

    let Some(filename) = filename else {
        return Err(ContentInstallError::NoFilename);
    };

    let Some(filename) = SafePath::new(filename) else {
        return Err(ContentInstallError::InvalidFilename(filename.into()));
    };

    Ok(filename)
}

fn content_source_from_url(url: &str) -> Option<ContentSource> {
    if let Some(remainder) = url.strip_prefix("https://cdn.modrinth.com/data/") {
        let (project_id, _) = remainder.split_once('/')?;
        return Some(ContentSource::ModrinthProject {
            project_id: project_id.into(),
        });
    }
    None
}

fn resolve_install_path(
    install_path: ContentInstallPath,
    summary: &ContentSummary,
    fallback_path: impl FnOnce() -> Result<SafePath, ContentInstallError>,
) -> Result<InstancePath, ContentInstallError> {
    match install_path {
        ContentInstallPath::InDotMinecraft(safe_path) => Ok(InstancePath::InDotMinecraft(safe_path)),
        ContentInstallPath::InContentFolder { folder, path } => {
            let Some(folder) = folder.or_else(|| summary.extra.content_folder()) else {
                return Err(ContentInstallError::UnableToDetermineContentType);
            };

            let path = if let Some(path) = path {
                path
            } else {
                (fallback_path)()?
            };

            Ok(InstancePath::InContentFolder { folder, path })
        },
    }
}
