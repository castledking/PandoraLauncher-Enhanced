use std::{collections::HashMap, io::Cursor, path::Path, sync::Arc, time::SystemTime};

use bridge::{
    message::{AccountSkinResult, BridgeDataLoadState, MessageToFrontend, SkinDestination, SkinLibrary},
    safe_path::SafePath,
};
use image::{DynamicImage, RgbaImage};
use parking_lot::RwLock;
use rustc_hash::FxHashMap;
use schema::{minecraft_profile::SkinVariant, unique_bytes::UniqueBytes};
use tokio::sync::oneshot::Sender;
use uuid::Uuid;

use crate::{BackendState, fs::FolderChanges};

pub struct SkinManager {
    skin_cache: HashMap<RgbaImage, UniqueBytes>,
    skins_download: FxHashMap<Arc<str>, SkinEntry>,
    pub skin_library_state: BridgeDataLoadState,
    skin_library_last: Vec<(SystemTime, SafePath, UniqueBytes)>,
    skin_library: Arc<[UniqueBytes]>,
    skin_library_changes: FolderChanges,
    skin_path_map: HashMap<UniqueBytes, SafePath>,
}

impl Default for SkinManager {
    fn default() -> Self {
        Self {
            skin_cache: HashMap::new(),
            skins_download: Default::default(),
            skin_library_state: Default::default(),
            skin_library_last: Default::default(),
            skin_library: Default::default(),
            skin_library_changes: FolderChanges::all_dirty(),
            skin_path_map: HashMap::new(),
        }
    }
}

enum SkinEntry {
    Loading {
        accounts: Vec<Uuid>,
        frontend_requests: Vec<(SkinVariant, Sender<AccountSkinResult>)>,
    },
    Loaded {
        skin: UniqueBytes,
        head: UniqueBytes,
    },
}

/// The front of the head with its overlay, as a PNG.
fn head_of(skin: &DynamicImage) -> Option<UniqueBytes> {
    let mut head = skin.crop_imm(8, 8, 8, 8);
    image::imageops::overlay(&mut head, &skin.crop_imm(40, 8, 8, 8), 0, 0);

    let mut png = Vec::new();
    let encoder = image::codecs::png::PngEncoder::new_with_quality(
        Cursor::new(&mut png),
        image::codecs::png::CompressionType::Best,
        Default::default(),
    );
    head.write_with_encoder(encoder).ok()?;
    Some(UniqueBytes::new(&png))
}

/// Check the dimensions before decoding, including when a skin came from the account file.
pub(crate) fn decode_offline_skin(skin: &bridge::account::OfflineSkin) -> Result<DynamicImage, &'static str> {
    const INVALID: &str = "Choose a 64×64 or 64×32 PNG skin.";
    if skin.png.len() > 1024 * 1024 {
        return Err("Choose a PNG skin no larger than 1 MiB.");
    }
    if skin.variant == SkinVariant::Other {
        return Err(INVALID);
    }
    let reader = image::ImageReader::with_format(Cursor::new(&*skin.png), image::ImageFormat::Png);
    if !matches!(reader.into_dimensions(), Ok((64, 32 | 64))) {
        return Err(INVALID);
    }
    image::load_from_memory_with_format(&skin.png, image::ImageFormat::Png).map_err(|_| INVALID)
}

pub(crate) fn offline_head(skin: &bridge::account::OfflineSkin) -> Result<UniqueBytes, &'static str> {
    head_of(&decode_offline_skin(skin)?).ok_or("Could not create the offline account icon.")
}

impl SkinManager {
    fn create_skin(&mut self, image: RgbaImage, bytes: &[u8]) -> UniqueBytes {
        if let Some(cached) = self.skin_cache.get(&image) {
            cached.clone()
        } else {
            let skin = UniqueBytes::new(bytes);
            self.skin_cache.insert(image.clone(), skin.clone());
            skin
        }
    }

