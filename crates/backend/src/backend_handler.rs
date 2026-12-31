use std::{
    borrow::Cow,
    io::{BufRead, Read},
    path::PathBuf,
    sync::{Arc, atomic::Ordering},
    time::{Duration, Instant, SystemTime},
};

use auth::{credentials::AccountCredentials, models::MinecraftAccessToken, secret::PlatformSecretStorage};
use bridge::{
    hytale::HytaleModChange,
    install::{ContentDownload, ContentInstall, ContentInstallFile, ContentInstallPath, InstallTarget},
    instance::{ContentFolder, ContentSummary, ContentType, InstanceContentID, InstanceID},
    keep_alive::KeepAlive,
    message::{
        AccountCapesResult, AccountSkinResult, EmbeddedOrRaw, GameOutputMsg, LogFiles, LogSource, MessageToBackend,
        MessageToFrontend, QuickPlayLaunch,
    },
    meta::MetadataResult,
    modal_action::{ModalAction, ModalActionVisitUrl, ProgressTrackerFinishType},
    serial::AtomicOptionSerial,
};
use enum_map::EnumMap;
use futures::TryFutureExt;
use rand::RngCore;
use rustc_hash::{FxHashMap, FxHashSet};
use schema::{
    auxiliary::AuxiliaryContentMeta,
    content::{ContentInstallReason, ContentSource},
    curseforge::{
        CachedCurseforgeFileInfo, CurseforgeFingerprintRequest, CurseforgeGetModFilesRequest, CurseforgeHashAlgo,
    },
    game::{GameId, InstanceKind},
    loader::Loader,
    minecraft_profile::{MinecraftProfileResponse, SkinVariant},
    modrinth::{ModrinthLoader, ModrinthVersionsFromHashesRequest},
    version::{LaunchArgument, LaunchArgumentValue},
};
use serde::{Deserialize, Serialize};
use strum::IntoEnumIterator;
use tokio::{io::AsyncBufReadExt, sync::TryAcquireError};
use ustr::Ustr;
use uuid::Uuid;

use bridge::message::PlayerLookupResult;

use crate::{
    BackendState, CachedMinecraftProfile, LoginError,
    account::BackendAccount,
    arcfactory::ArcStrFactory,
    fs::FolderChanges,
    instance::Instance,
    launch::{ArgumentExpansionKey, LaunchError, hooks},
    log_reader,
    metadata::{
        items::{
            AssetsIndexMetadataItem, CurseforgeChangelogMetadataItem, CurseforgeFingerprintMetadataItem,
            CurseforgeGetModFilesMetadataItem, CurseforgeSearchMetadataItem, FabricGameVersionsMetadataItem,
            FabricLoaderManifestMetadataItem, ForgeInstallerMavenMetadataItem, MinecraftVersionManifestMetadataItem,
            MinecraftVersionMetadataItem, ModrinthChangelogMetadataItem, ModrinthProjectMetadataItem,
            ModrinthProjectVersionsMetadataItem, ModrinthSearchMetadataItem, ModrinthV3VersionUpdateMetadataItem,
            ModrinthVersionUpdateMetadataItem, ModrinthVersionsFromHashesMetadataItem,
            MojangJavaRuntimeComponentMetadataItem, MojangJavaRuntimesMetadataItem, NeoforgeInstallerMavenMetadataItem,
            VersionUpdateParameters, VersionV3LoaderFields, VersionV3UpdateParameters,
        },
        manager::MetaLoadError,
    },
    mod_metadata::{ContentUpdateAction, ContentUpdateKey},
    skin_manager::SkinManager,
};

impl BackendState {
    fn logs_folder(&self, source: &LogSource) -> Option<PathBuf> {
        let game_folder = match source {
            LogSource::Instance(id) => self.instance_state.read().instances.get(*id)?.dot_minecraft_path.clone(),
            LogSource::Folder(folder) => folder.clone(),
        };
        Some(game_folder.join("logs"))
    }