    pub fn remove_skin(backend: &BackendState, image_bytes: UniqueBytes) {
        let skin_manager = backend.skin_manager.write();
        let Some(skin_path) = skin_manager.skin_path_map.get(&image_bytes) else {
            log::warn!("Unable to find skin for deletion");
            return;
        };
        let skin_path = skin_path.to_path(&backend.directories.skin_library_dir);
        let Ok(_) = std::fs::remove_file(&skin_path) else {
            log::warn!("Unable to delete skin at {}", skin_path.display());
            return;
        };
    }

    /// Writes a skin into the library, and returns the name of its file.
    pub fn save_skin(
        backend: &BackendState,
        skin: &UniqueBytes,
        destination: &SkinDestination,
    ) -> Result<Arc<str>, Arc<str>> {
        let valid = image::load_from_memory_with_format(skin, image::ImageFormat::Png)
            .is_ok_and(|image| Self::is_valid_size(&image));
        if !valid {
            return Err("Invalid skin. Must be a 64x64 or 64x32 PNG image.".into());
        }

        let folder = &backend.directories.skin_library_dir;
        let path = match destination {
            SkinDestination::New { name } => {
                folder.join(&*crate::fs::unique_name(folder, &skin_file_name(name), false))
            },
            SkinDestination::File { name } => folder.join(skin_file_name(name)),
            SkinDestination::Replace { skin } => backend
                .skin_manager
                .read()
                .skin_path_map
                .get(skin)
                .map(|path| path.to_path(folder))
                .filter(|path| path.is_file())
                .ok_or("The skin this was made from isn't in the skin library anymore")?,
        };
        crate::fs::write_safe(&path, skin).map_err(|err| {
            log::error!("Error while saving skin to {}: {err:?}", path.display());
            Arc::from(format!("Unable to save skin: {err}"))
        })?;
        Ok(path.file_name().unwrap_or_default().to_string_lossy().into())
    }

    pub fn frontend_request(
        backend: &BackendState,
        skin_url: Arc<str>,
        skin_variant: SkinVariant,
        send: Sender<AccountSkinResult>,
    ) {
        {
            let mut skin_manager = backend.skin_manager.write();
            if let Some(existing) = skin_manager.skins_download.get_mut(&skin_url) {
                match existing {
                    SkinEntry::Loading { frontend_requests, .. } => {
                        frontend_requests.push((skin_variant, send));
                    },
                    SkinEntry::Loaded { skin, .. } => {
                        let skin = skin.clone();
                        drop(skin_manager);
                        _ = send.send(AccountSkinResult::Success {
                            skin: Some(skin),
                            variant: skin_variant,
                        });
                    },
                }
                return;
            }
            skin_manager.skins_download.insert(
                skin_url.clone(),
                SkinEntry::Loading {
                    accounts: Vec::new(),
                    frontend_requests: vec![(skin_variant, send)],
                },
            );
        }

        Self::download_skin(backend, skin_url);
    }

    pub fn update_account(backend: &BackendState, account: Uuid, skin_url: Arc<str>) {
        {
            let mut skin_manager = backend.skin_manager.write();
            if let Some(existing) = skin_manager.skins_download.get_mut(&skin_url) {
                match existing {
                    SkinEntry::Loading { accounts, .. } => {
                        accounts.push(account);
                    },
                    SkinEntry::Loaded { head, .. } => {
                        let head = head.clone();
                        drop(skin_manager);
                        backend.account_info.write().modify(move |account_info| {
                            if let Some(account) = account_info.accounts.get_mut(&account).filter(|a| !a.offline) {
                                account.head = Some(head);
                            }
                        });
                    },
                }
                return;
            }
            skin_manager.skins_download.insert(
                skin_url.clone(),
                SkinEntry::Loading {
                    accounts: vec![account],
                    frontend_requests: Vec::new(),
                },
            );
        }

        Self::download_skin(backend, skin_url);
    }