    pub async fn handle_message(self: &Arc<Self>, message: MessageToBackend) {
        match message {
            MessageToBackend::RequestMetadata { request, force_reload } => {
                let meta = self.meta.clone();
                let send = self.send.clone();
                tokio::task::spawn(async move {
                    let (result, keep_alive_handle) = match request {
                        bridge::meta::MetadataRequest::MinecraftVersionManifest => {
                            let (result, handle) =
                                meta.fetch_with_keepalive(MinecraftVersionManifestMetadataItem, force_reload).await;
                            (result.map(MetadataResult::MinecraftVersionManifest), handle)
                        },
                        bridge::meta::MetadataRequest::FabricLoaderManifest(loader) => {
                            let Some(fabric) = loader.fabric_meta() else {
                                return;
                            };
                            let (result, handle) =
                                meta.fetch_with_keepalive(FabricLoaderManifestMetadataItem(fabric), force_reload).await;
                            (result.map(MetadataResult::FabricLoaderManifest), handle)
                        },
                        bridge::meta::MetadataRequest::FabricGameVersions(loader) => {
                            let Some(fabric) = loader.fabric_meta() else {
                                return;
                            };
                            let (result, handle) =
                                meta.fetch_with_keepalive(FabricGameVersionsMetadataItem(fabric), force_reload).await;
                            (result.map(MetadataResult::FabricGameVersions), handle)
                        },
                        bridge::meta::MetadataRequest::ForgeMavenManifest => {
                            let (result, handle) =
                                meta.fetch_with_keepalive(ForgeInstallerMavenMetadataItem, force_reload).await;
                            (result.map(MetadataResult::ForgeMavenManifest), handle)
                        },
                        bridge::meta::MetadataRequest::NeoforgeMavenManifest => {
                            let (result, handle) =
                                meta.fetch_with_keepalive(NeoforgeInstallerMavenMetadataItem, force_reload).await;
                            (result.map(MetadataResult::NeoforgeMavenManifest), handle)
                        },
                        bridge::meta::MetadataRequest::ModrinthSearch(ref search) => {
                            let (result, handle) =
                                meta.fetch_with_keepalive(ModrinthSearchMetadataItem(search), force_reload).await;
                            (result.map(MetadataResult::ModrinthSearchResult), handle)
                        },
                        bridge::meta::MetadataRequest::ModrinthProjectVersions(ref project_versions) => {
                            let (result, handle) = meta
                                .fetch_with_keepalive(
                                    ModrinthProjectVersionsMetadataItem(project_versions.clone()),
                                    force_reload,
                                )
                                .await;
                            (result.map(MetadataResult::ModrinthProjectVersionsResult), handle)
                        },
                        bridge::meta::MetadataRequest::ModrinthProject(ref project) => {
                            let (result, handle) =
                                meta.fetch_with_keepalive(ModrinthProjectMetadataItem(project), force_reload).await;
                            (result.map(MetadataResult::ModrinthProjectResult), handle)
                        },
                        bridge::meta::MetadataRequest::ModrinthChangelog(ref request) => {
                            let (result, handle) =
                                meta.fetch_with_keepalive(ModrinthChangelogMetadataItem(request), force_reload).await;
                            (result.map(MetadataResult::ModrinthChangelogResult), handle)
                        },
                        bridge::meta::MetadataRequest::CurseforgeSearch(ref search) => {
                            let (result, handle) =
                                meta.fetch_with_keepalive(CurseforgeSearchMetadataItem(search), force_reload).await;
                            (result.map(MetadataResult::CurseforgeSearchResult), handle)
                        },
                        bridge::meta::MetadataRequest::CurseforgeGetModFiles(ref request) => {
                            let (result, handle) = meta
                                .fetch_with_keepalive(CurseforgeGetModFilesMetadataItem(request), force_reload)
                                .await;
                            (result.map(MetadataResult::CurseforgeGetModFilesResult), handle)
                        },
                        bridge::meta::MetadataRequest::CurseforgeChangelog(ref request) => {
                            let (result, handle) =
                                meta.fetch_with_keepalive(CurseforgeChangelogMetadataItem(request), force_reload).await;
                            (result.map(MetadataResult::CurseforgeChangelogResult), handle)
                        },
                        bridge::meta::MetadataRequest::ModrinthDisclosures(ref request) => {
                            let (result, handle) = meta
                                .fetch_with_keepalive(
                                    crate::metadata::items::ModrinthDisclosuresMetadataItem(request),
                                    force_reload,
                                )
                                .await;
                            (result.map(MetadataResult::ModrinthDisclosuresResult), handle)
                        },
                        bridge::meta::MetadataRequest::CurseforgeMod(ref request) => {
                            let (result, handle) = meta
                                .fetch_with_keepalive(
                                    crate::metadata::items::CurseforgeModMetadataItem(request),
                                    force_reload,
                                )
                                .await;
                            (result.map(MetadataResult::CurseforgeModResult), handle)
                        },
                        bridge::meta::MetadataRequest::CurseforgeDescription(ref request) => {
                            let (result, handle) = meta
                                .fetch_with_keepalive(
                                    crate::metadata::items::CurseforgeDescriptionMetadataItem(request),
                                    force_reload,
                                )
                                .await;
                            (result.map(MetadataResult::CurseforgeDescriptionResult), handle)
                        },
                    };
                    let result = result.map_err(|err| format!("{}", err).into());
                    send.send(MessageToFrontend::MetadataResult {
                        request,
                        result,
                        keep_alive_handle,
                    });
                });
            },
            MessageToBackend::RequestLoadWorlds { id } => {
                tokio::task::spawn(Instance::load_worlds(self.clone(), id));
            },
            MessageToBackend::InspectDroppedFile { path, channel } => {
                let this = self.clone();
                tokio::task::spawn(async move {
                    _ = channel.send(this.inspect_dropped_file(path).await);
                });
            },
            MessageToBackend::ResolveProject { input, channel } => {
                let this = self.clone();
                tokio::task::spawn(async move {
                    _ = channel.send(this.resolve_project_input(&input).await);
                });
            },
            MessageToBackend::SearchProjects { query, channel } => {
                let this = self.clone();
                tokio::task::spawn(async move {
                    _ = channel.send(this.search_projects(&query).await);
                });
            },
            MessageToBackend::InstallDroppedFiles {
                files,
                target,
                modal_action,
            } => {
                self.install_dropped_files(files, target, modal_action).await;
            },
            MessageToBackend::SetContentProject {
                id,
                content_folder,
                hashes,
                source,
            } => {
                self.set_content_project(id, content_folder, &hashes, source);
            },
            MessageToBackend::AddDatapackToWorld { id, datapack, world } => {
                self.add_datapack_to_world(id, &datapack, &world);
            },
            MessageToBackend::RequestLoadServers { id } => {
                tokio::task::spawn(Instance::load_servers(self.clone(), id));
            },
            MessageToBackend::RequestLoadScreenshots { id } => {
                tokio::task::spawn(Instance::load_screenshots(self.clone(), id));
            },
            MessageToBackend::DeleteScreenshots { id, path } => {
                let mut instance_state = self.instance_state.write();
                let Some(instance) = instance_state.instances.get_mut(id) else {
                    self.send.send_error("Unable to find instance, unknown id");
                    return;
                };
                if !path.starts_with(&*instance.screenshots_path) {
                    self.send.send_error("Unable to delete screenshot, invalid path");
                    return;
                }

                if let Err(err) = std::fs::remove_file(&path) {
                    log::warn!("Unable to delete screenshot {:?}: {err}", path);
                }
                instance.mark_screenshots_dirty(self, true);
            },
            MessageToBackend::ReorderServers {
                id,
                from_index,
                to_index,
            } => {
                tokio::task::spawn(Instance::reorder_servers(self.clone(), id, from_index, to_index));
            },
            MessageToBackend::RequestLoadContentFolder { id, content_folder } => {
                tokio::task::spawn(Instance::load_content(self.clone(), id, content_folder));
            },
            MessageToBackend::CreateInstance {
                name,
                version,
                loader,
                icon,
                group,
            } => {
                self.create_instance(&name, &version, loader, icon, group);
            },
            MessageToBackend::DeleteInstance { id } => {
                self.delete_instance(id);
            },
            MessageToBackend::DuplicateInstance {
                id,
                name,
                version,
                modal_action,
            } => {
                let backend = self.clone();
                tokio::task::spawn(async move {
                    crate::duplicate::duplicate_instance(backend, id, &name, version, modal_action).await;
                });
            },
            MessageToBackend::ExportInstance {
                id,
                format,
                options,
                output,
                modal_action,
            } => {
                let backend = self.clone();
                tokio::task::spawn(async move {
                    crate::export::export_instance(backend, id, format, options, output, modal_action).await;
                });
            },
            MessageToBackend::ExportHorizon {
                home,
                options,
                output,
                modal_action,
            } => {
                let backend = self.clone();
                tokio::task::spawn(async move {
                    crate::export::export_horizon(backend, home, options, output, modal_action).await;
                });
            },
            MessageToBackend::RenameInstance { id, name } => {
                self.rename_instance(id, &name).await;
            },
            MessageToBackend::SetInstanceMinecraftVersion { id, version } => {
                if let Some(instance) = self.instance_state.write().instances.get_mut(id) {
                    instance.configuration.modify(|configuration| {
                        configuration.minecraft_version = version;
                    });
                }
            },
            MessageToBackend::SetInstanceLoader { id, loader } => {
                if let Some(instance) = self.instance_state.write().instances.get_mut(id) {
                    instance.configuration.modify(|configuration| {
                        configuration.loader = loader;
                        configuration.preferred_loader_version = None;
                    });
                }
            },
            MessageToBackend::SetInstancePreferredAccount { id, account } => {
                if let Some(instance) = self.instance_state.write().instances.get_mut(id) {
                    instance.configuration.modify(|configuration| {
                        configuration.preferred_account = account;
                    });
                }
            },
            MessageToBackend::SetInstancePreferredLoaderVersion { id, loader_version } => {
                if let Some(instance) = self.instance_state.write().instances.get_mut(id) {
                    instance.configuration.modify(|configuration| {
                        configuration.preferred_loader_version = loader_version.map(Ustr::from);
                    });
                }
            },
            MessageToBackend::SetInstanceUpdateChannel { id, update_channel } => {
                if let Some(instance) = self.instance_state.write().instances.get_mut(id) {
                    instance.configuration.modify(|configuration| {
                        configuration.update_channel = update_channel;
                    });
                }
            },
            MessageToBackend::SetInstanceDisableFileSyncing {
                id,
                disable_file_syncing,
            } => {
                if let Some(instance) = self.instance_state.write().instances.get_mut(id) {
                    instance.configuration.modify(|configuration| {
                        configuration.disable_file_syncing = disable_file_syncing;
                    });
                }
                self.apply_syncing_to_instance(id);
            },
            MessageToBackend::SetInstanceSandboxing { id, sandbox } => {
                if let Some(instance) = self.instance_state.write().instances.get_mut(id) {
                    instance.configuration.modify(|configuration| {
                        configuration.sandbox = sandbox;
                    });
                }
            },
            MessageToBackend::SetInstanceSandboxNetworkAccess {
                id,
                sandbox_network_access,
            } => {
                if let Some(instance) = self.instance_state.write().instances.get_mut(id) {
                    instance.configuration.modify(|configuration| {
                        configuration.sandbox_network_access = sandbox_network_access;
                    });
                }
            },
            MessageToBackend::SetInstanceJarMods { id, enabled } => {
                if let Some(instance) = self.instance_state.write().instances.get_mut(id) {
                    if enabled && let Err(error) = std::fs::create_dir_all(instance.dot_minecraft_path.join("jarmods"))
                    {
                        self.send.send_error(format!("Cannot create jarmods directory: {error}"));
                        return;
                    }
                    instance.configuration.modify(|configuration| configuration.jar_mods = enabled);
                    self.send.send(instance.create_modify_message());
                }
            },
            MessageToBackend::SetInstanceOldSkins { id, old_skins } => {
                if let Some(instance) = self.instance_state.write().instances.get_mut(id) {
                    instance.configuration.modify(|configuration| {
                        configuration.old_skins = old_skins;
                    });
                }
            },
            MessageToBackend::SetInstanceSkipIntegrityChecks {
                id,
                skip_integrity_checks,
            } => {
                if let Some(instance) = self.instance_state.write().instances.get_mut(id) {
                    instance.configuration.modify(|configuration| {
                        configuration.skip_integrity_checks = skip_integrity_checks;
                    });
                }
            },
            MessageToBackend::SetInstanceMemory { id, memory } => {
                if let Some(instance) = self.instance_state.write().instances.get_mut(id) {
                    instance.configuration.modify(|configuration| {
                        configuration.memory = Some(memory);
                    });
                }
            },
            MessageToBackend::SetInstanceWrapperCommand { id, wrapper_command } => {
                if let Some(instance) = self.instance_state.write().instances.get_mut(id) {
                    instance.configuration.modify(|configuration| {
                        configuration.wrapper_command = Some(wrapper_command);
                    });
                }
            },
            MessageToBackend::SetInstanceLaunchHooks {
                id,
                pre_launch,
                post_exit,
            } => {
                if let Some(instance) = self.instance_state.write().instances.get_mut(id) {
                    instance.configuration.modify(|configuration| {
                        configuration.pre_launch_hook = Some(pre_launch);
                        configuration.post_exit_hook = Some(post_exit);
                    });
                }
            },
            MessageToBackend::SetInstanceJvmFlags { id, jvm_flags } => {
                if let Some(instance) = self.instance_state.write().instances.get_mut(id) {
                    instance.configuration.modify(|configuration| {
                        configuration.jvm_flags = Some(jvm_flags);
                    });
                }
            },
            MessageToBackend::SetInstanceJvmBinary { id, jvm_binary } => {
                if let Some(instance) = self.instance_state.write().instances.get_mut(id) {
                    instance.configuration.modify(|configuration| {
                        configuration.jvm_binary = Some(jvm_binary);
                    });
                }
            },
            MessageToBackend::SetInstanceJavaRuntime { id, java_runtime } => {
                if let Some(instance) = self.instance_state.write().instances.get_mut(id) {
                    instance.configuration.modify(|configuration| {
                        configuration.java_runtime = Some(java_runtime);
                    });
                }
            },
            MessageToBackend::SetInstanceLinuxWrapper { id, linux_wrapper } => {
                if let Some(instance) = self.instance_state.write().instances.get_mut(id) {
                    instance.configuration.modify(|configuration| {
                        configuration.linux_wrapper = Some(linux_wrapper);
                    });
                }
            },
            MessageToBackend::SetInstanceSystemLibraries { id, system_libraries } => {
                if let Some(instance) = self.instance_state.write().instances.get_mut(id) {
                    instance.configuration.modify(|configuration| {
                        configuration.system_libraries = Some(system_libraries);
                    });
                }
            },
            MessageToBackend::SetInstanceIcon { id, icon } => {
                let root_path = if let Some(instance) = self.instance_state.write().instances.get_mut(id) {
                    let root_path = instance.root_path.clone();
                    instance.configuration.modify(|configuration| {
                        configuration.instance_fallback_icon = None;
                        if let Some(EmbeddedOrRaw::Embedded(ref e)) = icon {
                            configuration.instance_fallback_icon = Some(Ustr::from(e));
                        }
                    });
                    root_path
                } else {
                    return;
                };

                match icon {
                    Some(EmbeddedOrRaw::Raw(image_bytes)) => {
                        // Refused before anything is written, so an unsupported
                        // file leaves the old icon alone instead of replacing it
                        // with something that can't be drawn.
                        let Some(format) = crate::instance::IconFormat::from_bytes(&image_bytes) else {
                            self.send.send_error("Unable to apply icon: only png and gif are supported");
                            return;
                        };

                        format.clear_others(&root_path);
                        if let Err(err) = crate::fs::write_safe(&root_path.join(format.file_name()), &*image_bytes) {
                            log::error!("Unable to save instance icon: {:?}", err);
                            self.send.send_error("Unable to save instance icon");
                            return;
                        }
                        if let Some(instance) = self.instance_state.write().instances.get_mut(id) {
                            instance.icon = Some(image_bytes);
                            self.send.send(instance.create_modify_message());
                        }
                    },
                    Some(EmbeddedOrRaw::Embedded(_)) | None => {
                        crate::instance::clear_icon(&root_path);
                        if let Some(instance) = self.instance_state.write().instances.get_mut(id) {
                            instance.icon = None;
                            self.send.send(instance.create_modify_message());
                        }
                    },
                }
            },
            MessageToBackend::KillInstance { id } => {
                let mut instance_state = self.instance_state.write();
                let Some(instance) = instance_state.instances.get_mut(id) else {
                    self.send.send_error("Can't kill instance, unknown id");
                    return;
                };

                if instance.processes.is_empty() && instance.closing_processes.is_empty() {
                    self.send.send_error("Can't kill instance, instance wasn't running");
                    return;
                }

                self.kill_instance(instance);
            },
            MessageToBackend::StartInstanceByName { name, quick_play } => {
                let mut id = None;

                for instance in self.instance_state.read().instances.iter() {
                    if !instance.configuration.get_ref().is_for(GameId::Minecraft, InstanceKind::Client) {
                        continue;
                    }
                    if instance.name == &name {
                        id = Some(instance.id);
                        break;
                    } else if instance.name.eq_ignore_ascii_case(&name) {
                        id = Some(instance.id);
                    }
                }

                if let Some(id) = id {
                    self.start_instance_installing_preset(id, quick_play, None, Default::default()).await
                }
            },
            MessageToBackend::StartInstance {
                id,
                quick_play,
                live_game_output,
                modal_action,
            } => {
                self.start_instance_installing_preset(id, quick_play, live_game_output, modal_action)
                    .await
            },
            MessageToBackend::CreatePresetInstances { legacy_preset, result } => {
                let backend = self.clone();
                tokio::task::spawn(async move {
                    _ = result.send(backend.create_preset_instances(legacy_preset).await);
                });
            },
            MessageToBackend::SetContentEnabled {
                id,
                content_ids: mod_ids,
                enabled,
            } => {
                let mut instance_state = self.instance_state.write();
                let Some(instance) = instance_state.instances.get_mut(id) else {
                    return;
                };

                let mut cannot_modify_while_running = false;
                let original_mods_dir = instance.frozen_mods_folder.then(|| instance.root_path.join("original_mods"));
                let mut original_mod_changes = instance.frozen_mods_folder.then(|| FolderChanges::no_changes());

                for mod_id in mod_ids {
                    if let Some((instance_mod, folder)) = instance.try_get_content(mod_id) {
                        if instance_mod.enabled == enabled {
                            continue;
                        }

                        if folder == ContentFolder::Mods
                            && !instance.processes.is_empty()
                            && !self.config.lock().get().allow_modify_while_running
                        {
                            cannot_modify_while_running = true;
                            continue;
                        }

                        let relative_path = &instance_mod.relative_path;
                        let new_relative_path = relative_path.with_toggled_extension("disabled");

                        let folder_path = if folder == ContentFolder::Mods
                            && let Some(ref orig) = original_mods_dir
                        {
                            orig
                        } else {
                            &*instance.content_state[folder].path
                        };

                        let current_path = relative_path.to_path(folder_path);
                        let new_path = new_relative_path.to_path(folder_path);

                        if std::fs::rename(&current_path, &new_path).is_ok() {
                            if folder == ContentFolder::Mods
                                && let Some(changes) = &mut original_mod_changes
                            {
                                changes.dirty_path(relative_path.clone());
                                changes.dirty_path(new_relative_path);
                            }
                        }
                    }
                }

                if cannot_modify_while_running {
                    self.send.send_warning("Cannot modify mods folder while instance is running");
                }
                if let Some(original_mod_changes) = original_mod_changes {
                    instance.mark_content_dirty(self, ContentFolder::Mods, original_mod_changes, false);
                }
                self.send.send(MessageToFrontend::Refresh);
            },
            MessageToBackend::SetContentChildEnabled {
                id,
                content_id: mod_id,
                child_id,
                child_name,
                child_filename,
                disabled_default,
                enabled,
            } => {
                let mut instance_state = self.instance_state.write();
                if let Some(instance) = instance_state.instances.get_mut(id)
                    && let Some((instance_mod, folder)) = instance.try_get_content(mod_id)
                {
                    let directories = instance.get_active_content_directories();

                    let aux_path = crate::fs::pandora_aux_path_for_content(&directories, instance_mod);
                    let Some(aux_path) = aux_path else {
                        return;
                    };

                    if folder == ContentFolder::Mods
                        && !instance.processes.is_empty()
                        && !self.config.lock().get().allow_modify_while_running
                    {
                        self.send.send_warning("Cannot modify mods folder while instance is running");
                        return;
                    }

                    let mut aux: AuxiliaryContentMeta = crate::fs::read_json(&aux_path).unwrap_or_default();

                    let mut changed = false;

                    if disabled_default {
                        if enabled {
                            if let Some(child_id) = child_id {
                                changed |= aux.disabled_children.enabled_ids.insert(child_id);
                            } else if let Some(child_name) = child_name {
                                changed |= aux.disabled_children.enabled_names.insert(child_name);
                            } else {
                                changed |= aux.disabled_children.enabled_filenames.insert(child_filename);
                            }
                        } else {
                            if let Some(child_id) = child_id {
                                changed |= aux.disabled_children.enabled_ids.remove(&child_id);
                            }
                            if let Some(child_name) = child_name {
                                changed |= aux.disabled_children.enabled_names.remove(&child_name);
                            }
                            changed |= aux.disabled_children.enabled_filenames.remove(&child_filename);
                        }
                    } else {
                        if enabled {
                            if let Some(child_id) = child_id {
                                changed |= aux.disabled_children.disabled_ids.remove(&child_id);
                            }
                            if let Some(child_name) = child_name {
                                changed |= aux.disabled_children.disabled_names.remove(&child_name);
                            }
                            changed |= aux.disabled_children.disabled_filenames.remove(&child_filename);
                        } else {
                            if let Some(child_id) = child_id {
                                changed |= aux.disabled_children.disabled_ids.insert(child_id);
                            } else if let Some(child_name) = child_name {
                                changed |= aux.disabled_children.disabled_names.insert(child_name);
                            } else {
                                changed |= aux.disabled_children.disabled_filenames.insert(child_filename);
                            }
                        }
                    }

                    if changed {
                        let bytes = match serde_json::to_vec(&aux) {
                            Ok(bytes) => bytes,
                            Err(err) => {
                                log::error!("Unable to serialize AuxiliaryContentMeta: {err:?}");
                                self.send.send_error("Unable to serialize AuxiliaryContentMeta");
                                return;
                            },
                        };
                        if let Err(err) = crate::fs::write_safe(&aux_path, &bytes) {
                            log::error!("Unable to save aux meta: {err:?}");
                            self.send.send_error("Unable to save aux meta");
                        }
                        if instance.frozen_mods_folder {
                            let mut changes = FolderChanges::no_changes();
                            changes.dirty_path(instance_mod.relative_path.clone());
                            instance.mark_content_dirty(self, ContentFolder::Mods, changes, false);
                        }
                    }

                    self.send.send(MessageToFrontend::Refresh);
                }
            },
            MessageToBackend::DownloadContentChildren {
                id,
                content_id,
                modal_action,
            } => {
                let (summary, loader, minecraft_version) = {
                    let mut instance_state = self.instance_state.write();
                    let Some(instance) = instance_state.instances.get_mut(id) else {
                        return;
                    };
                    let Some((summary, _)) = instance.try_get_content(content_id) else {
                        return;
                    };
                    let summary = summary.clone();
                    let configuration = instance.configuration.get();
                    (summary, configuration.loader, configuration.minecraft_version)
                };

                let this = self.clone();
                tokio::spawn(async move {
                    this.download_modpack_children(&summary, loader, minecraft_version, &modal_action).await;
                    if let Some(instance) = this.instance_state.write().instances.get_mut(id) {
                        let mut changes = FolderChanges::no_changes();
                        changes.dirty_path(summary.relative_path.clone());
                        instance.mark_content_dirty(&this, ContentFolder::Mods, changes, true);
                    }
                    modal_action.set_finished();
                    this.send.send(MessageToFrontend::Refresh);
                });
            },
            MessageToBackend::DownloadAllMetadata => {
                self.download_all_metadata().await;
            },
            MessageToBackend::InstallContent { content, modal_action } => {
                let this = self.clone();

                tokio::spawn(async move {
                    this.install_content(content, modal_action.clone()).await;
                    modal_action.set_finished();
                    this.send.send(MessageToFrontend::Refresh);
                });
            },
            MessageToBackend::CreateInstanceFromFile { file, modal_action } => {
                let summary = self.mod_metadata_manager.get_path(&file);

                // Supports Modrinth (.mrpack) and CurseForge (exported .zip) modpacks.
                let (minecraft_version, loader) = match &summary.extra {
                    ContentType::ModrinthModpack { dependencies, .. } => {
                        let mut minecraft_version = None;
                        let mut loader = Loader::Vanilla;
                        // Modrinth has no id for the loaders of old versions, so a pack for one either
                        // goes by the loader's own name, as Pandora exports it, or says Fabric
                        for (key, value) in dependencies {
                            match &**key {
                                "forge" => loader = Loader::Forge,
                                "neoforge" => loader = Loader::NeoForge,
                                "fabric-loader" => loader = Loader::Fabric,
                                "babric" => loader = Loader::Babric,
                                "ornithefabric" => loader = Loader::OrnitheFabric,
                                "ornithequilt" => loader = Loader::OrnitheQuilt,
                                "legacyfabric" => loader = Loader::LegacyFabric,
                                "minecraft" => minecraft_version = Some(value.clone()),
                                _ => {},
                            }
                        }
                        (minecraft_version, loader)
                    },
                    ContentType::CurseforgeModpack { minecraft, .. } => {
                        (minecraft.version.clone(), minecraft.get_loader().unwrap_or(Loader::Vanilla))
                    },
                    _ => {
                        modal_action.set_finished_with_error(
                            "Not a supported modpack file (.mrpack or CurseForge .zip)".into(),
                        );
                        return;
                    },
                };

                let Some(name) = summary.name.clone() else {
                    modal_action.set_finished_with_error("Unable to determine name from modpack".into());
                    return;
                };

                let Some(minecraft_version) = minecraft_version else {
                    modal_action.set_finished_with_error("Unable to determine minecraft version from modpack".into());
                    return;
                };

                let content_install = ContentInstall {
                    target: InstallTarget::NewInstance {
                        loader_version: None,
                        name: Some(name),
                        icon: None,
                        group: None,
                    },
                    loader,
                    minecraft_version: minecraft_version.into(),
                    files: Arc::from([ContentInstallFile {
                        replace_old: None,
                        path: ContentInstallPath::automatic(),
                        download: ContentDownload::File { path: file },
                        content_source: ContentSource::Manual,
                        reason: ContentInstallReason::Standalone,
                    }]),
                };

                let this = self.clone();

                tokio::spawn(async move {
                    this.install_content(content_install, modal_action.clone()).await;
                    modal_action.set_finished();
                    this.send.send(MessageToFrontend::Refresh);
                });
            },
            MessageToBackend::DeleteContent {
                id,
                content_ids: mod_ids,
            } => {
                let mut instance_state = self.instance_state.write();
                let Some(instance) = instance_state.instances.get_mut(id) else {
                    self.send.send_error("Unable to find instance, unknown id");
                    return;
                };

                let mut cannot_modify_while_running = false;
                let directories = instance.get_active_content_directories();
                let mut original_mod_changes = instance.frozen_mods_folder.then(|| FolderChanges::no_changes());

                for mod_id in mod_ids {
                    let Some((instance_mod, folder)) = instance.try_get_content(mod_id) else {
                        self.send.send_error("Unable to delete mod, invalid id");
                        continue;
                    };

                    if folder == ContentFolder::Mods
                        && !instance.processes.is_empty()
                        && !self.config.lock().get().allow_modify_while_running
                    {
                        cannot_modify_while_running = true;
                        continue;
                    }

                    let content_path = directories.resolve(instance_mod.instance_path());
                    _ = std::fs::remove_file(&content_path);

                    let aux_path = crate::fs::pandora_aux_path_for_content(&directories, instance_mod);
                    if let Some(aux_path) = aux_path {
                        _ = std::fs::remove_file(aux_path);
                    }

                    if folder == ContentFolder::Mods
                        && let Some(changes) = &mut original_mod_changes
                    {
                        changes.dirty_path(instance_mod.relative_path.clone());
                    }
                }

                if cannot_modify_while_running {
                    self.send.send_warning("Cannot modify mods folder while instance is running");
                }

                if let Some(original_mod_changes) = original_mod_changes {
                    instance.mark_content_dirty(self, ContentFolder::Mods, original_mod_changes, false);
                }
            },
            MessageToBackend::SetContentLabel { id, content_ids, edit } => {
                let mut instance_state = self.instance_state.write();
                let Some(instance) = instance_state.instances.get_mut(id) else {
                    return;
                };

                // Two builds of the same mod share an auxiliary file, so each file is edited once
                let mut edited: FxHashSet<PathBuf> = FxHashSet::default();
                let mut frozen_edited: FxHashSet<PathBuf> = FxHashSet::default();
                let directories = instance.get_active_content_directories();

                for content_id in content_ids {
                    let Some((summary, folder)) = instance.try_get_content(content_id) else {
                        continue;
                    };
                    let Some(aux_path) = crate::fs::pandora_aux_path_for_content(&directories, summary) else {
                        continue;
                    };
                    if !edited.insert(aux_path.clone()) {
                        continue;
                    }

                    // A label only changes how the list looks, so unlike toggling or deleting it's
                    // allowed while the instance runs. While frozen the active mods folder is the
                    // `original_mods/` backup, so the edit lands where it survives the restore.
                    let frozen = folder == ContentFolder::Mods && instance.frozen_mods_folder;

                    match crate::fs::edit_aux_file(&aux_path, |aux| edit.apply_local(&mut aux.label)) {
                        Ok(true) if frozen => {
                            frozen_edited.insert(aux_path);
                        },
                        Ok(_) => {},
                        Err(err) => {
                            log::error!("Unable to save content label to {aux_path:?}: {err:?}");
                            self.send.send_error("Unable to save content label");
                        },
                    }
                }

                // The frozen mods list isn't re-read from disk while running; anything else is
                // picked up by the folder watcher
                if !frozen_edited.is_empty() {
                    instance.refresh_frozen_mods_aux(self, &frozen_edited);
                }
            },
            MessageToBackend::SetContentChildLabel {
                id,
                content_id,
                child_keys,
                edit,
            } => {
                let mut instance_state = self.instance_state.write();
                let Some(instance) = instance_state.instances.get_mut(id) else {
                    return;
                };
                let Some((summary, folder)) = instance.try_get_content(content_id) else {
                    return;
                };
                let directories = instance.get_active_content_directories();
                let Some(aux_path) = crate::fs::pandora_aux_path_for_content(&directories, summary) else {
                    return;
                };

                let frozen = folder == ContentFolder::Mods && instance.frozen_mods_folder;

                let result = crate::fs::edit_aux_file(&aux_path, |aux| {
                    schema::content_label::edit_child_label(&mut aux.child_labels, &child_keys, &edit)
                });

                match result {
                    Ok(true) if frozen => {
                        instance.refresh_frozen_mods_aux(self, &FxHashSet::from_iter([aux_path]));
                    },
                    Ok(_) => {},
                    Err(err) => {
                        log::error!("Unable to save content label to {aux_path:?}: {err:?}");
                        self.send.send_error("Unable to save content label");
                    },
                }
            },
            MessageToBackend::UpdateCheck {
                instance: id,
                modal_action,
            } => {
                let (loader, version, update_channel) =
                    if let Some(instance) = self.instance_state.write().instances.get_mut(id) {
                        let configuration = instance.configuration.get();
                        (configuration.loader, configuration.minecraft_version, configuration.update_channel)
                    } else {
                        self.send.send_error("Can't update instance, unknown id");
                        modal_action.set_finished_with_error("Can't update instance, unknown id".into());
                        return;
                    };

                let mut content = Vec::new();
                for folder in ContentFolder::iter() {
                    let Some(summaries) = Instance::load_content(self.clone(), id, folder).await else {
                        modal_action.set_finished();
                        return;
                    };
                    content.extend_from_slice(&*summaries);
                }

                let instance_modrinth_loader = loader.as_modrinth_loader();
                if instance_modrinth_loader == ModrinthLoader::Unknown {
                    modal_action.set_finished_with_error("Unable to update instance, unsupported loader".into());
                    return;
                }

                let tracker = modal_action.push_tracker("Checking content".into());
                tracker.set_total(content.len());

                let semaphore = crate::limits::downloads();

                let meta = self.meta.clone();

                let mut futures = Vec::new();

                struct UpdateResult {
                    mod_summary: Arc<ContentSummary>,
                    action: ContentUpdateAction,
                }

                {
                    // Scope is needed so await doesn't complain about the non-send RwLockReadGuard
                    let sources = self.mod_metadata_manager.read_content_sources();
                    for summary in content.iter() {
                        let source = sources.get(&summary.content_summary.hash);
                        let semaphore = &semaphore;
                        let meta = &meta;
                        let tracker = &tracker;
                        futures.push(async move {
                            match source {
                                ContentSource::Manual => {
                                    tracker.add_count(1);
                                    Ok(ContentUpdateAction::ManualInstall)
                                },
                                ContentSource::ModrinthUnknown | ContentSource::ModrinthProject { .. } => {
                                    let permit = semaphore.acquire().await.unwrap();

                                    let sha1: Arc<str> = hex::encode(summary.content_summary.hash).into();
                                    let result = async {
                                        for &version_types in update_channel.modrinth_version_types_with_fallback().iter() {
                                            let fetch_result = match &summary.content_summary.extra {
                                                ContentType::ModrinthModpack { .. } => {
                                                    meta.fetch(ModrinthV3VersionUpdateMetadataItem {
                                                        sha1: sha1.clone(),
                                                        params: VersionV3UpdateParameters {
                                                            loaders: ["mrpack".into()].into(),
                                                            loader_fields: VersionV3LoaderFields {
                                                                mrpack_loaders: [instance_modrinth_loader].into(),
                                                                game_versions: [version].into(),
                                                            },
                                                            version_types,
                                                        },
                                                    }).await
                                                },
                                                extra => {
                                                    let loaders = extra.modrinth_loaders_for(loader, &version);
                                                    meta.fetch(ModrinthVersionUpdateMetadataItem {
                                                        sha1: sha1.clone(),
                                                        params: VersionUpdateParameters {
                                                            loaders,
                                                            game_versions: [version].into(),
                                                            version_types,
                                                        }
                                                    }).await
                                                },
                                            };

                                            if !matches!(fetch_result, Err(MetaLoadError::NonOK(404))) {
                                                return fetch_result;
                                            }
                                        }

                                        Err(MetaLoadError::NonOK(404))
                                    }.await;

                                    drop(permit);

                                    tracker.add_count(1);

                                    if let Err(MetaLoadError::NonOK(404)) = result {
                                        return Ok(ContentUpdateAction::ErrorNotFound);
                                    }

                                    let result = result?;

                                    if let ContentSource::ModrinthProject { ref project_id } = source {
                                        if &result.0.project_id != project_id {
                                            log::error!("Refusing to update {:?}, mismatched project ids: expected {}, got {}",
                                                summary.content_summary.hash, project_id, &result.0.project_id);
                                            return Ok(ContentUpdateAction::ErrorNotFound);
                                        }
                                    }

                                    let install_file = result
                                        .0
                                        .files
                                        .iter()
                                        .find(|file| file.primary)
                                        .unwrap_or(result.0.files.first().unwrap());

                                    let mut latest_hash = [0u8; 20];
                                    let Ok(_) = hex::decode_to_slice(&*install_file.hashes.sha1, &mut latest_hash) else {
                                        return Ok(ContentUpdateAction::ErrorInvalidHash);
                                    };

                                    if latest_hash == summary.content_summary.hash {
                                        Ok(ContentUpdateAction::AlreadyUpToDate)
                                    } else {
                                        Ok(ContentUpdateAction::Modrinth {
                                            file: install_file.clone(),
                                            project_id: result.0.project_id.clone(),
                                        })
                                    }
                                },
                                ContentSource::CurseforgeProject { project_id } => {
                                    let permit = semaphore.acquire().await.unwrap();

                                    let mod_loader_type = summary.content_summary.extra.curseforge_loader_for(loader).map(|loader| loader as u32);

                                    let result = async {
                                        for &release_types in update_channel.curseforge_release_types_with_fallback().iter() {
                                            let fetch_result = meta.fetch(CurseforgeGetModFilesMetadataItem(
                                                &CurseforgeGetModFilesRequest {
                                                    mod_id: project_id,
                                                    game_version: Some(version),
                                                    mod_loader_type,
                                                    release_types: Some(release_types),
                                                    page_size: Some(1)
                                                }
                                            )).await;

                                            if match &fetch_result {
                                                Err(MetaLoadError::NonOK(404)) => false,
                                                Ok(files) => !files.data.is_empty(),
                                                Err(_) => true,
                                            } {
                                                return fetch_result;
                                            }
                                        }

                                        Err(MetaLoadError::NonOK(404))
                                    }.await;

                                    drop(permit);

                                    tracker.add_count(1);

                                    if let Err(MetaLoadError::NonOK(404)) = result {
                                        return Ok(ContentUpdateAction::ErrorNotFound);
                                    }

                                    let result = result?;

                                    let Some(file) = result.data.first() else {
                                        return Ok(ContentUpdateAction::ErrorNotFound);
                                    };

                                    if file.mod_id != project_id {
                                        log::error!("Refusing to update {:?}, mismatched project ids: expected {}, got {}",
                                            summary.content_summary.hash, project_id, file.mod_id);
                                        return Ok(ContentUpdateAction::ErrorNotFound);
                                    }

                                    let sha1 = file.hashes.iter()
                                        .find(|hash| hash.algo == CurseforgeHashAlgo::Sha1).map(|hash| &hash.value);
                                    let Some(sha1) = sha1 else {
                                        return Ok(ContentUpdateAction::ErrorInvalidHash);
                                    };

                                    let mut latest_hash = [0u8; 20];
                                    let Ok(_) = hex::decode_to_slice(&**sha1, &mut latest_hash) else {
                                        return Ok(ContentUpdateAction::ErrorInvalidHash);
                                    };

                                    if latest_hash == summary.content_summary.hash {
                                        Ok(ContentUpdateAction::AlreadyUpToDate)
                                    } else {
                                        Ok(ContentUpdateAction::Curseforge {
                                            file: file.clone(),
                                            project_id,
                                        })
                                    }
                                }
                            }
                        }.map_ok(|action| UpdateResult {
                            mod_summary: summary.content_summary.clone(),
                            action,
                        }));
                    }
                }

                let results: Result<Vec<UpdateResult>, MetaLoadError> = futures::future::try_join_all(futures).await;

                match results {
                    Ok(updates) => {
                        let mut meta_updates = self.mod_metadata_manager.updates.write();

                        for update in updates {
                            meta_updates.insert(
                                ContentUpdateKey {
                                    hash: update.mod_summary.hash,
                                    loader,
                                    version,
                                },
                                update.action,
                            );
                        }

                        drop(meta_updates);

                        if let Some(instance) = self.instance_state.write().instances.get_mut(id) {
                            for content_folder in ContentFolder::iter() {
                                instance.mark_content_dirty(self, content_folder, FolderChanges::all_dirty(), true);
                            }
                        }
                    },
                    Err(error) => {
                        tracker.set_finished(ProgressTrackerFinishType::Error);
                        modal_action.set_finished_with_error(format!("Error checking for updates: {}", error).into());
                        return;
                    },
                }

                tracker.set_finished(ProgressTrackerFinishType::Normal);
                modal_action.set_finished();
            },
            MessageToBackend::UpdateContent {
                instance: id,
                content_ids,
                modal_action,
            } => {
                let content_installs = if let Some(instance) = self.instance_state.write().instances.get_mut(id) {
                    let configuration = instance.configuration.get();
                    let (loader, minecraft_version) = (configuration.loader, configuration.minecraft_version);
                    let updates = self.mod_metadata_manager.updates.read();
                    let mut content_installs = Vec::with_capacity(content_ids.len());

                    for content_id in content_ids {
                        let Some((mod_summary, _)) = instance.try_get_content(content_id) else {
                            self.send.send_error("Can't update mod in instance, unknown mod id");
                            continue;
                        };

                        let Some(update_info) = updates
                            .get(&ContentUpdateKey {
                                hash: mod_summary.content_summary.hash,
                                loader,
                                version: minecraft_version,
                            })
                            .cloned()
                        else {
                            self.send.send_error("Can't update mod in instance, missing update action");
                            continue;
                        };

                        match update_info {
                            ContentUpdateAction::ErrorNotFound => {
                                self.send.send_error("Can't update mod in instance, 404 not found");
                                continue;
                            },
                            ContentUpdateAction::ErrorInvalidHash => {
                                self.send.send_error("Can't update mod in instance, returned invalid hash");
                                continue;
                            },
                            ContentUpdateAction::AlreadyUpToDate => {
                                self.send.send_error("Can't update mod in instance, already up-to-date");
                                continue;
                            },
                            ContentUpdateAction::ManualInstall => {
                                self.send.send_error("Can't update mod in instance, mod was manually installed");
                                continue;
                            },
                            ContentUpdateAction::Modrinth { file, project_id } => {
                                let Some(mut new_path) = mod_summary.relative_path.with_file_name(&*file.filename)
                                else {
                                    continue;
                                };
                                if !mod_summary.enabled {
                                    new_path = new_path.with_added_extension("disabled");
                                }

                                let mut hash = [0u8; 20];
                                let Ok(_) = hex::decode_to_slice(&*file.hashes.sha1, &mut hash) else {
                                    log::warn!("File {} has invalid sha1: {}", file.filename, file.hashes.sha1);
                                    continue;
                                };

                                content_installs.push(ContentInstall {
                                    target: InstallTarget::Instance(id),
                                    loader,
                                    minecraft_version,
                                    files: [ContentInstallFile {
                                        replace_old: Some(mod_summary.instance_path()),
                                        path: ContentInstallPath::InContentFolder {
                                            folder: Some(mod_summary.content_folder),
                                            path: Some(new_path),
                                        },
                                        download: ContentDownload::Url {
                                            url: file.url.clone(),
                                            sha1: hash,
                                            size: file.size,
                                        },
                                        content_source: ContentSource::ModrinthProject { project_id },
                                        reason: ContentInstallReason::Update,
                                    }]
                                    .into(),
                                });
                            },
                            ContentUpdateAction::Curseforge { file, project_id } => {
                                let Some(mut new_path) = mod_summary.relative_path.with_file_name(&file.file_name)
                                else {
                                    continue;
                                };
                                if !mod_summary.enabled {
                                    new_path = new_path.with_added_extension("disabled");
                                }

                                let sha1 = file
                                    .hashes
                                    .iter()
                                    .find(|hash| hash.algo == CurseforgeHashAlgo::Sha1)
                                    .map(|hash| &hash.value);
                                let Some(sha1) = sha1 else {
                                    self.send.send_error("Can't update mod in instance, missing sha1 hash");
                                    continue;
                                };

                                let mut hash = [0u8; 20];
                                let Ok(_) = hex::decode_to_slice(&**sha1, &mut hash) else {
                                    log::warn!("File {} has invalid sha1: {}", file.file_name, sha1);
                                    continue;
                                };

                                let Some(url) = file.download_url.clone() else {
                                    self.send.send_error(
                                        "Can't update mod in instance, author has blocked third party downloads",
                                    );
                                    continue;
                                };

                                content_installs.push(ContentInstall {
                                    target: InstallTarget::Instance(id),
                                    loader,
                                    minecraft_version,
                                    files: [ContentInstallFile {
                                        replace_old: Some(mod_summary.instance_path()),
                                        path: ContentInstallPath::InContentFolder {
                                            folder: Some(mod_summary.content_folder),
                                            path: Some(new_path),
                                        },
                                        download: ContentDownload::Url {
                                            url,
                                            sha1: hash,
                                            size: file.file_length as usize,
                                        },
                                        content_source: ContentSource::CurseforgeProject { project_id },
                                        reason: ContentInstallReason::Update,
                                    }]
                                    .into(),
                                });
                            },
                        }
                    }

                    content_installs
                } else {
                    self.send.send_error("Can't update mod in instance, unknown instance id");
                    modal_action.set_finished();
                    return;
                };

                for content_install in content_installs {
                    self.install_content(content_install, modal_action.clone()).await;
                }
                modal_action.set_finished();
                self.send.send(MessageToFrontend::Refresh);
            },
            MessageToBackend::UnzipModpack {
                id,
                content_id,
                modal_action,
            } => {
                let (summary, loader, minecraft_version, directories) =
                    if let Some(instance) = self.instance_state.write().instances.get_mut(id) {
                        let Some((summary, _)) = instance.try_get_content(content_id) else {
                            return;
                        };
                        let summary = summary.clone();

                        let cfg = instance.configuration.get();
                        (summary, cfg.loader, cfg.minecraft_version, instance.get_active_content_directories())
                    } else {
                        return;
                    };

                let modpack_path = directories.resolve(summary.instance_path());

                let mod_copies = self
                    .apply_modpack_and_collect_mods(loader, minecraft_version, &[summary], &directories, &modal_action)
                    .await;

                let copy_tracker = modal_action.push_tracker("Copying mod files".into());
                self.apply_copies_to_mods_dir(
                    mod_copies,
                    &directories.content_folders[ContentFolder::Mods],
                    &copy_tracker,
                );
                copy_tracker.set_finished(ProgressTrackerFinishType::Normal);

                if let Err(err) = std::fs::remove_file(modpack_path) {
                    self.send.send_error(format!("Unable to delete original modpack: {err}"));
                }

                modal_action.set_finished();
            },
            MessageToBackend::AssociateSource {
                instance_id,
                ids,
                origin,
            } => match origin {
                schema::content::ContentSourceOrigin::Manual => {
                    if let Some(instance) = self.instance_state.write().instances.get_mut(instance_id) {
                        for content_id in ids {
                            let Some((summary, _)) = instance.try_get_content(content_id) else {
                                self.send.send_error("Can't associate content with source, unknown content id");
                                continue;
                            };

                            self.mod_metadata_manager
                                .set_content_source(summary.content_summary.hash, ContentSource::Manual);
                        }
                    } else {
                        self.send.send_error("Can't associate content with source, unknown instance id");
                        return;
                    }
                },
                schema::content::ContentSourceOrigin::Modrinth => {
                    let mut hashes: FxHashMap<Arc<str>, Vec<(InstanceContentID, [u8; 20])>> = FxHashMap::default();
                    let mut changes: EnumMap<ContentFolder, FolderChanges> =
                        EnumMap::from_fn(|_| FolderChanges::no_changes());

                    if let Some(instance) = self.instance_state.write().instances.get_mut(instance_id) {
                        let content_directories = instance.get_active_content_directories();

                        for content_id in ids {
                            let Some((summary, folder)) = instance.try_get_content(content_id) else {
                                self.send.send_error("Can't associate content with source, unknown content id");
                                continue;
                            };

                            let Ok(sha512) =
                                crate::fs::get_sha512_hash(&content_directories.resolve(summary.instance_path()))
                            else {
                                self.send.send_error("Unable to get sha512 hash for content file");
                                continue;
                            };

                            changes[folder].dirty_path(summary.relative_path.clone());
                            hashes
                                .entry(hex::encode(sha512).into())
                                .or_default()
                                .push((content_id, summary.content_summary.hash));
                        }
                    } else {
                        self.send.send_error("Can't associate content with source, unknown instance id");
                        return;
                    }

                    let request = ModrinthVersionsFromHashesRequest {
                        hashes: hashes.keys().cloned().collect(),
                        algorithm: "sha512".into(),
                    };

                    let response = self.meta.fetch(ModrinthVersionsFromHashesMetadataItem(&request)).await;

                    let response = match response {
                        Ok(response) => response,
                        Err(err) => {
                            self.send.send_error(format!("Unable to get modrinth files from hashes: {err}"));
                            return;
                        },
                    };

                    for (sha512, version) in &response.0 {
                        let Some(version) = version else {
                            continue;
                        };
                        let Some(entries) = hashes.remove(sha512) else {
                            continue;
                        };
                        for (_, sha1) in entries.iter() {
                            self.mod_metadata_manager.set_content_source(
                                *sha1,
                                ContentSource::ModrinthProject {
                                    project_id: version.project_id.clone(),
                                },
                            );
                        }
                    }

                    if let Some(instance) = self.instance_state.write().instances.get_mut(instance_id) {
                        for remaining in hashes.values() {
                            for (content_id, _) in remaining {
                                let Some((summary, _)) = instance.try_get_content(*content_id) else {
                                    continue;
                                };

                                self.send.send_error(format!("Unable to find file on Modrinth: {}", &summary.filename));
                            }
                        }
                        // The source is only read when content loads, so the rows need reloading to show it
                        for (folder, changes) in changes {
                            instance.mark_content_dirty(self, folder, changes, true);
                        }
                    }
                },
                schema::content::ContentSourceOrigin::Curseforge => {
                    let mut fingerprints: FxHashMap<u32, FxHashMap<[u8; 20], InstanceContentID>> = FxHashMap::default();
                    let mut changes: EnumMap<ContentFolder, FolderChanges> =
                        EnumMap::from_fn(|_| FolderChanges::no_changes());

                    if let Some(instance) = self.instance_state.write().instances.get_mut(instance_id) {
                        let content_directories = instance.get_active_content_directories();

                        for content_id in ids {
                            let Some((summary, folder)) = instance.try_get_content(content_id) else {
                                self.send.send_error("Can't associate content with source, unknown content id");
                                continue;
                            };

                            let Ok(curseforge) =
                                crate::fs::get_curseforge_hash(&content_directories.resolve(summary.instance_path()))
                            else {
                                self.send.send_error("Unable to get curseforge hash for content file");
                                continue;
                            };

                            changes[folder].dirty_path(summary.relative_path.clone());
                            fingerprints
                                .entry(curseforge)
                                .or_default()
                                .insert(summary.content_summary.hash, content_id);
                        }
                    } else {
                        self.send.send_error("Can't associate content with source, unknown instance id");
                        return;
                    }

                    let request = CurseforgeFingerprintRequest {
                        fingerprints: fingerprints.keys().cloned().collect(),
                    };

                    let response = self.meta.fetch(CurseforgeFingerprintMetadataItem(&request)).await;

                    let response = match response {
                        Ok(response) => response,
                        Err(err) => {
                            self.send.send_error(format!("Unable to get curseforge files from fingerprints: {err}"));
                            return;
                        },
                    };

                    for fingerprint_match in response.data.exact_matches.iter() {
                        let file = &fingerprint_match.file;
                        let sha1 = file
                            .hashes
                            .iter()
                            .find(|hash| hash.algo == CurseforgeHashAlgo::Sha1)
                            .map(|hash| &hash.value);
                        let Some(sha1) = sha1 else {
                            continue;
                        };

                        let mut hash = [0_u8; 20];
                        if hex::decode_to_slice(&**sha1, &mut hash).is_err() {
                            continue;
                        }

                        let Some(expected_sha1_set) = fingerprints.get_mut(&fingerprint_match.file.file_fingerprint)
                        else {
                            continue;
                        };

                        if expected_sha1_set.remove(&hash).is_none() {
                            continue;
                        }

                        self.mod_metadata_manager.set_content_source(
                            hash,
                            ContentSource::CurseforgeProject {
                                project_id: file.mod_id,
                            },
                        );
                        self.mod_metadata_manager.set_cached_curseforge_info(
                            file.id,
                            CachedCurseforgeFileInfo {
                                hash,
                                filename: file.file_name.clone(),
                                disabled_third_party_downloads: file.download_url.is_none(),
                            },
                        );
                    }

                    if let Some(instance) = self.instance_state.write().instances.get_mut(instance_id) {
                        for remaining in fingerprints.values() {
                            for (_, content_id) in remaining {
                                let Some((summary, _)) = instance.try_get_content(*content_id) else {
                                    continue;
                                };

                                self.send
                                    .send_error(format!("Unable to find file on CurseForge: {}", &summary.filename));
                            }
                        }
                        // The source is only read when content loads, so the rows need reloading to show it
                        for (folder, changes) in changes {
                            instance.mark_content_dirty(self, folder, changes, true);
                        }
                    }
                },
            },
            MessageToBackend::Sleep5s => {
                tokio::time::sleep(Duration::from_secs(5)).await;
            },
            MessageToBackend::ReadLog { source, path, send } => {
                let frontend = self.send.clone();
                let serial = AtomicOptionSerial::default();

                let file = match std::fs::File::open(&path) {
                    Ok(file) => file,
                    Err(e) => {
                        let error = format!("Unable to read file: {e}");
                        for line in error.split('\n') {
                            let replaced = log_reader::replace(line.trim_ascii_end());
                            if send.send(replaced.into()).await.is_err() {
                                return;
                            }
                        }
                        frontend.send_with_serial(MessageToFrontend::Refresh, &serial);
                        return;
                    },
                };

                let mut reader = std::io::BufReader::new(file);
                let Ok(buffer) = reader.fill_buf() else {
                    return;
                };
                if buffer.len() >= 2 && buffer[0] == 0x1F && buffer[1] == 0x8B {
                    let gz_decoder = flate2::bufread::GzDecoder::new(reader);
                    let mut buf_reader = std::io::BufReader::new(gz_decoder);
                    tokio::task::spawn_blocking(move || {
                        let mut line = String::new();
                        let mut factory = ArcStrFactory::default();
                        loop {
                            match buf_reader.read_line(&mut line) {
                                Ok(0) => return,
                                Ok(_) => {
                                    let replaced = log_reader::replace(line.trim_ascii_end());
                                    if send.blocking_send(factory.create(&replaced)).is_err() {
                                        return;
                                    }
                                    line.clear();
                                    frontend.send_with_serial(MessageToFrontend::Refresh, &serial);
                                },
                                Err(e) => {
                                    let error = format!("Error while reading file: {e}");
                                    for line in error.split('\n') {
                                        let replaced = log_reader::replace(line.trim_ascii_end());
                                        if send.blocking_send(factory.create(&replaced)).is_err() {
                                            return;
                                        }
                                    }
                                    frontend.send_with_serial(MessageToFrontend::Refresh, &serial);
                                    return;
                                },
                            }
                        }
                    });
                    return;
                }

                // Replay the gzip probe through the same reader so a line crossing the
                // buffer boundary keeps all its bytes, including trailing whitespace.
                let initial_data = buffer.to_vec();
                let file = tokio::fs::File::from_std(reader.into_inner());
                let backend = Arc::downgrade(self);
                let log_path = path;
                tokio::task::spawn(async move {
                    let mut factory = ArcStrFactory::default();
                    let stream = tokio::io::AsyncReadExt::chain(initial_data.as_slice(), file);
                    let mut reader = tokio::io::BufReader::new(stream);
                    let mut line = Vec::new();
                    let is_running = || match &source {
                        LogSource::Instance(instance) => backend.upgrade().is_some_and(|backend| {
                            backend.instance_state.read().instances.get(*instance)
                                .is_some_and(|entry| entry.status() != bridge::instance::InstanceStatus::NotRunning)
                        }),
                        // Pandora doesn't run it, but a log still being written was changed just now
                        LogSource::Folder(_) => std::fs::metadata(&log_path)
                            .and_then(|metadata| metadata.modified())
                            .is_ok_and(|time| time.elapsed().is_ok_and(|age| age < Duration::from_secs(2))),
                    };
                    loop {
                        tokio::select! {
                            _ = send.closed() => {
                                return;
                            },
                            read = reader.read_until(b'\n', &mut line) => match read {
                                Ok(_) => {
                                    // While the game is writing, wait for the entire line before redacting it.
                                    // A stopped game can leave a final line with no newline.
                                    if line.is_empty() || (line.last() != Some(&b'\n') && is_running()) {
                                        tokio::time::sleep(Duration::from_millis(250)).await;
                                        continue;
                                    }

                                    if send_log_line(&line, &send, &mut factory).await.is_err() {
                                        return;
                                    }

                                    frontend.send_with_serial(MessageToFrontend::Refresh, &serial);
                                    line.clear();
                                },
                                Err(e) => {
                                    let error = format!("Error while reading file: {e}");
                                    for line in error.split('\n') {
                                        let replaced = log_reader::replace(line.trim_ascii_end());
                                        if send.send(factory.create(&replaced)).await.is_err() {
                                            return;
                                        }
                                    }
                                    frontend.send_with_serial(MessageToFrontend::Refresh, &serial);
                                    return;
                                },
                            }
                        }
                    }
                });
            },
            MessageToBackend::GetLogFiles { source, channel } => {
                if let Some(logs) = self.logs_folder(&source) {
                    // Skyline says in a text file which mods it left out, and why
                    let with_notes = matches!(source, LogSource::Folder(_));

                    if let Ok(read_dir) = std::fs::read_dir(logs) {
                        let mut paths_with_time = Vec::new();
                        let mut total_gzipped_size = 0;

                        for file in read_dir {
                            let Ok(entry) = file else {
                                continue;
                            };
                            let Ok(metadata) = entry.metadata() else {
                                continue;
                            };
                            let filename = entry.file_name();
                            let Some(filename) = filename.to_str() else {
                                continue;
                            };

                            if !metadata.is_file() {
                                continue;
                            }
                            if filename.ends_with(".log.gz") {
                                total_gzipped_size += metadata.len();
                            } else if !filename.ends_with(".log") && !(with_notes && filename.ends_with(".txt")) {
                                continue;
                            }

                            let modified = metadata.modified().or_else(|_| metadata.created()).unwrap_or(SystemTime::UNIX_EPOCH);
                            paths_with_time.push((Arc::from(entry.path()), modified));
                        }

                        paths_with_time.sort_by_key(|(_, t)| *t);
                        let paths = paths_with_time.into_iter().map(|(p, _)| p).rev().collect();

                        let _ = channel.send(LogFiles {
                            paths,
                            total_gzipped_size: total_gzipped_size.min(usize::MAX as u64) as usize,
                        });
                    }
                }
            },
            MessageToBackend::GetImportFromOtherLauncherJob {
                channel,
                launcher,
                path,
            } => {
                let result = crate::launcher_import::get_import_from_other_launcher_job(launcher, path);
                _ = channel.send(result);
            },
            MessageToBackend::GetSyncState { channel } => {
                let result = crate::syncing::get_sync_state(
                    &self.config.lock().get().sync_targets,
                    &mut *self.instance_state.write(),
                    &self.directories,
                );

                match result {
                    Ok(state) => {
                        _ = channel.send(state);
                    },
                    Err(error) => {
                        self.send.send_error(format!("Error while getting sync state: {error}"));
                    },
                }
            },
            MessageToBackend::SetSyncing { target, is_file, value } => {
                let mut write = self.config.lock();

                let result = if value {
                    crate::syncing::enable_all(&target, is_file, &mut *self.instance_state.write(), &self.directories)
                } else {
                    crate::syncing::disable_all(&target, is_file, &self.directories).map(|_| true)
                };

                match result {
                    Ok(success) => {
                        if !success {
                            self.send.send_error("Unable to enable syncing");
                            return;
                        }
                    },
                    Err(error) => {
                        self.send.send_error(format!("Error while enabling syncing: {error}"));
                        return;
                    },
                }

                write.modify(|config| {
                    let (set, other_set) = if is_file {
                        (&mut config.sync_targets.files, &mut config.sync_targets.folders)
                    } else {
                        (&mut config.sync_targets.folders, &mut config.sync_targets.files)
                    };

                    other_set.remove(&target);
                    if value {
                        _ = set.insert(target);
                    } else {
                        set.remove(&target);
                    }
                });
            },
            MessageToBackend::GetBackendConfiguration { channel } => {
                _ = channel.send(self.config.lock().get().clone());
            },
            MessageToBackend::SetLaunchDefaults {
                memory,
                jvm_flags,
                jvm_binary,
                java_runtime,
            } => {
                self.config.lock().modify(|backend_config| {
                    backend_config.memory = memory;
                    backend_config.jvm_flags = jvm_flags;
                    backend_config.jvm_binary = jvm_binary;
                    backend_config.java_runtime = java_runtime;
                });
            },
            MessageToBackend::SetLaunchHooks { hooks } => {
                self.config.lock().modify(|backend_config| {
                    backend_config.launch_hooks = hooks;
                });
            },
            MessageToBackend::SetResourceLimits { limits } => {
                self.config.lock().modify(|backend_config| {
                    backend_config.resources = limits;
                });
                crate::limits::apply(&limits);
                self.meta.download_limit_changed();
            },
            MessageToBackend::GetStorageUsage { channel } => {
                let backend = self.clone();
                tokio::task::spawn(async move {
                    _ = channel.send(backend.storage_usage().await);
                });
            },
            MessageToBackend::GetDownloads { channel } => {
                let backend = self.clone();
                tokio::task::spawn(async move {
                    _ = channel.send(backend.downloads().await);
                });
            },
            MessageToBackend::DeleteDownload { hash, channel } => {
                let backend = self.clone();
                tokio::task::spawn(async move {
                    let freed = backend.delete_download(hash).await;
                    _ = channel.send(freed.map_err(|error| error.to_string().into()));
                });
            },
            MessageToBackend::ClearUnusedContent { channel } => {
                let backend = self.clone();
                tokio::task::spawn(async move {
                    let freed = backend.clear_unused_content(0).await;
                    _ = channel.send(freed.map_err(|error| error.to_string().into()));
                });
            },
            MessageToBackend::ClearCache { channel } => {
                let backend = self.clone();
                tokio::task::spawn(async move {
                    _ = channel.send(backend.clear_cache().await);
                });
            },
            MessageToBackend::BackUpAppData { channel } => {
                let directories = self.directories.clone();
                tokio::task::spawn_blocking(move || {
                    use crate::backups::{BackupReason, back_up};

                    let reason = if channel.is_some() {
                        BackupReason::Asked
                    } else {
                        BackupReason::Startup
                    };
                    let result = back_up(&directories, reason);
                    match &result {
                        Ok(Some(backup)) => log::info!("Backed up the launcher's data to {backup:?}"),
                        Ok(None) => {},
                        Err(error) => log::error!("Unable to back up the launcher's data: {error:?}"),
                    }
                    if let Some(channel) = channel {
                        _ = channel.send(match result {
                            Ok(backup) => Ok(backup.unwrap_or_default().into()),
                            Err(error) => Err(error.to_string().into()),
                        });
                    }
                });
            },
            MessageToBackend::ExportDebugInfo { output, channel } => {
                let backend = self.clone();
                tokio::task::spawn_blocking(move || {
                    let result = crate::debug_info::write(backend.debug_info(), &backend.directories, &output);
                    if let Err(error) = &result {
                        log::error!("Unable to export debug info: {error:?}");
                    }
                    _ = channel.send(result.map_err(|error| error.to_string().into()));
                });
            },
            MessageToBackend::SetServerDefaults { defaults } => {
                self.set_server_defaults(defaults);
            },
            MessageToBackend::SetAllowModifyWhileRunning { value } => {
                self.config.lock().modify(|backend_config| {
                    backend_config.allow_modify_while_running = value;
                });
            },
            MessageToBackend::SetSandboxByDefault { value } => {
                self.config.lock().modify(|backend_config| {
                    backend_config.sandbox_by_default = value;
                });
            },
            MessageToBackend::GetJavaRuntimes { channel } => {
                let runtimes = self.launcher.list_java_runtimes(&self.meta).await;
                _ = channel.send(runtimes);
            },
            MessageToBackend::CheckForUpdates => {
                crate::update::check_for_updates_now(self.http_client_provider.redirecting(), self.send.clone());
            },
            MessageToBackend::GetReleaseNotes { channel } => {
                let http_client = self.http_client_provider.redirecting();
                tokio::task::spawn(async move {
                    _ = channel.send(crate::update::fetch_release_notes(http_client).await);
                });
            },
            MessageToBackend::CreateServerInstance {
                name,
                version,
                platform,
                eula_accepted,
                group,
                generate_from,
                custom_jar,
                modal_action,
            } => {
                _ = self
                    .create_server_instance(
                        name,
                        version,
                        platform,
                        eula_accepted,
                        group,
                        generate_from,
                        custom_jar,
                        modal_action,
                    )
                    .await;
            },
            MessageToBackend::StartServer { id, modal_action } => {
                self.start_server(id, modal_action).await;
            },
            MessageToBackend::StopServer { id } => {
                self.stop_server(id);
            },
            MessageToBackend::RestartServer { id, modal_action } => {
                self.restart_server(id, modal_action).await;
            },
            MessageToBackend::SendServerCommand { id, command } => {
                self.send_server_command(id, &command);
            },
            MessageToBackend::AskServerHelp { id, about, channel } => {
                let this = self.clone();
                tokio::spawn(async move { channel.send(this.ask_server_help(id, &about).await) });
            },
            MessageToBackend::GetServerNames { id, channel } => {
                let this = self.clone();
                tokio::task::spawn_blocking(move || channel.send(this.server_names(id)));
            },
            MessageToBackend::SubscribeServerConsole { id, channel } => {
                self.subscribe_server_console(id, channel);
            },
            MessageToBackend::GetServerProperties { id, channel } => {
                _ = channel.send(self.read_server_properties(id));
            },
            MessageToBackend::GetServerList { id, file, channel } => {
                _ = channel.send(self.read_server_list(id, file));
            },
            MessageToBackend::AddServerListEntries {
                id,
                file,
                names,
                reason,
                channel,
            } => {
                let outcome = self.add_server_list_entries(id, file, names, reason).await;

                // A name with no UUID is still written, since the server resolves it when
                // that player next joins. Worth saying out loud, as otherwise it looks
                // like every single one worked.
                let mut notes = Vec::new();
                if !outcome.unresolved.is_empty() {
                    notes.push(format!(
                        "{} {} no Mojang account. A server matches the name alone until it sees the player, so these are saved without a UUID: {}",
                        outcome.unresolved.len(),
                        if outcome.unresolved.len() == 1 { "name has" } else { "names have" },
                        outcome.unresolved.join(", "),
                    ));
                }
                if !outcome.lookup_failed.is_empty() {
                    // Not the same thing. Mojang was rate limiting, so nothing at all is
                    // known about these, and saying they have no account would be a lie.
                    notes.push(format!(
                        "{} {} looked up, because Mojang is rate limiting requests right now. Nothing is known about these either way, so they are saved without a UUID: {}",
                        outcome.lookup_failed.len(),
                        if outcome.lookup_failed.len() == 1 { "could not be" } else { "could not be" },
                        outcome.lookup_failed.join(", "),
                    ));
                }

                if outcome.via_console {
                    notes.push(
                        "The server is running, so these were sent to its console rather than written to its files."
                            .into(),
                    );
                }

                if !notes.is_empty() {
                    self.send.send_warning(format!(
                        "{} {} added. {}",
                        outcome.added.len(),
                        if outcome.added.len() == 1 { "player" } else { "players" },
                        notes.join(" "),
                    ));
                }

                // Answered once the change is in the file, which for a running server is
                // whenever it gets round to saving it, so anything re-reading the list on the
                // answer sees the players that were added
                if outcome.via_console {
                    let backend = self.clone();
                    tokio::task::spawn(async move {
                        backend
                            .wait_for_server_list(id, file, |entries| {
                                outcome
                                    .added
                                    .iter()
                                    .all(|name| entries.iter().any(|entry| entry.name().eq_ignore_ascii_case(name)))
                            })
                            .await;
                        _ = channel.send(outcome);
                    });
                } else {
                    _ = channel.send(outcome);
                }
            },
            MessageToBackend::RemoveServerListEntry {
                id,
                file,
                name,
                uuid,
                channel,
            } => {
                if self.remove_server_list_entry(id, file, name.clone(), uuid) {
                    let backend = self.clone();
                    tokio::task::spawn(async move {
                        backend
                            .wait_for_server_list(id, file, |entries| {
                                !entries.iter().any(|entry| {
                                    entry.name().eq_ignore_ascii_case(&name)
                                        || uuid.is_some_and(|uuid| entry.uuid() == Some(uuid))
                                })
                            })
                            .await;
                        _ = channel.send(());
                    });
                } else {
                    _ = channel.send(());
                }
            },
            MessageToBackend::GetServerListRaw { id, file, channel } => {
                _ = channel.send(self.read_server_list_raw(id, file));
            },
            MessageToBackend::SetServerListRaw { id, file, contents } => {
                if !self.write_server_list_raw(id, file, contents) {
                    self.send.send_error(format!("{} is not valid JSON", file.file_name()));
                }
            },
            MessageToBackend::ResolvePlayerNames { names, channel } => {
                let uuids = self.resolve_player_names(&names).await;
                let uuids: Vec<Option<Uuid>> = uuids
                    .iter()
                    .map(|lookup| match lookup {
                        PlayerLookupResult::Found(uuid) => Some(*uuid),
                        _ => None,
                    })
                    .collect();
                _ = channel.send(Arc::from(uuids));
            },
            MessageToBackend::ResolvePlayerNamesDetailed { names, channel } => {
                let uuids = self.resolve_player_names(&names).await;
                _ = channel.send(Arc::from(uuids));
            },
            MessageToBackend::SetServerProperties { id, properties } => {
                self.write_server_properties(id, &properties);
            },
            MessageToBackend::SetServerEulaAccepted { id, accepted } => {
                self.accept_server_eula(id, accepted);
            },
            MessageToBackend::SetServerAutoRestart { id, auto_restart } => {
                self.set_server_auto_restart(id, auto_restart);
            },
            MessageToBackend::SetServerCustomJar { id, jar } => {
                self.set_server_custom_jar(id, &jar).await;
            },
            MessageToBackend::SetServerCustomJarEnabled { id, enabled } => {
                self.set_server_custom_jar_enabled(id, enabled);
            },
            MessageToBackend::GetServerPlatformVersions { platform, channel } => {
                let this = self.clone();
                tokio::task::spawn(async move {
                    _ = channel.send(this.server_platform_versions(platform).await);
                });
            },
            MessageToBackend::SetServerSoftware {
                id,
                platform,
                version,
                modal_action,
            } => {
                // Awaited here like StartServer: provisioning resolves Java, which isn't Send
                self.set_server_software(id, platform, version, modal_action).await;
            },
            MessageToBackend::Horizon {
                launcher,
                request,
                modal_action,
                channel,
            } => {
                let launcher = crate::horizon::skyline_launcher(launcher);
                let java_home = if bridge::launcher::flatpak_id().is_some()
                    && matches!(request, bridge::horizon::Request::Play { .. })
                    && launcher.as_ref().is_some_and(|path| path.ends_with("skyline"))
                {
                    // Like server provisioning, runtime resolution isn't Send.
                    match self.skyline_java(&modal_action).await {
                        Ok(home) => Some(home),
                        Err(error) => {
                            modal_action.set_finished_with_error(error.as_str().into());
                            _ = channel.send(Err(error));
                            return;
                        },
                    }
                } else {
                    None
                };
                let context = crate::horizon::Context {
                    java_home,
                    client: self.http_client_provider.redirecting(),
                    temp_dir: self.directories.temp_dir.clone(),
                    send: self.send.clone(),
                };
                tokio::spawn(async move {
                    _ = channel.send(crate::horizon::run(launcher, request, context, modal_action).await);
                });
            },
            MessageToBackend::HorizonFolder { home, request, channel } => {
                let backend = self.clone();
                tokio::spawn(async move {
                    _ = channel.send(crate::horizon::folder::run(backend, home, request).await);
                });
            },
            MessageToBackend::FindHytaleInstalls { channel } => {
                let this = self.clone();
                tokio::task::spawn_blocking(move || channel.send(this.hytale_installs()));
            },
            MessageToBackend::IsHytaleOpen { channel } => {
                tokio::task::spawn_blocking(move || channel.send(crate::hytale::open::is_open()));
            },
            MessageToBackend::CloseHytale { channel } => {
                tokio::spawn(async move { channel.send(crate::hytale::open::close().await) });
            },
            MessageToBackend::ImportHytaleServer {
                name,
                source,
                modal_action,
            } => {
                let this = self.clone();
                tokio::task::spawn(async move {
                    this.import_hytale_server(name, source, modal_action).await;
                });
            },
            MessageToBackend::HytaleJavaOptions { id, channel } => {
                let this = self.clone();
                tokio::task::spawn_blocking(move || {
                    if let Some(options) = this.hytale_java_options(id) {
                        _ = channel.send(options);
                    }
                });
            },
            MessageToBackend::ManageHytaleBackup {
                id,
                operation,
                modal_action,
            } => {
                let this = self.clone();
                tokio::task::spawn_blocking(move || this.manage_hytale_backup(id, operation, modal_action));
            },
            MessageToBackend::ProvisionHytaleServer { package, modal_action } => {
                let this = self.clone();
                tokio::spawn(async move { this.provision_hytale_server(package, modal_action).await });
            },
            MessageToBackend::StartHytaleServer { id, modal_action } => {
                // Awaited here like StartServer: resolving Java isn't Send
                self.start_hytale_server(id, modal_action, false).await;
            },
            MessageToBackend::StopHytaleServer { id } => {
                self.stop_hytale_server(id);
            },
            MessageToBackend::CancelHytaleAutoRestart { id, retry_at } => {
                self.cancel_hytale_auto_restart(id, retry_at);
            },
            MessageToBackend::RestartHytaleServer { id, modal_action } => {
                self.restart_hytale_server(id, modal_action);
            },
            MessageToBackend::SendHytaleServerCommand { id, command } => {
                self.send_hytale_server_command(id, &command);
            },
            MessageToBackend::SubscribeHytaleServerConsole { id, channel } => {
                self.subscribe_hytale_server_console(id, channel);
            },
            MessageToBackend::SaveHytaleServerSettings {
                id,
                settings,
                modal_action,
            } => {
                self.save_hytale_server_settings(id, settings, modal_action);
            },
            MessageToBackend::SetHytaleServerIcon { id, icon } => {
                self.set_hytale_server_icon(id, icon);
            },
            MessageToBackend::GetHytaleServerProperties { id, channel } => {
                _ = channel.send(self.get_hytale_server_properties(id));
            },
            MessageToBackend::SaveHytaleServerProperties {
                id,
                revision,
                patch,
                channel,
            } => {
                _ = channel.send(self.save_hytale_server_properties(id, revision, &patch));
            },
            MessageToBackend::GetHytaleMods { id, channel } => {
                let this = self.clone();
                tokio::task::spawn_blocking(move || _ = channel.send(this.get_hytale_mods(id)));
            },
            MessageToBackend::ChangeHytaleMods { id, change, channel } => {
                let this = self.clone();
                if matches!(change, HytaleModChange::Install { .. } | HytaleModChange::Update { .. }) {
                    tokio::spawn(async move { _ = channel.send(this.fetch_hytale_mods(id, change).await) });
                } else {
                    tokio::task::spawn_blocking(move || _ = channel.send(this.change_hytale_mods(id, change)));
                }
            },
            MessageToBackend::SearchHytaleContent { query, channel } => {
                let this = self.clone();
                tokio::spawn(async move { _ = channel.send(this.search_hytale_content(query).await) });
            },
            MessageToBackend::CheckHytaleModUpdates { id, channel } => {
                let this = self.clone();
                tokio::spawn(async move { _ = channel.send(this.check_hytale_mod_updates(id).await) });
            },
            MessageToBackend::DeleteHytaleServer { id } => {
                self.delete_hytale_server(id);
            },
            MessageToBackend::StartHytaleSignIn => self.start_hytale_sign_in(),
            MessageToBackend::LinkFoundHytalePlayer => self.link_found_hytale_player(),
            MessageToBackend::LinkHytaleName { username } => self.link_hytale_name(username),
            MessageToBackend::CancelHytaleSignIn => self.cancel_hytale_sign_in(),
            MessageToBackend::SignOutHytale => {
                self.sign_out_hytale();
            },
            MessageToBackend::GetHytaleCharacter { default, channel } => {
                let this = self.clone();
                tokio::task::spawn(async move {
                    _ = channel.send(this.get_hytale_character(default).await);
                });
            },
            MessageToBackend::CreateMatchingClient {
                server_id,
                modal_action,
            } => {
                let this = self.clone();
                tokio::spawn(async move {
                    match this.matching_client(server_id).await {
                        Ok(content) => {
                            this.install_content(content, modal_action.clone()).await;
                            modal_action.set_finished();
                            this.send.send(MessageToFrontend::Refresh);
                        },
                        Err(error) => modal_action.set_finished_with_error(error.into()),
                    }
                });
            },
            MessageToBackend::PlanServerSync {
                server_id,
                client_id,
                channel,
            } => {
                _ = channel.send(self.plan_server_sync(server_id, client_id));
            },
            MessageToBackend::ApplyServerSync { plan, modal_action } => {
                self.apply_server_sync(plan, modal_action).await;
            },
            MessageToBackend::CleanupOldLogFiles { source } => {
                let mut deleted = 0;

                if let Some(logs) = self.logs_folder(&source) {
                    if let Ok(read_dir) = std::fs::read_dir(logs) {
                        for file in read_dir {
                            let Ok(entry) = file else {
                                continue;
                            };

                            let filename = entry.file_name();
                            let Some(filename) = filename.to_str() else {
                                continue;
                            };

                            if filename.ends_with(".log.gz") {
                                if std::fs::remove_file(entry.path()).is_ok() {
                                    deleted += 1;
                                }
                            }
                        }
                    }
                }

                self.send.send_success(format!("Deleted {} files", deleted));
            },
            MessageToBackend::UploadLogFile { path, modal_action } => {
                let file = match std::fs::File::open(path) {
                    Ok(file) => file,
                    Err(e) => {
                        let error = format!("Unable to read file: {e}");
                        modal_action.set_finished_with_error(log_reader::replace(&error).into());
                        return;
                    },
                };

                let tracker = modal_action.push_tracker("Reading log file".into());
                tracker.set_total(4);

                let mut reader = std::io::BufReader::new(file);
                let Ok(buffer) = reader.fill_buf() else {
                    tracker.set_finished(ProgressTrackerFinishType::Error);
                    return;
                };

                let mut content = String::new();

                if buffer.len() >= 2 && buffer[0] == 0x1F && buffer[1] == 0x8B {
                    let mut gz_decoder = flate2::bufread::GzDecoder::new(reader);
                    if let Err(e) = gz_decoder.read_to_string(&mut content) {
                        let error = format!("Error while reading file: {e}");
                        modal_action.set_finished_with_error(log_reader::replace(&error).into());
                        return;
                    }
                } else {
                    if let Err(e) = reader.read_to_string(&mut content) {
                        let error = format!("Error while reading file: {e}");
                        modal_action.set_finished_with_error(log_reader::replace(&error).into());
                        return;
                    }
                }

                tracker.set_title("Redacting sensitive information".into());
                tracker.set_count(1);

                // Truncate to 11mb, mclo.gs limit as of right now is ~10.5mb
                if content.len() > 11000000 {
                    for i in 0..4 {
                        if content.is_char_boundary(11000000 - i) {
                            content.truncate(11000000 - i);
                            break;
                        }
                    }
                }

                let replaced = log_reader::replace(&*content);

                tracker.set_title("Uploading to mclo.gs".into());
                tracker.set_count(2);

                if replaced.trim_ascii().is_empty() {
                    modal_action.set_finished_with_error("Log file was empty, didn't upload".into());
                    return;
                }

                let result = self
                    .http_client_provider
                    .client()
                    .post("https://api.mclo.gs/1/log")
                    .form(&[("content", &*replaced)])
                    .send()
                    .await;

                let resp = match result {
                    Ok(resp) => resp,
                    Err(e) => {
                        let error = format!("Error while uploading log: {e:?}");
                        modal_action.set_finished_with_error(error.into());
                        return;
                    },
                };

                tracker.set_count(3);

                let bytes = match resp.bytes().await {
                    Ok(bytes) => bytes,
                    Err(e) => {
                        let error = format!("Error while reading mclo.gs response: {e:?}");
                        modal_action.set_finished_with_error(error.into());
                        return;
                    },
                };

                #[derive(Deserialize)]
                struct McLogsResponse {
                    success: bool,
                    url: Option<String>,
                    error: Option<String>,
                }

                let response: McLogsResponse = match serde_json::from_slice(&bytes) {
                    Ok(response) => response,
                    Err(e) => {
                        let error = format!("Error while deserializing mclo.gs response: {e:?}");
                        modal_action.set_finished_with_error(error.into());
                        return;
                    },
                };

                if response.success {
                    if let Some(url) = response.url {
                        modal_action.set_visit_url(ModalActionVisitUrl {
                            message: format!("Open {}", url).into(),
                            url: url.into(),
                            prevent_auto_finish: true,
                            copy_on_open: None,
                        });
                        modal_action.set_finished();
                    } else {
                        modal_action.set_finished_with_error("Success returned, but missing url".into());
                    }
                } else {
                    if let Some(e) = response.error {
                        let error = format!("mclo.gs rejected upload: {e}");
                        modal_action.set_finished_with_error(error.into());
                    } else {
                        modal_action.set_finished_with_error("Failure returned, but missing error".into());
                    }
                }

                tracker.set_count(4);
                tracker.set_finished(ProgressTrackerFinishType::Normal);
            },
            MessageToBackend::AddNewAccount { modal_action } => {
                self.login_flow(&modal_action, None).await;
                modal_action.set_finished();
            },
            MessageToBackend::AddOfflineAccount { name, uuid } => {
                self.account_info.write().modify(|info| {
                    if let Err(error) = info.add_offline(name, uuid) {
                        self.send.send_error(error);
                    } else {
                        self.minecraft_capes.forget(uuid);
                    }
                });
            },
            MessageToBackend::SelectAccount { uuid } => {
                let mut account_info = self.account_info.write();

                let info = account_info.get();
                if info.selected_account == Some(uuid) || !info.accounts.contains_key(&uuid) {
                    return;
                }

                account_info.modify(|account_info| {
                    account_info.selected_account = Some(uuid);
                });
            },
            MessageToBackend::DeleteAccount { uuid } => {
                let mut account_info = self.account_info.write();
                self.minecraft_capes.forget(uuid);

                account_info.modify(|account_info| {
                    account_info.accounts.shift_remove(&uuid);
                    if account_info.selected_account == Some(uuid) {
                        account_info.selected_account = None;
                    }
                });
            },
            MessageToBackend::ReorderAccounts { from_index, delta } => {
                let mut account_info = self.account_info.write();
                account_info.modify(|account_info| {
                    let to_index = (from_index as isize + delta) as usize;

                    if from_index >= account_info.accounts.len()
                        || to_index >= account_info.accounts.len()
                        || from_index == to_index
                    {
                        return;
                    }

                    account_info.accounts.move_index(from_index, to_index);
                });
            },
            MessageToBackend::SetProxyConfiguration { config } => {
                self.config.lock().modify(|backend_config| {
                    backend_config.proxy = config;
                });

                self.update_http_clients().await;
            },
            MessageToBackend::SetProxyPassword { password } => {
                match self.secret_storage.get_or_init(PlatformSecretStorage::new).await {
                    Ok(storage) => {
                        if password.is_empty() {
                            if let Err(e) = storage.delete_proxy_password().await {
                                log::warn!("Failed to delete proxy password from keyring: {:?}", e);
                                return;
                            }
                        } else if let Err(e) = storage.write_proxy_password(&password).await {
                            log::warn!("Failed to write proxy password to keyring: {:?}", e);
                            self.send.send_error("Failed to save proxy password to system keyring");
                            return;
                        }
                    },
                    Err(e) => {
                        log::warn!("Failed to initialize secret storage: {:?}", e);
                        self.send.send_error("Failed to access system keyring for proxy password");
                        return;
                    },
                }

                self.update_http_clients().await;
            },
            MessageToBackend::CreateHorizonShortcut { id, name, path } => {
                let (executable, args) = bridge::launcher::shortcut_command(&["--run-horizon-instance", &id]);
                let args: Vec<&str> = args.iter().map(String::as_str).collect();
                crate::shortcut::create_shortcut(path, &format!("Launch {name}"), &executable, &args);
            },
            MessageToBackend::CreateInstanceShortcut { id, path } => {
                if let Some(instance) = self.instance_state.write().instances.get_mut(id) {
                    // Not current_exe: inside an AppImage that's in a mount that's gone once it
                    // exits, and inside a Flatpak a path only the sandbox has
                    let (executable, args) =
                        bridge::launcher::shortcut_command(&["--run-instance", instance.name.as_str()]);
                    let args: Vec<&str> = args.iter().map(String::as_str).collect();
                    let created = crate::shortcut::create_shortcut(
                        path,
                        &format!("Launch {}", instance.name),
                        &executable,
                        &args,
                    );

                    // Remembered so it can be pointed at the new name if the instance is renamed
                    if let Some(created) = created {
                        let created: Arc<str> = created.to_string_lossy().into();
                        instance.configuration.modify(|configuration| {
                            if !configuration.created_shortcuts.contains(&created) {
                                configuration.created_shortcuts.push(created);
                            }
                        });
                    }
                }
            },
            MessageToBackend::RelocateInstance { id, path } => {
                // Moving a folder a game is running from pulls it out from under the game, and
                // across drives it's copied while the game is still writing to it. The settings
                // page doesn't offer it while the instance is running
                if let Some(instance) = self.instance_state.read().instances.get(id)
                    && !instance.is_stopped()
                {
                    self.send.send_warning(format!("Close '{}' before moving its folder", instance.name));
                    return;
                }

                if let Err(err) = std::fs::remove_dir(&path)
                    && err.kind() != std::io::ErrorKind::NotFound
                {
                    self.send.send_warning(format!("Cannot relocate instance: {err}"));
                    return;
                }

                let mut is_normal_instance_folder = false;

                if let Ok(path) = path
                    .strip_prefix(&self.directories.instances_dir)
                    .or_else(|_| path.strip_prefix(&self.directories.servers_dir))
                    && crate::fs::is_single_component_path(path)
                {
                    is_normal_instance_folder = true;

                    let instance_root = if let Some(instance) = self.instance_state.read().instances.get(id) {
                        instance.root_path.clone()
                    } else {
                        return;
                    };

                    let is_real_folder = !instance_root.is_symlink(); // is_symlink also includes junction points

                    if is_real_folder && let Some(name) = path.to_str() {
                        self.rename_instance(id, name).await;
                        return;
                    }
                };

                if let Some(instance) = self.instance_state.write().instances.get_mut(id) {
                    if cfg!(windows) {
                        self.file_watching.write().unwatch_subdirectories_of_instance(id);
                        instance.mark_all_dirty(self, false);
                    }

                    #[cfg(windows)]
                    if let Ok(target) = junction::get_target(&instance.root_path) {
                        if let Err(err) = crate::fs::rename_with_fallback_across_devices(&target, &path) {
                            log::error!("Unable to move instance files from {target:?} to {path:?}: {err:?}");
                            self.send.send_error(format!("Unable to move instance files: {err}"));
                            return;
                        }

                        _ = junction::delete(&instance.root_path);

                        if !is_normal_instance_folder {
                            if let Err(err) = junction::create(&path, &instance.root_path) {
                                log::error!("Error while creating junction to moved instance: {err:?}");
                                self.send.send_error(format!("Error while creating junction to moved instance: {err}"));
                                return;
                            }
                        }
                    };

                    if let Ok(target) = std::fs::read_link(&instance.root_path) {
                        if let Err(err) = crate::fs::rename_with_fallback_across_devices(&target, &path) {
                            log::error!("Unable to move instance files from {target:?} to {path:?}: {err:?}");
                            self.send.send_error(format!("Unable to move instance files: {err}"));
                            return;
                        }

                        _ = std::fs::remove_file(&instance.root_path);

                        if !is_normal_instance_folder {
                            #[cfg(unix)]
                            if let Err(err) = std::os::unix::fs::symlink(&path, &instance.root_path) {
                                log::error!("Error while linking to moved instance: {err:?}");
                                self.send.send_error(format!("Error while linking to moved instance: {err}"));
                                return;
                            }
                            #[cfg(windows)]
                            if let Err(err) = std::os::windows::fs::symlink_dir(&path, &instance.root_path) {
                                log::error!("Error while linking to moved instance: {err:?}");
                                self.send.send_error(format!("Error while linking to moved instance: {err}"));
                                return;
                            }
                            #[cfg(not(any(unix, windows)))]
                            compile_error!("Unsupported platform");
                        }

                        return;
                    }

                    if let Err(err) = crate::fs::rename_with_fallback_across_devices(&instance.root_path, &path) {
                        log::error!("Unable to move instance files: {err:?}");
                        self.send.send_error(format!("Unable to move instance files: {err}"));
                        return;
                    }

                    if !is_normal_instance_folder {
                        #[cfg(unix)]
                        if let Err(err) = std::os::unix::fs::symlink(&path, &instance.root_path) {
                            log::error!("Error while linking to moved instance: {err:?}");
                            self.send.send_error(format!("Error while linking to moved instance: {err}"));
                            return;
                        }
                        #[cfg(windows)]
                        if let Err(err) = junction::create(&path, &instance.root_path) {
                            log::error!("Error while creating junction to moved instance: {err:?}");
                            self.send.send_error(format!("Error while creating junction to moved instance: {err}"));
                            return;
                        }
                        #[cfg(not(any(unix, windows)))]
                        compile_error!("Unsupported platform");
                    }
                }
            },
            MessageToBackend::InstallUpdate { update, modal_action } => {
                tokio::task::spawn(crate::update::install_update(
                    self.http_client_provider.redirecting(),
                    self.directories.clone(),
                    self.send.clone(),
                    update,
                    modal_action,
                ));
            },
            MessageToBackend::ImportFromOtherLauncher {
                launcher,
                import_job,
                modal_action,
            } => {
                crate::launcher_import::import_from_other_launcher(self, launcher, import_job, modal_action).await;
            },
            MessageToBackend::GetAccountSkin { account, result } => {
                if let Some(local) = self.account_info.read().get_ref().accounts.get(&account).filter(|a| a.offline) {
                    _ = result.send(AccountSkinResult::Success {
                        skin: local.offline_skin.as_ref().map(|s| s.png.clone()),
                        variant: local.offline_skin.as_ref().map_or(SkinVariant::Classic, |s| s.variant),
                    });
                    return;
                }
                let backend = self.clone();
                tokio::task::spawn(async move {
                    let Some(account) = backend.get_minecraft_profile(account).await else {
                        _ = result.send(AccountSkinResult::NeedsLogin);
                        return;
                    };

                    if let Some(skin) = account.active_skin() {
                        SkinManager::frontend_request(&backend, skin.url.clone(), skin.variant, result);
                    } else {
                        _ = result.send(AccountSkinResult::Success {
                            skin: None,
                            variant: SkinVariant::Classic,
                        });
                    }
                });
            },
            MessageToBackend::SetOfflineSkin { account, skin } => {
                self.account_info.write().modify(|info| {
                    if let Err(error) = info.set_offline_skin(account, skin) {
                        self.send.send_error(error);
                    }
                });
            },
            MessageToBackend::SetAccountSkin { account, skin, variant } => {
                if self.account_info.read().get_ref().accounts.get(&account).is_none_or(|a| a.offline) {
                    return;
                }
                let Some((_, access_token)) = self.noninteractive_login_flow(account).await else {
                    self.send.send_error("Unable to get access token");
                    return;
                };

                let variant_str = match variant {
                    SkinVariant::Slim => "slim",
                    _ => "classic",
                };

                let form = reqwest::multipart::Form::new().text("variant", variant_str).part(
                    "file",
                    reqwest::multipart::Part::bytes(skin.to_vec())
                        .file_name("file.png")
                        .mime_str("image/png")
                        .unwrap(),
                );

                let response = self
                    .http_client_provider
                    .client()
                    .post("https://api.minecraftservices.com/minecraft/profile/skins")
                    .multipart(form)
                    .bearer_auth(access_token.secret())
                    .send()
                    .await;

                let response = match response {
                    Ok(response) => response,
                    Err(err) => {
                        log::error!("Error while making skin change request: {:?}", err);
                        self.send.send_error("Error while making skin change request");
                        return;
                    },
                };

                let status = response.status();
                if status != reqwest::StatusCode::OK {
                    #[derive(Deserialize)]
                    struct MojangApiResponse {
                        #[serde(rename = "errorMessage")]
                        error_message: String,
                    }
                    if let Ok(response) = response.json::<MojangApiResponse>().await {
                        log::error!("Skin change failed: {}", &response.error_message);
                        self.send.send_error(format!("Skin change failed: {}", &response.error_message));
                    } else {
                        log::error!("Skin change failed with non-200 status code: {}", status);
                        self.send.send_error(format!("Skin change failed with non-200 status code: {}", status));
                    }
                    return;
                }

                SkinManager::show_head_of(self, account, &skin);
                if let Ok(profile) = response.json().await {
                    self.cached_minecraft_profiles
                        .write()
                        .insert(account, CachedMinecraftProfile::new(profile));
                }
            },
            MessageToBackend::GetAccountCapes { account, result } => {
                if self.account_info.read().get_ref().accounts.get(&account).is_some_and(|a| a.offline) {
                    _ = result.send(AccountCapesResult::Success { capes: Vec::new() });
                    return;
                }
                let backend = self.clone();
                tokio::task::spawn(async move {
                    let Some(account) = backend.get_minecraft_profile(account).await else {
                        _ = result.send(AccountCapesResult::NeedsLogin);
                        return;
                    };

                    _ = result.send(AccountCapesResult::Success { capes: account.capes });
                });
            },
            MessageToBackend::SetAccountCape { account, cape } => {
                if self.account_info.read().get_ref().accounts.get(&account).is_none_or(|a| a.offline) {
                    return;
                }
                let Some((_, access_token)) = self.noninteractive_login_flow(account).await else {
                    self.send.send_error("Unable to get access token");
                    return;
                };

                let request = if let Some(cape) = cape {
                    #[derive(Serialize)]
                    struct PutActiveCape {
                        #[serde(rename = "capeId")]
                        cape_id: Uuid,
                    }

                    self.http_client_provider
                        .client()
                        .put("https://api.minecraftservices.com/minecraft/profile/capes/active")
                        .json(&PutActiveCape { cape_id: cape })
                } else {
                    self.http_client_provider
                        .client()
                        .delete("https://api.minecraftservices.com/minecraft/profile/capes/active")
                };

                let response = request.bearer_auth(access_token.secret()).send().await;

                let response = match response {
                    Ok(response) => response,
                    Err(err) => {
                        log::error!("Error while making cape change request: {:?}", err);
                        self.send.send_error("Error while making cape change request");
                        return;
                    },
                };

                let status = response.status();
                if status != reqwest::StatusCode::OK {
                    #[derive(Deserialize)]
                    struct MojangApiResponse {
                        #[serde(rename = "errorMessage")]
                        error_message: String,
                    }
                    if let Ok(response) = response.json::<MojangApiResponse>().await {
                        log::error!("Cape change failed: {}", &response.error_message);
                        self.send.send_error(format!("Cape change failed: {}", &response.error_message));
                    } else {
                        log::error!("Cape change failed with non-200 status code: {}", status);
                        self.send.send_error(format!("Cape change failed with non-200 status code: {}", status));
                    }
                    return;
                } else if let Ok(profile) = response.json().await {
                    self.cached_minecraft_profiles
                        .write()
                        .insert(account, CachedMinecraftProfile::new(profile));
                }
            },
            MessageToBackend::OpenOptifineCapeEditor { account } => {
                let Some((profile, access_token)) = self.noninteractive_login_flow(account).await else {
                    self.send.send_error("Unable to get access token");
                    return;
                };

                let mut server_id_bytes = [0u8; 16];
                rand::thread_rng().fill_bytes(&mut server_id_bytes);
                let server_id: String = server_id_bytes.iter().map(|byte| format!("{byte:02x}")).collect();

                match self.join_session(&profile, &access_token, &server_id).await {
                    Ok(()) => {
                        let url = format!(
                            "https://optifine.net/capeChange?u={}&n={}&s={}",
                            profile.id.simple(),
                            profile.name,
                            server_id
                        );
                        let _ = self.send.send(bridge::message::MessageToFrontend::OpenUrl { url: url.into() });
                    },
                    Err(Some(status)) => {
                        self.send
                            .send_error(format!("Failed to authenticate for OptiFine cape editor ({status})"));
                    },
                    Err(None) => {
                        self.send.send_error("Failed to authenticate for OptiFine cape editor");
                    },
                }
            },
            MessageToBackend::GetMinecraftCapesOutfit { account, result } => {
                let client = self.http_client_provider.client();
                tokio::spawn(async move {
                    _ = result.send(crate::cape_sites::outfit(&client, account).await);
                });
            },
            MessageToBackend::FetchCape { source, result } => {
                let client = self.http_client_provider.client();
                tokio::spawn(async move {
                    _ = result.send(crate::cape_sites::fetch(&client, source).await);
                });
            },
            MessageToBackend::ChangeMinecraftCapes {
                account,
                change,
                result,
            } => {
                let backend = self.clone();
                tokio::spawn(async move {
                    _ = result.send(backend.change_minecraft_capes(account, change).await);
                });
            },
            MessageToBackend::GetCommunityCapes { search, result } => {
                let backend = self.clone();
                tokio::spawn(async move {
                    _ = result.send(backend.community_capes(search).await);
                });
            },
            MessageToBackend::PublishCape {
                account,
                name,
                cape,
                result,
            } => {
                let backend = self.clone();
                tokio::spawn(async move {
                    _ = result.send(backend.publish_cape(account, &name, &cape).await);
                });
            },
            MessageToBackend::UnpublishCape { account, cape, result } => {
                let backend = self.clone();
                tokio::spawn(async move {
                    _ = result.send(backend.unpublish_cape(account, &cape).await);
                });
            },
            MessageToBackend::ReportCape {
                account,
                cape,
                reason,
                details,
                result,
            } => {
                let backend = self.clone();
                tokio::spawn(async move {
                    _ = result.send(backend.report_cape(account, &cape, reason, &details).await);
                });
            },
            MessageToBackend::RequestSkinLibrary => {
                SkinManager::load_skin_library(&self);
            },
            MessageToBackend::RemoveFromSkinLibrary { skin } => {
                SkinManager::remove_skin(&self, skin);
            },
            MessageToBackend::AddToSkinLibrary { source } => {
                let (bytes, filename) = match source {
                    bridge::message::UrlOrFile::Url { url } => {
                        let url = match url::Url::parse(&*url) {
                            Ok(url) => url,
                            Err(err) => {
                                log::error!("Invalid URL: {}", err);
                                self.send.send_error(format!("Invalid URL: {}", err));
                                return;
                            },
                        };

                        let filename = url.path_segments().and_then(|s| s.last()).unwrap_or("skin.png").to_owned();

                        let response = self.http_client_provider.redirecting().get(url).send().await;

                        let response = match response {
                            Ok(response) => response,
                            Err(err) => {
                                log::error!("Error while requesting skin: {:?}", err);
                                self.send.send_error("Error while requesting skin, see logs for more details");
                                return;
                            },
                        };

                        let bytes = match response.bytes().await {
                            Ok(bytes) => bytes.to_vec(),
                            Err(err) => {
                                log::error!("Error while downloading skin: {:?}", err);
                                self.send.send_error("Error while downloading skin, see logs for more details");
                                return;
                            },
                        };

                        (bytes, filename)
                    },
                    bridge::message::UrlOrFile::File { path } => {
                        let bytes = match std::fs::read(&path) {
                            Ok(bytes) => bytes,
                            Err(err) => {
                                log::error!("Error while reading skin file: {:?}", err);
                                self.send.send_error("Error while reading skin file, see logs for more details");
                                return;
                            },
                        };

                        let filename = path
                            .file_name()
                            .map(|s| s.to_string_lossy())
                            .unwrap_or(Cow::Borrowed("skin.png"))
                            .into_owned();

                        (bytes, filename)
                    },
                };

                let image = image::load_from_memory_with_format(&bytes, image::ImageFormat::Png);
                let image = match image {
                    Ok(image) => image,
                    Err(err) => {
                        if let image::ImageError::Decoding(_) = err {
                            self.send.send_error("Skin is not a valid PNG image");
                        } else {
                            log::error!("An error occurred while loading the image: {:?}", err);
                            self.send
                                .send_error("An error occurred while loading the image, see logs for more details");
                        }
                        return;
                    },
                };
                if !SkinManager::is_valid_size(&image) {
                    self.send.send_error("Invalid skin file. Must be 64x64 or 64x32.");
                    return;
                }

                let filename = sanitize_filename::sanitize_with_options(
                    filename,
                    sanitize_filename::Options {
                        windows: true,
                        ..Default::default()
                    },
                );
                let filename = crate::fs::unique_name(&self.directories.skin_library_dir, &filename, false);
                let path = self.directories.skin_library_dir.join(&*filename);

                if let Err(err) = crate::fs::write_safe(&path, &bytes) {
                    log::error!("Error while saving skin: {:?}", err);
                    self.send.send_error("Error while saving skin, see logs for more details");
                }
            },
            MessageToBackend::SaveToSkinLibrary {
                skin,
                destination,
                result,
            } => {
                _ = result.send(SkinManager::save_skin(&self, &skin, &destination));
            },
            MessageToBackend::CopyPlayerSkin { username } => {
                let lookup_url = format!("https://api.mojang.com/minecraft/profile/lookup/name/{}", username);
                let response = match self.http_client_provider.client().get(&lookup_url).send().await {
                    Ok(r) => r,
                    Err(err) => {
                        log::error!("CopyPlayerSkin: failed to request Mojang API: {:?}", err);
                        self.send.send_error("Failed to request Mojang API");
                        return;
                    },
                };
                if response.status() == reqwest::StatusCode::NOT_FOUND {
                    self.send.send_error(format!("Player '{}' not found", username));
                    return;
                }
                if !response.status().is_success() {
                    log::error!("CopyPlayerSkin: Mojang API returned status {}", response.status());
                    self.send
                        .send_error(format!("Failed to request Mojang API: status {}", response.status()));
                    return;
                }
                let body = match response.text().await {
                    Ok(b) => b,
                    Err(err) => {
                        log::error!("CopyPlayerSkin: failed to read Mojang API response: {:?}", err);
                        self.send.send_error("Failed to read Mojang API response");
                        return;
                    },
                };
                let profile_lookup: serde_json::Value = match serde_json::from_str(&body) {
                    Ok(v) => v,
                    Err(err) => {
                        log::error!("CopyPlayerSkin: failed to deserialize Mojang API response: {:?}", err);
                        self.send.send_error("Failed to deserialize Mojang API response");
                        return;
                    },
                };
                let uuid = match profile_lookup["id"].as_str() {
                    Some(id) => id.to_owned(),
                    None => {
                        log::error!("CopyPlayerSkin: missing 'id' field in Mojang API response");
                        self.send.send_error("Failed to deserialize Mojang API response");
                        return;
                    },
                };

                let session_url = format!("https://sessionserver.mojang.com/session/minecraft/profile/{}", uuid);
                let response = match self.http_client_provider.client().get(&session_url).send().await {
                    Ok(r) => r,
                    Err(err) => {
                        log::error!("CopyPlayerSkin: failed to request session server: {:?}", err);
                        self.send.send_error("Failed to request Mojang session server");
                        return;
                    },
                };
                if !response.status().is_success() {
                    log::error!("CopyPlayerSkin: session server returned status {}", response.status());
                    self.send
                        .send_error(format!("Failed to request Mojang session server: status {}", response.status()));
                    return;
                }
                let body = match response.text().await {
                    Ok(b) => b,
                    Err(err) => {
                        log::error!("CopyPlayerSkin: failed to read session server response: {:?}", err);
                        self.send.send_error("Failed to read Mojang session server response");
                        return;
                    },
                };

                let skin_url = match Self::extract_skin_url_from_profile(&body) {
                    Some(url) => url,
                    None => {
                        self.send.send_error(format!("Player '{}' has no skin", username));
                        return;
                    },
                };

                let url = match url::Url::parse(&*skin_url) {
                    Ok(url) => url,
                    Err(err) => {
                        log::error!("CopyPlayerSkin: failed to parse skin URL: {}", err);
                        self.send.send_error("Failed to parse skin URL");
                        return;
                    },
                };

                let filename = format!("{}.png", username);

                let response = match self.http_client_provider.redirecting().get(url).send().await {
                    Ok(r) => r,
                    Err(err) => {
                        log::error!("CopyPlayerSkin: failed to request skin texture: {:?}", err);
                        self.send.send_error("Error while requesting skin, see logs for more details");
                        return;
                    },
                };
                if !response.status().is_success() {
                    log::error!("CopyPlayerSkin: skin texture request returned status {}", response.status());
                    self.send
                        .send_error(format!("Failed to request skin texture: status {}", response.status()));
                    return;
                }
                let bytes = match response.bytes().await {
                    Ok(bytes) => bytes.to_vec(),
                    Err(err) => {
                        log::error!("CopyPlayerSkin: failed to read skin texture: {:?}", err);
                        self.send.send_error("Error while downloading skin, see logs for more details");
                        return;
                    },
                };

                let image = match image::load_from_memory_with_format(&bytes, image::ImageFormat::Png) {
                    Ok(image) => image,
                    Err(_) => {
                        self.send.send_error("Player skin is not a valid PNG image");
                        return;
                    },
                };
                if !SkinManager::is_valid_size(&image) {
                    self.send.send_error("Player skin has invalid dimensions. Must be 64x64 or 64x32.");
                    return;
                }

                let filename = sanitize_filename::sanitize_with_options(
                    filename,
                    sanitize_filename::Options {
                        windows: true,
                        ..Default::default()
                    },
                );
                let filename = crate::fs::unique_name(&self.directories.skin_library_dir, &filename, false);
                let path = self.directories.skin_library_dir.join(&*filename);

                if let Err(err) = crate::fs::write_safe(&path, &bytes) {
                    log::error!("CopyPlayerSkin: failed to save skin: {:?}", err);
                    self.send.send_error("Error while saving skin, see logs for more details");
                }
            },
            MessageToBackend::Login { account, modal_action } => {
                self.login_flow(&modal_action, Some(account)).await;
                modal_action.set_finished();
            },
            MessageToBackend::Quit => {
                self.should_quit.store(true, Ordering::Relaxed);
            },
            MessageToBackend::MoveInstanceToGroup { instance_id, group } => {
                if let Some(instance) = self.instance_state.write().instances.get_mut(instance_id) {
                    let group = if group.trim_ascii().is_empty() {
                        None
                    } else {
                        Some(group)
                    };
                    instance.configuration.modify(|cfg| cfg.group = group);
                    self.send.send(instance.create_modify_message());
                }
            },
            MessageToBackend::SetLauncherRootFolder(folder) => {
                self.relocate_folder(&*self.directories.root_launcher_dir, &folder);
                self.send.send(MessageToFrontend::RootFolderChanged {
                    new_path: self.directories.root_launcher_dir.clone(),
                });
            },
        }
    }