    /// Gives an account the head of a skin it was just given.
    pub fn show_head_of(backend: &BackendState, account: Uuid, skin: &[u8]) {
        let image = image::load_from_memory(skin).ok().filter(Self::is_valid_size);
        let Some(head) = image.as_ref().and_then(head_of) else {
            return;
        };
        backend.account_info.write().modify(|account_info| {
            if let Some(account) = account_info.accounts.get_mut(&account).filter(|a| !a.offline) {
                account.head = Some(head);
            }
        });
    }

    pub fn is_valid_size(image: &DynamicImage) -> bool {
        if image.width() != 64 {
            return false;
        }
        image.height() == 64 || image.height() == 32
    }

    fn set_failed(skin_manager: Arc<RwLock<Self>>, skin_url: Arc<str>) {
        // Forgotten, so the next one to ask for it tries again
        let previous = skin_manager.write().skins_download.remove(&skin_url);

        if let Some(SkinEntry::Loading { frontend_requests, .. }) = previous {
            for (_, frontend_request) in frontend_requests {
                _ = frontend_request.send(AccountSkinResult::UnableToLoadSkin);
            }
        }
    }

    pub fn download_skin(backend: &BackendState, skin_url: Arc<str>) {
        let skin_manager = backend.skin_manager.clone();
        let account_info = backend.account_info.clone();
        let http_client = backend.http_client_provider.client();

        tokio::task::spawn(async move {
            log::info!("Downloading skin from {}", skin_url);
            let Ok(response) = http_client.get(&*skin_url).send().await else {
                log::warn!("Http error while requesting skin from {}", skin_url);
                Self::set_failed(skin_manager, skin_url);
                return;
            };
            let Ok(bytes) = response.bytes().await else {
                log::warn!("Http error while downloading skin bytes from {}", skin_url);
                Self::set_failed(skin_manager, skin_url);
                return;
            };
            let Ok(image) = image::load_from_memory(&bytes) else {
                log::warn!("Image load error for skin from {}", skin_url);
                Self::set_failed(skin_manager, skin_url);
                return;
            };
            if !Self::is_valid_size(&image) {
                log::warn!("Invalid skin size for {}, got {}x{}", skin_url, image.width(), image.height());
                Self::set_failed(skin_manager, skin_url);
                return;
            }

            log::info!("Successfully downloaded skin from {}", skin_url);

            let Some(head_png) = head_of(&image) else {
                log::warn!("Error creating head for {}", skin_url);
                Self::set_failed(skin_manager, skin_url);
                return;
            };

            let mut skin_manager_guard = skin_manager.write();
            let skin = skin_manager_guard.create_skin(image.into_rgba8(), &*bytes);

            let previous = skin_manager_guard.skins_download.insert(
                skin_url.clone(),
                SkinEntry::Loaded {
                    skin: skin.clone(),
                    head: head_png.clone(),
                },
            );

            drop(skin_manager_guard);

            let Some(SkinEntry::Loading {
                accounts,
                frontend_requests,
            }) = previous
            else {
                return;
            };

            for (variant, frontend_request) in frontend_requests {
                _ = frontend_request.send(AccountSkinResult::Success {
                    skin: Some(skin.clone()),
                    variant,
                });
            }

            if accounts.is_empty() {
                return;
            }

            let mut account_info = account_info.write();
            account_info.modify(move |info| {
                for uuid in accounts {
                    if let Some(account) = info.accounts.get_mut(&uuid).filter(|a| !a.offline) {
                        account.head = Some(head_png.clone());
                    }
                }
            });
        });
    }

    pub fn skin_library_mark_dirty(backend: &Arc<BackendState>, changes: FolderChanges) {
        if changes.is_empty() {
            return;
        }

        let mut skin_manager = backend.skin_manager.write();
        changes.apply_to(&mut skin_manager.skin_library_changes);

        skin_manager.skin_library_state.set_dirty();
        if skin_manager.skin_library_state.should_load() {
            drop(skin_manager);
            Self::load_skin_library(backend);
        }
    }