    async fn start_instance(
        self: &Arc<Self>,
        id: InstanceID,
        quick_play: Option<QuickPlayLaunch>,
        live_game_output: Option<tokio::sync::oneshot::Sender<tokio::sync::mpsc::UnboundedReceiver<GameOutputMsg>>>,
        modal_action: ModalAction,
    ) {
        let keepalive = KeepAlive::new();

        let (dot_minecraft, mut configuration) =
            if let Some(instance) = self.instance_state.write().instances.get_mut(id) {
                if let Some(launch_keepalive) = &instance.launch_keepalive
                    && launch_keepalive.is_alive()
                {
                    modal_action.set_finished_with_error("Can't launch instance, already launching".into());
                    return;
                }

                instance.launch_keepalive = Some(keepalive.create_handle());

                self.send.send(MessageToFrontend::MoveInstanceToTop { id });
                self.send.send(instance.create_modify_message());

                (instance.dot_minecraft_path.clone(), instance.configuration.get().clone())
            } else {
                self.send.send_error("Can't launch instance, unknown id");
                modal_action.set_finished_with_error("Can't launch instance, unknown id".into());
                return;
            };

        crate::launch::apply_global_launch_defaults(&mut configuration, self.config.lock().get());

        scopeguard::defer! {
            modal_action.set_finished();
            drop(keepalive);
            if let Some(instance) = self.instance_state.write().instances.get_mut(id) {
                if let Some(launch_keepalive) = &instance.launch_keepalive && !launch_keepalive.is_alive() {
                    instance.launch_keepalive = None;
                }
                self.restore_mods_folder_if_stopped(instance);
                self.send.send(instance.create_modify_message());
            }
        }

        let Some(login_info) = self.get_login_info(&modal_action, configuration.preferred_account).await else {
            modal_action.set_finished_with_error("Unable to log in to Minecraft account".into());
            return;
        };

        if modal_action.get_finished_at().is_some() || modal_action.has_requested_cancel() {
            return;
        }
        modal_action.clear_trackers();

        // Before the launcher sets up the mods folder, so that a hook that changes mods is changing
        // the instance's own
        let mut post_exit_hook = None;
        if hooks::command_of(&configuration.pre_launch_hook).is_some()
            || hooks::command_of(&configuration.post_exit_hook).is_some()
        {
            let http_client = self.http_client_provider.redirecting();
            let java = tokio::select! {
                java = self.launcher.java_for_hook(&http_client, &configuration, &modal_action) => java,
                _ = modal_action.request_cancel.cancelled() => return,
            };
            let java = match java {
                Ok(java) => java,
                Err(error) => {
                    log::error!("Unable to find Java for the launch hooks: {error:?}");
                    modal_action.set_finished_with_error(error.to_string().into());
                    return;
                },
            };
            let java_args = hooks::java_args(&configuration);

            if let Some(command) = hooks::command_of(&configuration.pre_launch_hook) {
                let Some(variables) = self.hook_variables(id, &java, &java_args) else {
                    return;
                };
                let tracker = modal_action.push_tracker("Running the pre-launch hook".into());
                let result = tokio::select! {
                    result = hooks::run_pre_launch(command, &variables, &dot_minecraft) => result,
                    _ = modal_action.request_cancel.cancelled() => return,
                };
                tracker.set_finished(ProgressTrackerFinishType::from_err(result.is_err()));
                if let Err(error) = result {
                    log::error!("{error}");
                    modal_action.set_finished_with_error(error.to_string().into());
                    return;
                }
                // The launch goes by what it knows about the instance's files, which might be old now
                if let Some(instance) = self.instance_state.write().instances.get_mut(id) {
                    instance.mark_all_dirty(self, false);
                }
                modal_action.clear_trackers();
            }

            post_exit_hook = hooks::command_of(&configuration.post_exit_hook).map(|command| hooks::PostExitHook {
                command: command.into(),
                java,
                java_args,
            });
        }

        tokio::select! {
            _ = self.prelaunch(id, &modal_action) => {},
            _ = modal_action.request_cancel.cancelled() => {
                return;
            }
        };

        if modal_action.get_finished_at().is_some() || modal_action.has_requested_cancel() {
            return;
        }
        modal_action.clear_trackers();

        // Use the account chosen for this instance, never a failed Microsoft login.
        // Legacy clients receive the texture directly through the launch wrapper.
        let mut local_skin = None;
        if let Some(skin) = &login_info.offline_skin
            && configuration.loader != Loader::Vanilla
            && !schema::server::finds_skins_by_name(&configuration.minecraft_version)
        {
            match crate::launch::offline_skin::LocalSkin::install(&dot_minecraft, &login_info.username, skin) {
                Ok(file) => local_skin = Some(file),
                Err(err) => self.send.send_warning(format!("Could not prepare the offline skin: {err}")),
            }
        }

        let launch_tracker = modal_action.push_tracker("Launching".into());
        let result = self
            .launcher
            .launch(
                &self.http_client_provider.redirecting(),
                dot_minecraft,
                configuration,
                quick_play,
                login_info,
                live_game_output.is_some() || cfg!(target_os = "linux"),
                &launch_tracker,
                &modal_action,
            )
            .await;

        if matches!(result, Err(LaunchError::CancelledByUser)) {
            return;
        }

        let is_err = result.is_err();
        match result {
            Ok(mut child) => {
                #[cfg(target_os = "linux")]
                if let Some(stdout) = child.stdout.take() {
                    // Always drain Linux client output so display-init
                    // failures are recognized even when live output is hidden.
                    let mut receiver = log_reader::start_game_output(stdout, child.stderr.take());
                    let (forward_sender, forward_receiver) =
                        tokio::sync::mpsc::unbounded_channel::<GameOutputMsg>();
                    let has_live_consumer = live_game_output
                        .map(|live_game_output| live_game_output.send(forward_receiver).is_ok())
                        .unwrap_or(false);
                    let send = self.send.clone();
                    tokio::task::spawn(async move {
                        let mut reported_display_error = false;
                        while let Some(message) = receiver.recv().await {
                            if !reported_display_error
                                && let Some(error) = message
                                    .text
                                    .iter()
                                    .find_map(|line| log_reader::parse_display_startup_error(line))
                            {
                                send.send_error(error);
                                reported_display_error = true;
                            }
                            if has_live_consumer {
                                let _ = forward_sender.send(message);
                            }
                        }
                    });
                }

                #[cfg(not(target_os = "linux"))]
                if let Some(live_game_output) = live_game_output {
                    if let Some(stdout) = child.stdout.take() {
                        let receiver = log_reader::start_game_output(stdout, child.stderr.take());
                        _ = live_game_output.send(receiver);
                    }
                }

                // Close handles if unused
                child.stderr.take();
                child.stdin.take();
                child.stdout.take();

                if let Some(instance) = self.instance_state.write().instances.get_mut(id) {
                    instance.local_skins.extend(local_skin);
                    instance.processes.push(child.process);
                    instance.post_exit_hook = post_exit_hook;
                    instance.update_session();
                    self.quit_coordinator.set_can_quit(false);
                }
            },
            Err(ref err) => {
                log::error!("Failed to launch due to error: {:?}", &err);
                modal_action.set_finished_with_error(format!("{}", &err).into());
            },
        }

        launch_tracker.set_finished(ProgressTrackerFinishType::from_err(is_err));
    }