    pub fn load_skin_library(backend: &Arc<BackendState>) {
        let (all_dirty, dirty_paths) = {
            let mut skin_manager = backend.skin_manager.write();
            if skin_manager.skin_library_changes.is_empty() {
                return;
            }

            if !skin_manager.skin_library_state.should_load() {
                return;
            }
            skin_manager.skin_library_state.load_started();

            skin_manager.skin_library_changes.take()
        };

        let skin_library_dir = backend.directories.skin_library_dir.clone();
        let backend = backend.clone();
        backend
            .file_watching
            .write()
            .watch_filesystem(skin_library_dir.clone(), crate::WatchTarget::SkinLibraryDir);

        if all_dirty {
            tokio::task::spawn_blocking(move || {
                let Ok(read_dir) = std::fs::read_dir(&skin_library_dir) else {
                    let mut skin_manager = backend.skin_manager.write();
                    skin_manager.skin_library_last = Default::default();
                    skin_manager.skin_library = Default::default();
                    skin_manager.skin_path_map = Default::default();
                    backend.send.send(MessageToFrontend::SkinLibraryUpdated {
                        skin_library: SkinLibrary {
                            state: skin_manager.skin_library_state.clone(),
                            skins: skin_manager.skin_library.clone(),
                            folder: skin_library_dir.clone(),
                        },
                    });
                    skin_manager.skin_library_state.load_finished();
                    if skin_manager.skin_library_state.should_load() {
                        SkinManager::load_skin_library(&backend);
                    }
                    return;
                };

                let mut skins = Vec::new();
                for entry in read_dir {
                    let Ok(entry) = entry else {
                        break;
                    };

                    let path = entry.path();
                    let Some(safe_path) = SafePath::from_std_path(Path::new(&entry.file_name())) else {
                        continue;
                    };

                    let Ok(bytes) = std::fs::read(&path) else {
                        continue;
                    };
                    let Ok(image) = image::load_from_memory_with_format(&bytes, image::ImageFormat::Png) else {
                        continue;
                    };
                    if !Self::is_valid_size(&image) {
                        continue;
                    }

                    let mut time = SystemTime::UNIX_EPOCH;
                    if let Ok(metadata) = path.metadata() {
                        if let Ok(created) = metadata.created() {
                            time = time.max(created);
                        }
                        if let Ok(modified) = metadata.modified() {
                            time = time.max(modified);
                        }
                    }

                    skins.push((time, safe_path, image, bytes));
                }

                skins.sort_by_key(|(time, _, _, _)| *time);

                let mut skin_manager = backend.skin_manager.write();
                let skins = skins
                    .into_iter()
                    .map(|(time, path, image, bytes)| (time, path, skin_manager.create_skin(image.to_rgba8(), &bytes)))
                    .collect::<Vec<_>>();
                skin_manager.skin_library = skins.iter().map(|(_, _, bytes)| bytes.clone()).collect();
                skin_manager.skin_path_map =
                    skins.iter().map(|(_, path, bytes)| (bytes.clone(), path.clone())).collect();
                skin_manager.skin_library_last = skins;
                backend.send.send(MessageToFrontend::SkinLibraryUpdated {
                    skin_library: SkinLibrary {
                        state: skin_manager.skin_library_state.clone(),
                        skins: skin_manager.skin_library.clone(),
                        folder: skin_library_dir.clone(),
                    },
                });
                skin_manager.skin_library_state.load_finished();
                if skin_manager.skin_library_state.should_load() {
                    SkinManager::load_skin_library(&backend);
                }
            });
        } else {
            let skin_library_dir = skin_library_dir.clone();
            tokio::task::spawn_blocking(move || {
                let mut skins = Vec::new();
                for relative_path in &dirty_paths {
                    let path = relative_path.to_path(&skin_library_dir);

                    let mut time = SystemTime::UNIX_EPOCH;
                    if let Ok(metadata) = path.metadata() {
                        if let Ok(created) = metadata.created() {
                            time = time.max(created);
                        }
                        if let Ok(modified) = metadata.modified() {
                            time = time.max(modified);
                        }
                    }

                    let Ok(bytes) = std::fs::read(&path) else {
                        continue;
                    };
                    let Ok(image) = image::load_from_memory_with_format(&bytes, image::ImageFormat::Png) else {
                        continue;
                    };
                    if !Self::is_valid_size(&image) {
                        continue;
                    }

                    skins.push((time, relative_path.clone(), image, bytes));
                }

                let mut skin_manager = backend.skin_manager.write();

                let mut skins = skins
                    .into_iter()
                    .map(|(time, path, image, bytes)| (time, path, skin_manager.create_skin(image.to_rgba8(), &bytes)))
                    .collect::<Vec<_>>();

                for existing in std::mem::take(&mut skin_manager.skin_library_last) {
                    if !dirty_paths.contains(&existing.1) {
                        skins.push(existing);
                    }
                }

                skins.sort_by_key(|(time, _, _)| *time);

                skin_manager.skin_library = skins.iter().map(|(_, _, bytes)| bytes.clone()).collect();
                skin_manager.skin_path_map =
                    skins.iter().map(|(_, path, bytes)| (bytes.clone(), path.clone())).collect();
                skin_manager.skin_library_last = skins;
                backend.send.send(MessageToFrontend::SkinLibraryUpdated {
                    skin_library: SkinLibrary {
                        state: skin_manager.skin_library_state.clone(),
                        skins: skin_manager.skin_library.clone(),
                        folder: backend.directories.skin_library_dir.clone(),
                    },
                });
                skin_manager.skin_library_state.load_finished();
                if skin_manager.skin_library_state.should_load() {
                    SkinManager::load_skin_library(&backend);
                }
            });
        }
    }
}

/// What a skin of this name is saved as: a PNG directly in the library, whatever's in the name.
fn skin_file_name(name: &str) -> String {
    let name = name.trim();
    let name = name.strip_suffix(".png").unwrap_or(name).trim();
    let name = sanitize_filename::sanitize_with_options(
        name,
        sanitize_filename::Options {
            windows: true,
            ..Default::default()
        },
    );
    let name = name.trim_start_matches('.');
    format!("{}.png", if name.is_empty() { "skin" } else { name })
}

#[cfg(test)]
mod tests {
    use image::{DynamicImage, Rgba, RgbaImage};

    use super::{head_of, skin_file_name};

    #[test]
    fn heads_are_the_face_with_its_overlay() {
        let (face, hat, other) = (Rgba([200, 150, 100, 255]), Rgba([20, 30, 40, 255]), Rgba([255, 0, 255, 255]));
        for height in [32, 64] {
            let skin = RgbaImage::from_fn(64, height, |x, y| match (x, y) {
                (8..16, 8..16) => face,
                // A brim over the top row
                (40..48, 8) => hat,
                (40..48, 9..16) => Rgba([0; 4]),
                _ => other,
            });
            let head = image::load_from_memory(&head_of(&DynamicImage::from(skin)).unwrap())
                .unwrap()
                .into_rgba8();
            assert_eq!(head.dimensions(), (8, 8));
            for (_, y, pixel) in head.enumerate_pixels() {
                assert_eq!(*pixel, if y == 0 { hat } else { face });
            }
        }
    }

    #[test]
    fn skin_names_stay_in_the_library() {
        for (name, file) in [
            ("My skin", "My skin.png"),
            (" knight.png ", "knight.png"),
            ("", "skin.png"),
            ("..", "skin.png"),
            (".png", "skin.png"),
            ("../../evil", "evil.png"),
            ("a/b\\c:d", "abcd.png"),
        ] {
            assert_eq!(skin_file_name(name), file, "{name}");
        }
    }
}