    /// What the hooks of an instance can use, going by where the instance is right now.
    fn hook_variables(&self, id: InstanceID, java: &std::path::Path, java_args: &str) -> Option<hooks::HookVariables> {
        let instances = self.instance_state.read();
        let instance = instances.instances.get(id)?;
        Some(hooks::HookVariables::new(
            &instance.name,
            &instance.root_path,
            &instance.dot_minecraft_path,
            java,
            java_args,
        ))
    }

    /// Starts the hook of an instance whose game has just closed, and lets it run on its own.
    pub(crate) fn run_post_exit_hook(&self, id: InstanceID, hook: hooks::PostExitHook) {
        let Some(variables) = self.hook_variables(id, &hook.java, &hook.java_args) else {
            return;
        };
        let Some(dot_minecraft) = self
            .instance_state
            .read()
            .instances
            .get(id)
            .map(|instance| instance.dot_minecraft_path.clone())
        else {
            return;
        };

        match hooks::start_post_exit(&hook.command, &variables, &dot_minecraft) {
            Ok(mut child) => {
                let send = self.send.clone();
                tokio::task::spawn(async move {
                    match child.wait().await {
                        Ok(status) if status.success() => log::info!("Post-exit hook finished"),
                        Ok(status) => {
                            log::warn!("Post-exit hook failed: {status}");
                            send.send_warning(format!(
                                "The post-exit hook failed ({status}). Its output is in logs/post-exit-hook.log"
                            ));
                        },
                        Err(error) => log::error!("Unable to wait for the post-exit hook: {error:?}"),
                    }
                });
            },
            Err(error) => {
                log::error!("{error}");
                self.send.send_error(error.to_string());
            },
        }
    }

    /// Starts the instance, first installing its preset's mods if it's a preset instance that
    /// hasn't been launched yet. That download runs off the message loop, like the launch itself.
    async fn start_instance_installing_preset(
        self: &Arc<Self>,
        id: InstanceID,
        quick_play: Option<QuickPlayLaunch>,
        live_game_output: Option<tokio::sync::oneshot::Sender<tokio::sync::mpsc::UnboundedReceiver<GameOutputMsg>>>,
        modal_action: ModalAction,
    ) {
        let has_pending_preset = self.has_pending_preset(id);
        if !has_pending_preset && !self.has_pre_launch_hook(id) {
            self.start_instance(id, quick_play, live_game_output, modal_action).await;
            return;
        }

        let backend = self.clone();
        tokio::task::spawn(async move {
            if !has_pending_preset || backend.install_pending_preset(id, &modal_action).await {
                backend.start_instance(id, quick_play, live_game_output, modal_action).await;
            }
        });
    }

    /// Whether launching runs a command of the user's first, which can take as long as it likes.
    fn has_pre_launch_hook(&self, id: InstanceID) -> bool {
        let mut instances = self.instance_state.write();
        let Some(instance) = instances.instances.get_mut(id) else {
            return false;
        };
        let mut configuration = instance.configuration.get().clone();
        drop(instances);
        crate::launch::apply_global_launch_defaults(&mut configuration, self.config.lock().get());
        hooks::command_of(&configuration.pre_launch_hook).is_some()
    }

    fn extract_skin_url_from_profile(profile_json: &str) -> Option<Arc<str>> {
        use base64::Engine;
        let parsed: serde_json::Value = serde_json::from_str(profile_json).ok()?;
        for prop in parsed["properties"].as_array()? {
            if prop["name"].as_str() == Some("textures") {
                let encoded = prop["value"].as_str()?;
                let decoded = base64::engine::general_purpose::STANDARD.decode(encoded).ok()?;
                let textures: serde_json::Value = serde_json::from_slice(&decoded).ok()?;
                let url = textures["textures"]["SKIN"]["url"].as_str()?;
                return Some(url.into());
            }
        }
        None
    }

    /// Turns player names into the UUIDs a server matches them on.
    ///
    /// A name no account answers for comes back as `Lookup::NoSuchPlayer` rather than
    /// failing the batch, so one typo in a list of names doesn't cost the rest of them.
    ///
    /// Mojang rate limits this endpoint aggressively and answers 429 well before the
    /// account is genuinely unknown, so those are retried and then reported as
    /// `Lookup::Unavailable`. Conflating the two told people their own account didn't
    /// exist.
    pub async fn resolve_player_names(&self, names: &[Arc<str>]) -> Vec<PlayerLookupResult> {
        let client = self.http_client_provider.client();

        let mut resolved = Vec::with_capacity(names.len());
        for name in names {
            resolved.push(self.lookup_player_name(&client, name).await);
        }

        resolved
    }

    async fn lookup_player_name(&self, client: &reqwest::Client, name: &str) -> PlayerLookupResult {
        // Names are interpolated into the path, so anything that isn't a plain Minecraft
        // name would change the request rather than just miss
        if !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') || name.is_empty() {
            return PlayerLookupResult::NoSuchPlayer;
        }

        let url = format!("https://api.mojang.com/minecraft/profile/lookup/name/{name}");
        const ATTEMPTS: u32 = 3;

        for attempt in 1..=ATTEMPTS {
            let response = match client.get(&url).send().await {
                Ok(response) => response,
                Err(err) => {
                    log::error!("Unable to look up player '{name}': {err:?}");
                    return PlayerLookupResult::Unavailable;
                },
            };

            let status = response.status();

            if status.is_success() {
                let body = match response.text().await {
                    Ok(body) => body,
                    Err(err) => {
                        log::error!("Unable to read the profile for '{name}': {err:?}");
                        return PlayerLookupResult::Unavailable;
                    },
                };

                return match serde_json::from_str::<serde_json::Value>(&body)
                    .ok()
                    .and_then(|profile| profile["id"].as_str().and_then(|id| Uuid::parse_str(id).ok()))
                {
                    Some(uuid) => PlayerLookupResult::Found(uuid),
                    None => {
                        log::debug!("No UUID in the profile Mojang returned for '{name}'");
                        PlayerLookupResult::NoSuchPlayer
                    },
                };
            }

            // 404 is the only answer that actually means the account isn't there. Anything
            // else, including a rate limit, leaves it unknown.
            if status == reqwest::StatusCode::NOT_FOUND {
                log::debug!("No account for player '{name}'");
                return PlayerLookupResult::NoSuchPlayer;
            }

            let rate_limited = status == reqwest::StatusCode::TOO_MANY_REQUESTS;
            if !rate_limited || attempt == ATTEMPTS {
                log::debug!("Lookup of '{name}' answered {status}");
                return PlayerLookupResult::Unavailable;
            }

            log::debug!("Mojang is rate limiting the lookup of '{name}', trying again");
            // Long enough to be worth it, short enough that a small batch doesn't stall.
            // The header is a whole number of seconds when Mojang sends one at all.
            let wait = response
                .headers()
                .get(reqwest::header::RETRY_AFTER)
                .and_then(|value| value.to_str().ok())
                .and_then(|value| value.parse::<u64>().ok())
                .map(Duration::from_secs)
                .unwrap_or_else(|| Duration::from_millis(750 * u64::from(attempt)));

            tokio::time::sleep(wait).await;
        }

        PlayerLookupResult::Unavailable
    }

    pub async fn get_minecraft_profile(&self, account: Uuid) -> Option<MinecraftProfileResponse> {
        if let Some(cached_profile) = self.cached_minecraft_profiles.read().get(&account) {
            if cached_profile.is_valid(Instant::now()) {
                return Some(cached_profile.profile.clone());
            }
        }

        let try_permit = self.login_semaphore.try_acquire();
        let mut _await_permit = None;
        if matches!(try_permit, Err(TryAcquireError::NoPermits)) {
            _await_permit = Some(self.login_semaphore.acquire().await);

            if let Some(cached_profile) = self.cached_minecraft_profiles.read().get(&account) {
                if cached_profile.is_valid(Instant::now()) {
                    return Some(cached_profile.profile.clone());
                }
            }
        }

        let secret_storage = self.get_secret_storage(None).await?;
        let credentials = secret_storage.read_credentials(account).await.ok().flatten().unwrap_or_default();

        Some(self.noninteractive_login_flow_inner(account, credentials).await?.0)
    }

    /// Tells Mojang that a player is joining a server, which that server can then ask about.
    /// Fails with the status, if there was an answer.
    pub async fn join_session(
        &self,
        profile: &MinecraftProfileResponse,
        access_token: &MinecraftAccessToken,
        server_id: &str,
    ) -> Result<(), Option<reqwest::StatusCode>> {
        let client = self.http_client_provider.client();
        let response = session_join_request(&client, profile.id, access_token, server_id).send().await;
        let response = response.map_err(|error| {
            log::error!("Error while making session join request: {error:?}");
            None
        })?;
        let status = response.status();
        if status != reqwest::StatusCode::NO_CONTENT {
            log::error!("Session join failed with status {status}");
            return Err(Some(status));
        }
        Ok(())
    }

    pub async fn noninteractive_login_flow(
        &self,
        account: Uuid,
    ) -> Option<(MinecraftProfileResponse, MinecraftAccessToken)> {
        let _permit = self.login_semaphore.acquire().await;

        let secret_storage = self.get_secret_storage(None).await?;
        let credentials = secret_storage.read_credentials(account).await.ok().flatten().unwrap_or_default();

        if let Some(access_token) = credentials.access_token()
            && let Some(cached_profile) = self.cached_minecraft_profiles.read().get(&account)
            && cached_profile.is_valid(Instant::now())
        {
            return Some((cached_profile.profile.clone(), access_token));
        }

        self.noninteractive_login_flow_inner(account, credentials).await
    }

    pub async fn noninteractive_login_flow_inner(
        &self,
        account: Uuid,
        mut credentials: AccountCredentials,
    ) -> Option<(MinecraftProfileResponse, MinecraftAccessToken)> {
        log::info!("Doing non-interactive login flow for {account}");
        let login_result = self.login(&mut credentials, None, None).await;

        if let Err(LoginError::NeedsUserInteraction) | Err(LoginError::CancelledByUser) = login_result {
            return None;
        }

        let secret_storage = self.get_secret_storage(None).await?;

        let (profile, access_token) = match login_result {
            Ok(login_result) => login_result,
            Err(ref err) => {
                log::error!("Error logging in: {err}");
                self.minecraft_capes.forget(account);
                let _ = secret_storage.delete_credentials(account).await;
                return None;
            },
        };

        self.cached_minecraft_profiles
            .write()
            .insert(profile.id, CachedMinecraftProfile::new(profile.clone()));

        if profile.id != account {
            self.minecraft_capes.forget(account);
            let _ = secret_storage.delete_credentials(account).await;
        }

        self.update_account_info_with_profile(&profile, false);

        if let Err(error) = secret_storage.write_credentials(profile.id, &credentials).await {
            log::warn!("Unable to write credentials to keychain: {error}");
        }

        Some((profile, access_token))
    }

    pub async fn get_secret_storage(&self, modal_action: Option<&ModalAction>) -> Option<&PlatformSecretStorage> {
        match self.secret_storage.get_or_init(PlatformSecretStorage::new).await {
            Ok(secret_storage) => Some(secret_storage),
            Err(error) => {
                log::error!("Error initializing secret storage: {error}");
                if let Some(modal_action) = modal_action {
                    modal_action.set_finished_with_error(format!("Error initializing secret storage: {error}").into());
                }
                return None;
            },
        }
    }

    pub async fn login_flow(
        &self,
        modal_action: &ModalAction,
        selected_account: Option<Uuid>,
    ) -> Option<(MinecraftProfileResponse, MinecraftAccessToken)> {
        let _permit = self.login_semaphore.acquire().await;

        let mut credentials = if let Some(selected_account) = selected_account {
            let secret_storage = self.get_secret_storage(Some(modal_action)).await?;

            match secret_storage.read_credentials(selected_account).await {
                Ok(credentials) => credentials.unwrap_or_default(),
                Err(error) => {
                    log::warn!("Unable to read credentials from keychain: {error}");
                    self.send
                        .send_warning("Unable to read credentials from keychain. You will need to log in again");
                    AccountCredentials::default()
                },
            }
        } else {
            AccountCredentials::default()
        };

        if let Some(selected_account) = selected_account
            && let Some(access_token) = credentials.access_token()
            && let Some(cached_profile) = self.cached_minecraft_profiles.read().get(&selected_account)
        {
            let now = Instant::now();
            if now >= cached_profile.not_before && now < cached_profile.not_after {
                return Some((cached_profile.profile.clone(), access_token));
            }
        }

        let login_tracker = modal_action.push_tracker("Logging in".into());

        let login_result = self.login(&mut credentials, Some(&login_tracker), Some(&modal_action)).await;

        if matches!(login_result, Err(LoginError::CancelledByUser)) {
            modal_action.set_finished();
            return None;
        }

        let secret_storage = self.get_secret_storage(Some(modal_action)).await?;

        let (profile, access_token) = match login_result {
            Ok(login_result) => {
                login_tracker.set_finished(ProgressTrackerFinishType::Normal);
                login_result
            },
            Err(ref err) => {
                log::error!("Error logging in: {err}");

                if let Some(selected_account) = selected_account {
                    self.minecraft_capes.forget(selected_account);
                    let _ = secret_storage.delete_credentials(selected_account).await;
                }

                login_tracker.set_finished(ProgressTrackerFinishType::Error);
                modal_action.set_finished_with_error(format!("Error logging in: {}", &err).into());
                return None;
            },
        };

        self.cached_minecraft_profiles
            .write()
            .insert(profile.id, CachedMinecraftProfile::new(profile.clone()));

        if let Some(selected_account) = selected_account
            && profile.id != selected_account
        {
            self.minecraft_capes.forget(selected_account);
            let _ = secret_storage.delete_credentials(selected_account).await;
        }

        self.update_account_info_with_profile(&profile, true);

        if let Err(error) = secret_storage.write_credentials(profile.id, &credentials).await {
            log::warn!("Unable to write credentials to keychain: {error}");
            self.send.send_warning(
                "Unable to write credentials to keychain. You might need to fully log in again next time",
            );
        }

        Some((profile, access_token))
    }

    pub fn update_account_info_with_profile(&self, profile: &MinecraftProfileResponse, select: bool) {
        let mut account_info = self.account_info.write();

        let info = account_info.get();
        if info.accounts.get(&profile.id).is_some_and(|a| !a.offline)
            && (!select || info.selected_account == Some(profile.id))
        {
            drop(account_info);
            if let Some(skin) = profile.active_skin().cloned() {
                SkinManager::update_account(self, profile.id, skin.url);
            }
            return;
        }

        account_info.modify(|info| {
            if info.accounts.get(&profile.id).is_none_or(|a| a.offline) {
                let account = BackendAccount::new_from_profile(profile);
                info.accounts.insert(profile.id, account);
            }

            if select {
                info.selected_account = Some(profile.id);
            }
        });

        drop(account_info);
        if let Some(skin) = profile.active_skin().cloned() {
            SkinManager::update_account(self, profile.id, skin.url);
        }
    }

    pub async fn download_all_metadata(&self) {
        let Ok(versions) = self.meta.fetch(MinecraftVersionManifestMetadataItem).await else {
            panic!("Unable to get Minecraft version manifest");
        };

        for link in &versions.versions {
            let Ok(version_info) = self.meta.fetch(MinecraftVersionMetadataItem(link)).await else {
                panic!("Unable to get load version: {:?}", link.id);
            };

            let asset_index = format!("{}", version_info.assets);

            let Ok(_) = self
                .meta
                .fetch(AssetsIndexMetadataItem {
                    url: version_info.asset_index.url,
                    cache: self.directories.assets_index_dir.join(format!("{}.json", &asset_index)).into(),
                    hash: version_info.asset_index.sha1,
                })
                .await
            else {
                panic!("Can't get assets index {:?}", version_info.asset_index.url);
            };

            if let Some(arguments) = &version_info.arguments {
                for argument in arguments.game.iter() {
                    let value = match argument {
                        LaunchArgument::Single(launch_argument_value) => launch_argument_value,
                        LaunchArgument::Ruled(launch_argument_ruled) => &launch_argument_ruled.value,
                    };
                    match value {
                        LaunchArgumentValue::Single(shared_string) => {
                            check_argument_expansions(shared_string.as_str());
                        },
                        LaunchArgumentValue::Multiple(shared_strings) => {
                            for shared_string in shared_strings.iter() {
                                check_argument_expansions(shared_string.as_str());
                            }
                        },
                    }
                }
            } else if let Some(legacy_arguments) = &version_info.minecraft_arguments {
                for argument in legacy_arguments.split_ascii_whitespace() {
                    check_argument_expansions(argument);
                }
            }
        }

        let Ok(runtimes) = self.meta.fetch(MojangJavaRuntimesMetadataItem).await else {
            panic!("Unable to get java runtimes manifest");
        };

        for (platform_name, platform) in &runtimes.platforms {
            for (jre_component, components) in &platform.components {
                if components.is_empty() {
                    continue;
                }

                let runtime_component_dir =
                    self.directories.runtime_base_dir.join(jre_component).join(platform_name.as_str());
                let _ = std::fs::create_dir_all(&runtime_component_dir);
                let Ok(runtime_component_dir) = runtime_component_dir.canonicalize() else {
                    panic!("Unable to create runtime component dir");
                };

                for runtime_component in components {
                    let Ok(manifest) = self
                        .meta
                        .fetch(MojangJavaRuntimeComponentMetadataItem {
                            url: runtime_component.manifest.url,
                            cache: runtime_component_dir.join("manifest.json").into(),
                            hash: runtime_component.manifest.sha1,
                        })
                        .await
                    else {
                        panic!("Unable to get java runtime component manifest");
                    };

                    let keys: &[Arc<std::path::Path>] = &[
                        std::path::Path::new("bin/java").into(),
                        std::path::Path::new("bin/javaw.exe").into(),
                        std::path::Path::new("jre.bundle/Contents/Home/bin/java").into(),
                        std::path::Path::new("MinecraftJava.exe").into(),
                    ];

                    let mut known_executable_path = false;
                    for key in keys {
                        if manifest.files.contains_key(key) {
                            known_executable_path = true;
                            break;
                        }
                    }

                    if !known_executable_path {
                        panic!("{}/{} doesn't contain known java executable", jre_component, platform_name);
                    }
                }
            }
        }

        println!("Done downloading all metadata");
    }
}

fn check_argument_expansions(argument: &str) {
    let mut dollar_last = false;
    for (i, character) in argument.char_indices() {
        if character == '$' {
            dollar_last = true;
        } else if dollar_last && character == '{' {
            let remaining = &argument[i..];
            if let Some(end) = remaining.find('}') {
                let to_expand = &argument[i + 1..i + end];
                if ArgumentExpansionKey::from_str(to_expand).is_none() {
                    panic!("Unsupported argument: {:?}", to_expand);
                }
            }
        } else {
            dollar_last = false;
        }
    }
}

async fn send_log_line(
    line: &[u8],
    send: &tokio::sync::mpsc::Sender<Arc<str>>,
    factory: &mut ArcStrFactory,
) -> Result<(), tokio::sync::mpsc::error::SendError<Arc<str>>> {
    match str::from_utf8(&*line) {
        Ok(utf8) => {
            let replaced = log_reader::replace(utf8.trim_ascii_end());
            send.send(factory.create(&replaced)).await?;
        },
        Err(e) => {
            let error = format!("Invalid UTF8: {e}");
            for line in error.split('\n') {
                let replaced = log_reader::replace(line.trim_ascii_end());
                send.send(factory.create(&replaced)).await?;
            }
        },
    }
    Ok(())
}

fn session_join_request(
    client: &reqwest::Client,
    profile: Uuid,
    access_token: &MinecraftAccessToken,
    server_id: &str,
) -> reqwest::RequestBuilder {
    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct SessionJoinRequest<'a> {
        access_token: &'a str,
        selected_profile: String,
        server_id: &'a str,
    }

    let request = SessionJoinRequest {
        access_token: access_token.secret(),
        selected_profile: profile.simple().to_string(),
        server_id,
    };
    client.post("https://sessionserver.mojang.com/session/minecraft/join").json(&request)
}

#[test]
fn session_join_uses_the_mojang_endpoint_and_an_undashed_profile() {
    let profile = Uuid::parse_str("12345678-aaaa-4bbb-8ccc-123456789abc").unwrap();
    let token = MinecraftAccessToken("test-only".into());
    let request = session_join_request(&reqwest::Client::new(), profile, &token, "challenge-42")
        .build()
        .unwrap();
    assert_eq!(request.method(), reqwest::Method::POST);
    assert_eq!(request.url().as_str(), "https://sessionserver.mojang.com/session/minecraft/join");
    let body = request.body().unwrap().as_bytes().unwrap();
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(body).unwrap(),
        serde_json::json!({
            "accessToken": "test-only",
            "selectedProfile": "12345678aaaa4bbb8ccc123456789abc",
            "serverId": "challenge-42"
        })
    );
}
