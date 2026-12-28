use std::{
    ffi::OsStr,
    hash::Hash,
    io::{BufRead, Cursor, Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, SystemTime},
};

use bridge::{
    instance::{
        ContentSummary, ContentType, ContentUpdateStatus, ModpackFile, ModpackFilePath, ModpackFileSource,
        UNKNOWN_CONTENT_SUMMARY,
    },
    safe_path::SafePath,
};
use image::{DynamicImage, GenericImageView, imageops::FilterType};
use indexmap::IndexMap;
use parking_lot::{Mutex, RwLock, RwLockReadGuard};
use rayon::iter::{IntoParallelRefIterator, ParallelExtend, ParallelIterator};
use rc_zip_sync::EntryHandle;
use rustc_hash::{FxHashMap, FxHashSet};
use schema::{
    content::ContentSource,
    curseforge::{CachedCurseforgeFileInfo, CurseforgeFile, CurseforgeModpackManifestJson},
    fabric_mod::{FabricModJson, Icon, Person},
    forge_mod::{JarJarMetadata, McModInfo, ModsToml},
    loader::Loader,
    modrinth::{ModrinthFile, ModrinthSideRequirement},
    mrpack::ModrinthIndexJson,
    resourcepack::PackMcmeta,
    unique_bytes::UniqueBytes,
};
use serde::{Deserialize, Serialize};
use serde_with::{DeserializeAs, serde_as};
use sha1::{Digest, Sha1};
use ustr::Ustr;

#[derive(Clone)]
pub enum ContentUpdateAction {
    ErrorNotFound,
    ErrorInvalidHash,
    AlreadyUpToDate,
    ManualInstall,
    Modrinth {
        file: ModrinthFile,
        project_id: Arc<str>,
    },
    Curseforge {
        file: CurseforgeFile,
        project_id: u32,
    },
}

impl ContentUpdateAction {
    pub fn to_status(&self) -> ContentUpdateStatus {
        match self {
            ContentUpdateAction::ErrorNotFound => ContentUpdateStatus::ErrorNotFound,
            ContentUpdateAction::ErrorInvalidHash => ContentUpdateStatus::ErrorInvalidHash,
            ContentUpdateAction::AlreadyUpToDate => ContentUpdateStatus::AlreadyUpToDate,
            ContentUpdateAction::ManualInstall => ContentUpdateStatus::ManualInstall,
            ContentUpdateAction::Modrinth { .. } => ContentUpdateStatus::Modrinth,
            ContentUpdateAction::Curseforge { .. } => ContentUpdateStatus::Curseforge,
        }
    }
}

#[derive(Clone, Copy, Debug, strum::EnumIter)]
enum ZipMetadataFile {
    McModInfo, // Legacy forge mod
    FabricModJson,
    ModsToml,
    NeoforgeModsToml,
    JarJar,
    JavaManifest,
    PackMcmeta,
    ModrinthIndexJson,
    ManifestJson,   // CurseForge modpack
    PaperPluginYml, // Paper plugin
    PluginYml,      // Bukkit/Spigot/Paper plugin
}

impl ZipMetadataFile {
    pub fn priority(self, extension: Option<&OsStr>) -> i32 {
        let mut priority = match self {
            ZipMetadataFile::McModInfo => 1, // If a legacy forge mod manifest is present, that's probably the one we want
            ZipMetadataFile::JarJar => -1,   // Fallback
            // Below the mod descriptors: a jar that is both a Fabric mod and a plugin has to stay a
            // mod, or installing it into a modded client would put it in `plugins/`. A jar with
            // both plugin descriptors also runs on Spigot, so `plugin.yml` wins.
            ZipMetadataFile::PluginYml => -2,
            ZipMetadataFile::PaperPluginYml => -3,
            ZipMetadataFile::JavaManifest => -4, // Fallback
            _ => 0,
        };

        if extension.is_some() && extension == self.expected_zipfile_extension() {
            priority += 100;
        }

        priority
    }

    pub fn expected_zipfile_extension(self) -> Option<&'static OsStr> {
        match self {
            ZipMetadataFile::McModInfo => Some(OsStr::new("jar")),
            ZipMetadataFile::FabricModJson => Some(OsStr::new("jar")),
            ZipMetadataFile::ModsToml => Some(OsStr::new("jar")),
            ZipMetadataFile::NeoforgeModsToml => Some(OsStr::new("jar")),
            ZipMetadataFile::JarJar => Some(OsStr::new("jar")),
            ZipMetadataFile::JavaManifest => Some(OsStr::new("jar")),
            ZipMetadataFile::PackMcmeta => Some(OsStr::new("zip")),
            ZipMetadataFile::ModrinthIndexJson => Some(OsStr::new("mrpack")),
            ZipMetadataFile::ManifestJson => Some(OsStr::new("zip")),
            ZipMetadataFile::PaperPluginYml | ZipMetadataFile::PluginYml => Some(OsStr::new("jar")),
        }
    }

    pub fn by_path(path: &str) -> Option<Self> {
        match path {
            "mcmod.info" => Some(ZipMetadataFile::McModInfo),
            "fabric.mod.json" => Some(ZipMetadataFile::FabricModJson),
            "META-INF/mods.toml" => Some(ZipMetadataFile::ModsToml),
            "META-INF/neoforge.mods.toml" => Some(ZipMetadataFile::NeoforgeModsToml),
            "META-INF/jarjar/metadata.json" => Some(ZipMetadataFile::JarJar),
            "META-INF/MANIFEST.MF" => Some(ZipMetadataFile::JavaManifest),
            "pack.mcmeta" => Some(ZipMetadataFile::PackMcmeta),
            "modrinth.index.json" => Some(ZipMetadataFile::ModrinthIndexJson),
            "manifest.json" => Some(ZipMetadataFile::ManifestJson),
            "paper-plugin.yml" => Some(ZipMetadataFile::PaperPluginYml),
            "plugin.yml" => Some(ZipMetadataFile::PluginYml),
            _ => None,
        }
    }

    pub fn contains_children(self) -> bool {
        match self {
            ZipMetadataFile::ModrinthIndexJson | ZipMetadataFile::ManifestJson => true,
            _ => false,
        }
    }
}

#[derive(Eq, Hash, PartialEq)]
pub struct ContentUpdateKey {
    pub hash: [u8; 20],
    pub loader: Loader,
    pub version: Ustr,
}

/// Revalidate cached project icons after this long so icon updates on Modrinth or CurseForge
/// eventually show up in installed content lists.
const REMOTE_ICON_MAX_AGE: Duration = Duration::from_secs(6 * 60 * 60);

#[derive(Clone)]
struct CachedRemoteIcon {
    bytes: Option<UniqueBytes>,
    cached_at: Option<SystemTime>,
    /// True after an explicit invalidation (such as Set Project) so the next fetch also bypasses
    /// in-memory project metadata caches.
    force_reload: bool,
}

impl CachedRemoteIcon {
    fn is_fresh(&self) -> bool {
        if self.force_reload || self.bytes.is_none() {
            return false;
        }
        let Some(cached_at) = self.cached_at else {
            return false;
        };
        match SystemTime::now().duration_since(cached_at) {
            Ok(age) => age < REMOTE_ICON_MAX_AGE,
            Err(_) => false,
        }
    }
}

pub struct ModMetadataManager {
    content_library_dir: Arc<Path>,
    sources_dir: PathBuf,
    cached_curseforge_info_dat: PathBuf,
    by_hash: RwLock<FxHashMap<[u8; 20], Arc<ContentSummary>>>,
    content_sources: RwLock<ContentSources>,
    parents_by_missing_child: RwLock<FxHashMap<[u8; 20], FxHashSet<[u8; 20]>>>,
    cached_curseforge_info: RwLock<FxHashMap<u32, CachedCurseforgeFileInfo>>,
    parents_by_missing_curseforge_id: RwLock<FxHashMap<u32, FxHashSet<[u8; 20]>>>,
    curseforge_info_dirty: AtomicBool,
    pub updates: RwLock<FxHashMap<ContentUpdateKey, ContentUpdateAction>>,
    remote_icons_dir: PathBuf,
    /// Project icons for content that doesn't ship one, by [`remote_icon_key`].
    remote_icons: RwLock<FxHashMap<Arc<str>, CachedRemoteIcon>>,
    /// Hashes looked up on Modrinth and CurseForge this session, so a lookup isn't repeated every
    /// time a folder reloads
    identify_attempts: Mutex<FxHashSet<[u8; 20]>>,
    /// Icons requested this session, by [`remote_icon_key`]
    remote_icon_attempts: Mutex<FxHashSet<Arc<str>>>,
}

impl ModMetadataManager {
    pub fn load(content_meta_dir: Arc<Path>, content_library_dir: Arc<Path>) -> Self {
        let legacy_sources_json = content_meta_dir.join("sources.json");
        let sources_dir = content_meta_dir.join("sources");
        let cached_curseforge_info_dat = content_meta_dir.join("cached_curseforge_info.dat");
        let remote_icons_dir = content_meta_dir.join("remote_icons");

        let content_sources = if sources_dir.is_dir() {
            ContentSources::load_all(&sources_dir).unwrap_or_default()
        } else if let Ok(data) = std::fs::read(&legacy_sources_json) {
            let legacy = serde_json::from_slice(&data);
            if let Ok(legacy) = legacy {
                let content_sources = ContentSources::from_legacy(legacy);
                content_sources.write_all_to_file(&sources_dir);
                _ = std::fs::remove_file(legacy_sources_json);
                content_sources
            } else {
                _ = std::fs::remove_file(legacy_sources_json);
                Default::default()
            }
        } else {
            Default::default()
        };

        let mut cached_curseforge_info = FxHashMap::default();
        if let Ok(data) = std::fs::read(&cached_curseforge_info_dat) {
            let mut cursor = Cursor::new(data);
            let mut buffer = [0_u8; 35];
            loop {
                let data_start = cursor.position() + 8;
                if cursor.read_exact(&mut buffer).is_err() {
                    break;
                }
                let checksum = u32::from_le_bytes(buffer[0..4].try_into().unwrap());
                let data_len = u32::from_le_bytes(buffer[4..8].try_into().unwrap());
                let file_id = u32::from_le_bytes(buffer[8..12].try_into().unwrap());
                let hash: [u8; 20] = buffer[12..32].try_into().unwrap();
                let disabled_third_party_downloads = (buffer[32] & 1) == 1;
                let filename_length = u16::from_le_bytes(buffer[33..35].try_into().unwrap());

                let filename_start = cursor.position() as usize;
                let filename_end = filename_start + filename_length as usize;

                cursor.set_position(data_start + data_len as u64);

                // Calculate and compare checksum
                let all_bytes = &cursor.get_ref()[data_start as usize..filename_end];
                let calculated_checksum = crc32fast::hash(all_bytes);
                if checksum != calculated_checksum {
                    log::error!(
                        "Cached curseforge info checksum failed, expected {:x}, got {:x}",
                        checksum,
                        calculated_checksum
                    );
                    continue;
                }

                let filename_bytes = &cursor.get_ref()[filename_start..filename_end];
                let Ok(filename_str) = str::from_utf8(filename_bytes) else {
                    continue;
                };

                let info = CachedCurseforgeFileInfo {
                    hash,
                    filename: filename_str.into(),
                    disabled_third_party_downloads,
                };
                cached_curseforge_info.insert(file_id, info);
            }
        }

        Self {
            content_library_dir,
            sources_dir,
            cached_curseforge_info_dat,
            by_hash: Default::default(),
            content_sources: RwLock::new(content_sources),
            parents_by_missing_child: Default::default(),
            cached_curseforge_info: RwLock::new(cached_curseforge_info),
            parents_by_missing_curseforge_id: Default::default(),
            curseforge_info_dirty: AtomicBool::new(false),
            updates: Default::default(),
            remote_icons_dir,
            remote_icons: Default::default(),
            identify_attempts: Default::default(),
            remote_icon_attempts: Default::default(),
        }
    }

    pub fn read_content_sources(&self) -> RwLockReadGuard<'_, ContentSources> {
        self.content_sources.read()
    }

    pub fn write_changes(&self) {
        if self.curseforge_info_dirty.swap(false, Ordering::AcqRel) {
            let mut data = Vec::new();
            for (file_id, info) in self.cached_curseforge_info.read().iter() {
                if info.filename.len() >= 1 << 15 {
                    continue;
                }

                let checksum_start = data.len();
                data.extend_from_slice(&[0; 8]);

                let data_start = data.len();
                data.extend_from_slice(&u32::to_le_bytes(*file_id));
                data.extend_from_slice(&info.hash);
                data.push(info.disabled_third_party_downloads as u8);
                data.extend_from_slice(&u16::to_le_bytes(info.filename.len() as u16));
                data.extend_from_slice(info.filename.as_bytes());

                let bytes = &data[data_start..];
                let data_len = bytes.len();
                let checksum = crc32fast::hash(bytes);
                data[checksum_start..checksum_start + 4].copy_from_slice(&u32::to_le_bytes(checksum));
                data[checksum_start + 4..checksum_start + 8].copy_from_slice(&u32::to_le_bytes(data_len as u32));
            }
            _ = crate::fs::write_safe(&self.cached_curseforge_info_dat, &data);
        }
        self.content_sources.write().write_dirty_to_folder(&self.sources_dir);
    }

    pub fn set_content_source(&self, hash: [u8; 20], source: ContentSource) {
        if source == ContentSource::Manual {
            return;
        }
        self.content_sources.write().set(&hash, source);
    }

    /// Returns true the first time a hash is passed in this session, so its project only gets
    /// looked up once
    pub fn claim_identify_attempt(&self, hash: [u8; 20]) -> bool {
        self.identify_attempts.lock().insert(hash)
    }

    /// Lets a failed lookup be tried again the next time the folder loads
    pub fn release_identify_attempts(&self, hashes: impl IntoIterator<Item = [u8; 20]>) {
        let mut attempts = self.identify_attempts.lock();
        for hash in hashes {
            attempts.remove(&hash);
        }
    }

    /// Whether the content file itself ships an icon, before any remote project icon is applied.
    pub fn has_embedded_icon(&self, hash: &[u8; 20]) -> bool {
        self.by_hash
            .read()
            .get(hash)
            .is_some_and(|summary| summary.png_icon.is_some())
    }

    /// Returns `Some(force_reload)` if the icon for this key is missing or stale and hasn't been
    /// requested this session.
    pub fn claim_remote_icon_attempt(&self, key: &Arc<str>) -> Option<bool> {
        let entry = self.remote_icon_entry(key);
        if entry.is_fresh() {
            return None;
        }
        self.remote_icon_attempts
            .lock()
            .insert(key.clone())
            .then_some(entry.force_reload)
    }

    pub fn release_remote_icon_attempt(&self, key: &str) {
        self.remote_icon_attempts.lock().remove(key);
    }

    /// Marks a project's cached remote icon stale so the next folder load re-fetches it from
    /// Modrinth or CurseForge while keeping any existing icon visible until the update arrives.
    pub fn invalidate_remote_icon(&self, source: &ContentSource) {
        let Some(key) = remote_icon_key(source) else {
            return;
        };
        self.remote_icon_attempts.lock().remove(&key);
        let mut icons = self.remote_icons.write();
        if let Some(entry) = icons.get_mut(&key) {
            entry.cached_at = None;
            entry.force_reload = true;
        } else {
            let path = self.remote_icons_dir.join(format!("{key}.png"));
            let bytes = std::fs::read(&path).ok().map(UniqueBytes::from);
            icons.insert(
                key,
                CachedRemoteIcon {
                    bytes,
                    cached_at: None,
                    force_reload: true,
                },
            );
        }
    }

    fn remote_icon_entry(&self, key: &Arc<str>) -> CachedRemoteIcon {
        if let Some(entry) = self.remote_icons.read().get(key) {
            return entry.clone();
        }

        let path = self.remote_icons_dir.join(format!("{key}.png"));
        let entry = match std::fs::read(&path) {
            Ok(bytes) => {
                let cached_at = std::fs::metadata(&path).and_then(|meta| meta.modified()).ok();
                CachedRemoteIcon {
                    bytes: Some(UniqueBytes::from(bytes)),
                    cached_at,
                    force_reload: false,
                }
            },
            Err(_) => CachedRemoteIcon {
                bytes: None,
                cached_at: None,
                force_reload: false,
            },
        };
        self.remote_icons.write().insert(key.clone(), entry.clone());
        entry
    }

    fn remote_icon(&self, key: &Arc<str>) -> Option<UniqueBytes> {
        self.remote_icon_entry(key).bytes
    }

    /// Decodes a downloaded project icon and saves it, returning true if the stored icon changed
    /// (including when no icon was cached before).
    pub fn store_remote_icon(&self, key: Arc<str>, image_bytes: &[u8]) -> bool {
        let Some(icon) = load_icon_bytes_as_png(image_bytes) else {
            return false;
        };

        _ = crate::fs::write_safe(&self.remote_icons_dir.join(format!("{key}.png")), &icon);
        let mut icons = self.remote_icons.write();
        let changed = icons
            .get(&key)
            .and_then(|prev| prev.bytes.as_ref())
            .is_none_or(|prev| prev != &icon);
        icons.insert(
            key,
            CachedRemoteIcon {
                bytes: Some(icon),
                cached_at: Some(SystemTime::now()),
                force_reload: false,
            },
        );
        changed
    }

    /// Content that doesn't ship an icon gets the icon of the project it came from, once it has
    /// been downloaded
    pub fn with_remote_icon(&self, summary: Arc<ContentSummary>, source: &ContentSource) -> Arc<ContentSummary> {
        if summary.png_icon.is_some() || ContentSummary::is_unknown(&summary) {
            return summary;
        }
        let Some(icon) = remote_icon_key(source).and_then(|key| self.remote_icon(&key)) else {
            return summary;
        };
        Arc::new(ContentSummary {
            png_icon: Some(icon),
            ..(*summary).clone()
        })
    }

    pub fn set_cached_curseforge_info(&self, file_id: u32, info: CachedCurseforgeFileInfo) {
        self.cached_curseforge_info.write().insert(file_id, info);
        self.curseforge_info_dirty.store(true, Ordering::Release);

        if let Some(parents) = self.parents_by_missing_curseforge_id.write().remove(&file_id) {
            // Remove cached summary of parent, so it can be recalculated next time it is requested
            let mut by_hash = self.by_hash.write();
            for parent in parents {
                by_hash.remove(&parent);
            }
        }
    }

    pub fn get_path(self: &Arc<Self>, path: &Path) -> Arc<ContentSummary> {
        let Ok(mut file) = std::fs::File::open(path) else {
            return UNKNOWN_CONTENT_SUMMARY.clone();
        };
        let metadata = file.metadata().ok();
        self.get_file(&mut file, metadata, path.extension())
    }

    /// What a file in the content library is. It's named after its hash, so there's no need to read
    /// all of it to work that out.
    pub fn get_library_file(self: &Arc<Self>, hash: [u8; 20], path: &Path) -> Arc<ContentSummary> {
        if let Some(summary) = self.by_hash.read().get(&hash) {
            return summary.clone();
        }
        let Ok(file) = std::fs::File::open(path) else {
            return UNKNOWN_CONTENT_SUMMARY.clone();
        };
        let filesize = file.metadata().ok().map(|metadata| metadata.len());
        let summary = self.load_mod_summary(hash, filesize, &file, path.extension(), true);
        // A file that can't be read may be damaged, which says nothing about what has this hash
        if !ContentSummary::is_unknown(&summary) {
            self.put(hash, summary.clone());
        }
        summary
    }

    pub fn get_file(
        self: &Arc<Self>,
        file: &mut std::fs::File,
        metadata: Option<std::fs::Metadata>,
        extension: Option<&OsStr>,
    ) -> Arc<ContentSummary> {
        let mut hasher = Sha1::new();
        let _ = std::io::copy(file, &mut hasher).ok().unwrap();
        let actual_hash: [u8; 20] = hasher.finalize().into();

        if let Some(summary) = self.by_hash.read().get(&actual_hash) {
            return summary.clone();
        }

        let filesize = metadata.as_ref().map(std::fs::Metadata::len);
        let summary = self.load_mod_summary(actual_hash, filesize, file, extension, true);

        self.put(actual_hash, summary.clone());

        summary
    }

    pub fn get_cached_by_sha1(self: &Arc<Self>, sha1: &str) -> Option<Arc<ContentSummary>> {
        let mut hash = [0u8; 20];
        hex::decode_to_slice(sha1, &mut hash).ok()?;
        self.by_hash.read().get(&hash).cloned()
    }

    pub fn get_bytes(self: &Arc<Self>, bytes: &[u8], extension: Option<&OsStr>) -> Arc<ContentSummary> {
        let mut hasher = Sha1::new();
        hasher.write_all(bytes).ok().unwrap();
        let actual_hash: [u8; 20] = hasher.finalize().into();

        if let Some(summary) = self.by_hash.read().get(&actual_hash) {
            return summary.clone();
        }

        let summary = self.load_mod_summary(actual_hash, Some(bytes.len() as u64), &bytes, extension, true);

        self.put(actual_hash, summary.clone());

        summary
    }

    /// Forgets what is known about files that were deleted from the content library, along with the
    /// modpacks that bring them, so that a modpack downloads them again when it needs them.
    pub fn forget(&self, deleted: &FxHashSet<[u8; 20]>) {
        if deleted.is_empty() {
            return;
        }
        self.by_hash.write().retain(|hash, summary| {
            !deleted.contains(hash)
                && match &summary.extra {
                    ContentType::ModrinthModpack { files, .. } | ContentType::CurseforgeModpack { files, .. } => {
                        !files.iter().any(|file| deleted.contains(&file.hash))
                    },
                    _ => true,
                }
        });
    }

    /// Deletes the project icons that were downloaded, which happens again once they're shown.
    /// Returns how many bytes that freed.
    pub fn delete_remote_icons(&self) -> u64 {
        let freed = crate::storage::delete_contents(&self.remote_icons_dir);
        self.remote_icons.write().clear();
        self.remote_icon_attempts.lock().clear();
        freed
    }

    fn put(self: &Arc<Self>, hash: [u8; 20], summary: Arc<ContentSummary>) {
        self.by_hash.write().insert(hash, summary.clone());

        if let Some(parents) = self.parents_by_missing_child.write().remove(&hash) {
            // Remove cached summary of parent, so it can be recalculated next time it is requested
            let mut by_hash = self.by_hash.write();
            for parent in parents {
                by_hash.remove(&parent);
            }
        }
    }

    fn load_mod_summary<R: rc_zip_sync::ReadZip>(
        self: &Arc<Self>,
        hash: [u8; 20],
        filesize: Option<u64>,
        file: &R,
        extension: Option<&OsStr>,
        allow_children: bool,
    ) -> Arc<ContentSummary> {
        // The file's source can still be resolved by hash even if its metadata is unreadable.
        let unknown = || {
            Arc::new(ContentSummary {
                hash,
                filesize,
                ..(**UNKNOWN_CONTENT_SUMMARY).clone()
            })
        };
        let Ok(archive) = file.read_zip() else {
            return unknown();
        };

        let can_be_zip = extension.is_none() || extension == Some(OsStr::new("zip"));
        let mut candidates = Vec::new();
        let mut has_shaders_folder = false;

        for entry in archive.entries() {
            if entry.kind() != rc_zip_sync::rc_zip::EntryKind::File {
                continue;
            }

            let Some(zip_metadata_file) = ZipMetadataFile::by_path(&entry.name) else {
                if can_be_zip && entry.name.starts_with("shaders/") {
                    has_shaders_folder = true;
                }
                continue;
            };

            if !allow_children && zip_metadata_file.contains_children() {
                continue;
            }

            candidates.push((zip_metadata_file, entry));
        }

        candidates.sort_by(|a, b| {
            let prio_a = a.0.priority(extension);
            let prio_b = b.0.priority(extension);
            if prio_a != prio_b {
                return prio_a.cmp(&prio_b).reverse();
            }

            a.1.uncompressed_size.cmp(&b.1.uncompressed_size).reverse()
        });

        for (zip_metadata_file, file) in candidates {
            let summary = match zip_metadata_file {
                ZipMetadataFile::McModInfo => self.load_legacy_forge_mod(hash, filesize, &archive, file),
                ZipMetadataFile::FabricModJson => self.load_fabric_mod(hash, filesize, &archive, file),
                ZipMetadataFile::ModsToml => self.load_forge_mod(hash, filesize, &archive, file, ContentType::Forge),
                ZipMetadataFile::NeoforgeModsToml => {
                    self.load_forge_mod(hash, filesize, &archive, file, ContentType::NeoForge)
                },
                ZipMetadataFile::JarJar => self.load_jarjar(hash, filesize, &archive, file),
                ZipMetadataFile::JavaManifest => self.load_from_java_manifest(hash, filesize, &archive, file),
                ZipMetadataFile::PackMcmeta => self.load_from_pack_mcmeta(hash, filesize, &archive, file),
                ZipMetadataFile::ModrinthIndexJson => self.load_modrinth_modpack(hash, filesize, &archive, file),
                ZipMetadataFile::ManifestJson => self.load_curseforge_modpack(hash, filesize, &archive, file),
                ZipMetadataFile::PaperPluginYml => {
                    self.load_bukkit_plugin(hash, filesize, &archive, file, ContentType::PaperPlugin)
                },
                ZipMetadataFile::PluginYml => {
                    self.load_bukkit_plugin(hash, filesize, &archive, file, ContentType::BukkitPlugin)
                },
            };

            if let Some(summary) = summary {
                return summary;
            }
        }

        if has_shaders_folder {
            return Arc::new(ContentSummary {
                id: None,
                hash,
                filesize,
                name: None,
                authors: "".into(),
                version_str: "".into(),
                rich_description: None,
                png_icon: None,
                extra: ContentType::ShaderPack,
            });
        }

        unknown()
    }

    fn load_fabric_mod<R: rc_zip_sync::HasCursor>(
        self: &Arc<Self>,
        hash: [u8; 20],
        filesize: Option<u64>,
        archive: &rc_zip_sync::ArchiveHandle<R>,
        file: EntryHandle<'_, R>,
    ) -> Option<Arc<ContentSummary>> {
        let mut bytes = file.bytes().ok()?;

        // Some mods violate the JSON spec by using raw newline characters inside strings (e.g. BetterGrassify)
        for byte in bytes.iter_mut() {
            if *byte == '\n' as u8 {
                *byte = ' ' as u8;
            }
        }

        let fabric_mod_json: FabricModJson = serde_json::from_slice(&bytes)
            .inspect_err(|e| {
                log::error!("Error parsing fabric.mod.json: {e}");
            })
            .ok()?;

        drop(file);

        let name = fabric_mod_json.name.unwrap_or_else(|| Arc::clone(&fabric_mod_json.id));

        let icon = match fabric_mod_json.icon {
            Some(icon) => match icon {
                Icon::Single(icon) => Some(icon),
                Icon::Sizes(hash_map) => {
                    const DESIRED_SIZE: usize = 64;
                    hash_map.iter()
                        .filter_map(|(key, value)| Some((key.parse::<usize>().ok()?, value)))
                        .min_by_key(|size| size.0.abs_diff(DESIRED_SIZE))
                        .map(|e| Arc::clone(e.1))
                },
            },
            None => None,
        };

        let mut png_icon: Option<UniqueBytes> = None;
        if let Some(icon) = icon
            && let Some(icon_file) = archive.by_name(&icon)
        {
            png_icon = load_icon(icon_file);
        }

        let authors = if let Some(authors) = fabric_mod_json.authors
            && let Some(authors) = create_authors_string(&authors)
        {
            authors.into()
        } else {
            "".into()
        };

        Some(Arc::new(ContentSummary {
            id: Some(fabric_mod_json.id),
            hash,
            filesize,
            name: Some(name),
            authors,
            version_str: create_version_string(&fabric_mod_json.version),
            rich_description: None,
            png_icon,
            extra: ContentType::Fabric,
        }))
    }

    fn load_forge_mod<R: rc_zip_sync::HasCursor>(
        self: &Arc<Self>,
        hash: [u8; 20],
        filesize: Option<u64>,
        archive: &rc_zip_sync::ArchiveHandle<R>,
        file: EntryHandle<'_, R>,
        extra: ContentType,
    ) -> Option<Arc<ContentSummary>> {
        let bytes = file.bytes().ok()?;

        let mods_toml: ModsToml = toml::from_slice(&bytes)
            .inspect_err(|e| {
                log::error!("Error parsing mods.toml/neoforge.mods.toml: {e}");
            })
            .ok()?;

        let Some(first) = mods_toml.mods.first() else {
            return None;
        };

        drop(file);

        let name = first.display_name.clone().unwrap_or_else(|| Arc::clone(&first.mod_id));

        let mut png_icon: Option<UniqueBytes> = None;
        if let Some(icon) = &first.logo_file
            && let Some(icon_file) = archive.by_name(&icon)
        {
            png_icon = load_icon(icon_file);
        }

        let authors = if let Some(authors) = create_authors_string(&first.authors) {
            authors.into()
        } else {
            "".into()
        };

        let mut version = format!("v{}", first.version.as_deref().unwrap_or("1"));
        if version.contains("${file.jarVersion}") {
            if let Some(manifest) = archive.by_name("META-INF/MANIFEST.MF") {
                if let Ok(manifest_bytes) = manifest.bytes() {
                    if let Ok(manifest_str) = str::from_utf8(&manifest_bytes) {
                        let manifest_map = crate::java_manifest::parse_java_manifest(manifest_str);
                        if let Some(impl_version) = manifest_map.get("Implementation-Version") {
                            version = version.replace("${file.jarVersion}", impl_version);
                        }
                    }
                }
            }
        }

        Some(Arc::new(ContentSummary {
            id: Some(first.mod_id.clone()),
            hash,
            filesize,
            name: Some(name),
            authors,
            version_str: version.into(),
            rich_description: None,
            png_icon,
            extra,
        }))
    }

    fn load_legacy_forge_mod<R: rc_zip_sync::HasCursor>(
        self: &Arc<Self>,
        hash: [u8; 20],
        filesize: Option<u64>,
        archive: &rc_zip_sync::ArchiveHandle<R>,
        file: EntryHandle<'_, R>,
    ) -> Option<Arc<ContentSummary>> {
        let bytes = file.bytes().ok()?;

        let mc_mod_info: McModInfo = serde_json::from_slice(&bytes)
            .inspect_err(|e| {
                log::error!("Error parsing mcmod.info: {e}");
            })
            .ok()?;

        let Some(first) = mc_mod_info.0.first() else {
            return None;
        };

        drop(file);

        let mut png_icon: Option<UniqueBytes> = None;
        if let Some(icon) = &first.logo_file
            && let Some(icon_file) = archive.by_name(&icon)
        {
            png_icon = load_icon(icon_file);
        }

        let authors = if let Some(authors) = &first.author_list {
            create_authors_string(authors.as_slice()).unwrap_or_default()
        } else {
            "".into()
        };

        let mut version = format!("v{}", first.version.as_deref().unwrap_or("1"));
        if version.contains("${file.jarVersion}") {
            if let Some(manifest) = archive.by_name("META-INF/MANIFEST.MF") {
                if let Ok(manifest_bytes) = manifest.bytes() {
                    if let Ok(manifest_str) = str::from_utf8(&manifest_bytes) {
                        let manifest_map = crate::java_manifest::parse_java_manifest(manifest_str);
                        if let Some(impl_version) = manifest_map.get("Implementation-Version") {
                            version = version.replace("${file.jarVersion}", impl_version);
                        }
                    }
                }
            }
        }

        Some(Arc::new(ContentSummary {
            id: Some(first.modid.clone()),
            hash,
            filesize,
            name: Some(first.name.clone()),
            authors: authors.into(),
            version_str: version.into(),
            rich_description: None,
            png_icon,
            extra: ContentType::LegacyForge,
        }))
    }

    fn load_modrinth_modpack<R: rc_zip_sync::HasCursor>(
        self: &Arc<Self>,
        hash: [u8; 20],
        filesize: Option<u64>,
        archive: &rc_zip_sync::ArchiveHandle<R>,
        file: EntryHandle<'_, R>,
    ) -> Option<Arc<ContentSummary>> {
        let modrinth_index_json: ModrinthIndexJson = serde_json::from_slice(&file.bytes().ok()?)
            .inspect_err(|e| {
                log::error!("Error parsing modrinth.index.json: {e}");
            })
            .ok()?;

        let mut overrides: IndexMap<SafePath, Arc<[u8]>> = IndexMap::new();

        for entry in archive.entries() {
            if entry.kind() != rc_zip_sync::rc_zip::EntryKind::File {
                continue;
            }
            let Some(path) = SafePath::new(&entry.name) else {
                continue;
            };

            let (prioritize, path) = if let Some(path) = path.with_striped_prefix("overrides") {
                (false, path)
            } else if let Some(path) = path.with_striped_prefix("client-overrides") {
                (true, path)
            } else {
                continue;
            };

            if !prioritize && overrides.contains_key(&path) {
                continue;
            }

            let Ok(data) = entry.bytes() else {
                continue;
            };
            overrides.insert(path, data.into());
        }

        let mut modpack_files = Vec::new();
        for (mut path, bytes) in overrides {
            let default_disabled = if let Some(stripped) = path.with_stripped_extension("disabled") {
                path = stripped;
                true
            } else {
                false
            };

            let (hash, summary) = self.load_child_content_summary_from_bytes(&bytes, path.extension().map(OsStr::new));

            modpack_files.push(ModpackFile {
                source: ModpackFileSource::Builtin { bytes },
                path: ModpackFilePath::Path(path),
                hash,
                default_disabled,
                summary: Some(summary),
                disabled_third_party_downloads: false,
                project_id: None,
            });
        }

        let summaries = modrinth_index_json.files.par_iter().flat_map(|download| {
            if let Some(env) = download.env {
                if env.client == ModrinthSideRequirement::Unsupported {
                    return None;
                }
            }

            let Some(mut path) = SafePath::new(&download.path) else {
                log::warn!("Skipping file because of invalid path: {}", download.path);
                return None;
            };

            let Some(first_download) = download.downloads.first() else {
                log::warn!("Skipping file {} because it has no downloads", download.path);
                return None;
            };

            let mut file_hash = [0u8; 20];
            let Ok(_) = hex::decode_to_slice(&*download.hashes.sha1, &mut file_hash) else {
                log::warn!("Skipping file {} because of invalid sha1 hash: {}", download.path, download.hashes.sha1);
                return None;
            };

            let default_disabled = if let Some(stripped) = path.with_stripped_extension("disabled") {
                path = stripped;
                true
            } else {
                false
            };

            let summary = if let Some(cached) = self.by_hash.read().get(&file_hash).cloned() {
                Some(cached)
            } else {
                let content_path =
                    crate::fs::create_content_library_path(&self.content_library_dir, file_hash, path.extension());

                if let Ok(mut file) = std::fs::File::open(&content_path) {
                    let filesize = file.metadata().ok().as_ref().map(std::fs::Metadata::len);
                    let summary =
                        self.load_mod_summary(file_hash, filesize, &mut file, content_path.extension(), false);
                    self.put(file_hash, summary.clone());
                    Some(summary)
                } else {
                    self.parents_by_missing_child.write().entry(file_hash).or_default().insert(hash);
                    None
                }
            };

            let project_id = first_download
                .strip_prefix("https://cdn.modrinth.com/data/")
                .and_then(|p| p.split('/').next())
                .filter(|s| !s.is_empty())
                .map(Arc::from);

            Some(ModpackFile {
                source: ModpackFileSource::DownloadUrl {
                    url: first_download.clone(),
                    size: download.file_size,
                },
                path: ModpackFilePath::Path(path),
                hash: file_hash,
                summary,
                default_disabled,
                disabled_third_party_downloads: false,
                project_id,
            })
        });

        modpack_files.par_extend(summaries);

        let mut png_icon = None;
        if let Some(icon) = archive.by_name("icon.png") {
            png_icon = load_icon(icon);
        }

        let authors = if let Some(authors) = modrinth_index_json.authors
            && let Some(authors) = create_authors_string(&authors)
        {
            authors.into()
        } else if let Some(author) = modrinth_index_json.author {
            format!("By {}", author.name()).into()
        } else {
            "".into()
        };

        Some(Arc::new(ContentSummary {
            id: None,
            hash,
            filesize,
            name: Some(modrinth_index_json.name),
            authors,
            version_str: create_version_string(&modrinth_index_json.version_id),
            rich_description: None,
            png_icon,
            extra: ContentType::ModrinthModpack {
                files: modpack_files.into(),
                dependencies: modrinth_index_json.dependencies,
            },
        }))
    }

    fn load_child_content_summary_from_bytes(
        self: &Arc<Self>,
        bytes: &[u8],
        extension: Option<&OsStr>,
    ) -> ([u8; 20], Arc<ContentSummary>) {
        let mut hasher = Sha1::new();
        hasher.update(&*bytes);
        let hash = hasher.finalize();
        let hash: [u8; 20] = hash.into();

        if let Some(cached) = self.by_hash.read().get(&hash).cloned() {
            return (hash, cached);
        }

        let summary = self.load_mod_summary(hash, Some(bytes.len() as u64), &bytes, extension, false);
        self.put(hash, summary.clone());
        return (hash, summary);
    }

    fn load_curseforge_modpack<R: rc_zip_sync::HasCursor>(
        self: &Arc<Self>,
        hash: [u8; 20],
        filesize: Option<u64>,
        archive: &rc_zip_sync::ArchiveHandle<R>,
        file: EntryHandle<'_, R>,
    ) -> Option<Arc<ContentSummary>> {
        let manifest_json: CurseforgeModpackManifestJson = serde_json::from_slice(&file.bytes().ok()?)
            .inspect_err(|e| {
                log::error!("Error parsing manifest.json: {e}");
            })
            .ok()?;

        let mut overrides: IndexMap<SafePath, Arc<[u8]>> = IndexMap::new();

        let overrides_prefix = manifest_json.overrides.as_deref().unwrap_or("overrides");

        for entry in archive.entries() {
            if entry.kind() != rc_zip_sync::rc_zip::EntryKind::File {
                continue;
            }
            let Some(path) = SafePath::new(&entry.name) else {
                continue;
            };

            let Some(path) = path.with_striped_prefix(overrides_prefix) else {
                continue;
            };

            let Ok(data) = entry.bytes() else {
                continue;
            };
            overrides.insert(path, data.into());
        }

        let mut modpack_files = Vec::new();
        for (mut path, bytes) in overrides {
            let default_disabled = if let Some(stripped) = path.with_stripped_extension("disabled") {
                path = stripped;
                true
            } else {
                false
            };

            let (hash, summary) = self.load_child_content_summary_from_bytes(&bytes, path.extension().map(OsStr::new));

            modpack_files.push(ModpackFile {
                source: ModpackFileSource::Builtin { bytes },
                path: ModpackFilePath::Path(path),
                hash,
                default_disabled,
                summary: Some(summary),
                disabled_third_party_downloads: false,
                project_id: None,
            });
        }

        let mut unknown_files = Vec::new();
        let mut known_files = Vec::new();

        for file in manifest_json.files.iter() {
            if let Some(cached_info) = self.cached_curseforge_info.read().get(&file.file_id).cloned() {
                known_files.push((file, cached_info));
            } else {
                unknown_files.push(file.clone());
                self.parents_by_missing_curseforge_id
                    .write()
                    .entry(file.file_id)
                    .or_default()
                    .insert(hash);
            }
        }

        let summaries = known_files.par_iter().flat_map(|(curseforge_file, cached_info)| {
            let Some(mut filename) = SafePath::new(&cached_info.filename) else {
                log::warn!("Skipping file because of invalid filename: {}", cached_info.filename);
                return None;
            };

            let default_disabled = if let Some(stripped) = filename.with_stripped_extension("disabled") {
                filename = stripped;
                true
            } else {
                false
            };

            let summary = if let Some(cached) = self.by_hash.read().get(&cached_info.hash).cloned() {
                Some(cached)
            } else {
                let content_path = crate::fs::create_content_library_path(
                    &self.content_library_dir,
                    cached_info.hash,
                    filename.extension(),
                );

                if let Ok(mut file) = std::fs::File::open(&content_path) {
                    let filesize = file.metadata().ok().as_ref().map(std::fs::Metadata::len);
                    let summary =
                        self.load_mod_summary(cached_info.hash, filesize, &mut file, content_path.extension(), false);
                    self.put(cached_info.hash, summary.clone());
                    Some(summary)
                } else {
                    self.parents_by_missing_child.write().entry(cached_info.hash).or_default().insert(hash);
                    None
                }
            };

            Some(ModpackFile {
                source: ModpackFileSource::DownloadCurseforge {
                    file_id: curseforge_file.file_id,
                },
                path: ModpackFilePath::Filename(filename),
                hash: cached_info.hash,
                summary,
                default_disabled,
                disabled_third_party_downloads: cached_info.disabled_third_party_downloads,
                project_id: Some(curseforge_file.project_id.to_string().into()),
            })
        });

        modpack_files.par_extend(summaries);

        let mut png_icon = None;
        if let Some(icon) = archive.by_name("icon.png") {
            png_icon = load_icon(icon);
        }

        let authors = if let Some(author) = manifest_json.author {
            format!("By {}", author).into()
        } else {
            "".into()
        };

        Some(Arc::new(ContentSummary {
            id: None,
            hash,
            filesize,
            name: manifest_json.name,
            authors,
            version_str: create_version_string(&manifest_json.version),
            rich_description: None,
            png_icon,
            extra: ContentType::CurseforgeModpack {
                unknown_files: unknown_files.into(),
                files: modpack_files.into(),
                minecraft: manifest_json.minecraft,
            },
        }))
    }

    fn load_jarjar<R: rc_zip_sync::HasCursor>(
        self: &Arc<Self>,
        hash: [u8; 20],
        _filesize: Option<u64>,
        archive: &rc_zip_sync::ArchiveHandle<R>,
        file: EntryHandle<'_, R>,
    ) -> Option<Arc<ContentSummary>> {
        let bytes = file.bytes().ok()?;

        let metadata_json: JarJarMetadata = serde_json::from_slice(&bytes)
            .inspect_err(|e| {
                log::error!("Error parsing jarjar/metadata.json: {e}");
            })
            .ok()?;

        drop(file);

        for child in &metadata_json.jars {
            let Some(entry) = archive.by_name(&child.path) else {
                continue;
            };
            let Ok(child_bytes) = entry.bytes() else {
                continue;
            };

            let extension = child.path.rsplit_once('.').map(|(_, last)| OsStr::new(last));
            let summary = self.load_mod_summary(hash, Some(child_bytes.len() as u64), &child_bytes, extension, true);

            if !ContentSummary::is_unknown(&summary) {
                return Some(summary);
            }
        }

        None
    }

    /// Reads a plugin's `plugin.yml` or `paper-plugin.yml`. Neither format has an icon field, so the
    /// conventional icon file names are checked instead; most plugins have none, in which case the
    /// content list falls back to the icon of the Modrinth or CurseForge project it came from.
    fn load_bukkit_plugin<R: rc_zip_sync::HasCursor>(
        self: &Arc<Self>,
        hash: [u8; 20],
        filesize: Option<u64>,
        archive: &rc_zip_sync::ArchiveHandle<R>,
        file: EntryHandle<'_, R>,
        content_type: ContentType,
    ) -> Option<Arc<ContentSummary>> {
        let bytes = file.bytes().ok()?;
        let descriptor = schema::bukkit_plugin::parse_bukkit_plugin_descriptor(&String::from_utf8_lossy(&bytes))?;
        drop(file);

        let name: Arc<str> = descriptor.name.as_deref()?.into();

        let png_icon = schema::bukkit_plugin::PLUGIN_ICON_NAMES
            .iter()
            .find_map(|icon| archive.by_name(icon).and_then(load_icon));

        Some(Arc::new(ContentSummary {
            id: Some(name.clone()),
            hash,
            filesize,
            name: Some(name),
            authors: descriptor.authors_string().unwrap_or_default().into(),
            version_str: descriptor.version.as_deref().map(create_version_string).unwrap_or_default(),
            rich_description: None,
            png_icon,
            extra: content_type,
        }))
    }

    fn load_from_java_manifest<R: rc_zip_sync::HasCursor>(
        self: &Arc<Self>,
        hash: [u8; 20],
        filesize: Option<u64>,
        _archive: &rc_zip_sync::ArchiveHandle<R>,
        file: EntryHandle<'_, R>,
    ) -> Option<Arc<ContentSummary>> {
        let bytes = file.bytes().ok()?;

        let manifest_str = str::from_utf8(&bytes).ok()?;

        let manifest_map = crate::java_manifest::parse_java_manifest(manifest_str);

        let name: Arc<str> = if let Some(module_name) = manifest_map.get("Automatic-Module-Name") {
            module_name.as_str().into()
        } else if let Some(impl_title) = manifest_map.get("Implementation-Title") {
            impl_title.as_str().into()
        } else if let Some(spec_title) = manifest_map.get("Specification-Title") {
            spec_title.as_str().into()
        } else if let Some(bundle_name) = manifest_map.get("Bundle-Name") {
            bundle_name.as_str().into()
        } else if let Some(symbolic_name) = manifest_map.get("Bundle-SymbolicName") {
            // May carry directives after a semicolon, e.g. `com.example.lib;singleton:=true`
            symbolic_name.split(';').next().unwrap_or(symbolic_name).trim().into()
        } else {
            return None;
        };

        let author: Option<Arc<str>> = if let Some(impl_author) = manifest_map.get("Implementation-Vendor") {
            Some(impl_author.as_str().into())
        } else if let Some(spec_author) = manifest_map.get("Specification-Vendor") {
            Some(spec_author.as_str().into())
        } else {
            None
        };

        let version: Option<Arc<str>> = if let Some(impl_version) = manifest_map.get("Implementation-Version") {
            Some(Arc::from(format!("v{impl_version}")))
        } else if let Some(spec_version) = manifest_map.get("Specification-Version") {
            Some(Arc::from(format!("v{spec_version}")))
        } else if let Some(bundle_version) = manifest_map.get("Bundle-Version") {
            Some(Arc::from(format!("v{bundle_version}")))
        } else {
            None
        };

        Some(Arc::new(ContentSummary {
            id: None,
            hash,
            filesize,
            name: Some(name.clone()),
            authors: author.unwrap_or_default(),
            version_str: version.unwrap_or_default(),
            rich_description: None,
            png_icon: None,
            extra: ContentType::JavaModule,
        }))
    }

    fn load_from_pack_mcmeta<R: rc_zip_sync::HasCursor>(
        self: &Arc<Self>,
        hash: [u8; 20],
        filesize: Option<u64>,
        archive: &rc_zip_sync::ArchiveHandle<R>,
        file: EntryHandle<'_, R>,
    ) -> Option<Arc<ContentSummary>> {
        let bytes = file.bytes().ok()?;

        let pack_mcmeta: PackMcmeta = serde_json::from_slice(&bytes)
            .inspect_err(|e| {
                log::error!("Error parsing pack.mcmeta: {e}");
            })
            .ok()?;

        drop(file);

        let mut png_icon = None;
        if let Some(icon) = archive.by_name("pack.png") {
            png_icon = load_icon(icon);
        }

        // Resource packs and datapacks share pack.mcmeta; what tells them apart is whether the
        // pack carries assets for the client or data for the world
        let mut has_assets = false;
        let mut has_data = false;
        for entry in archive.entries() {
            has_assets |= entry.name.starts_with("assets/");
            has_data |= entry.name.starts_with("data/");
        }

        Some(Arc::new(ContentSummary {
            id: None,
            hash,
            filesize,
            name: None,
            authors: "".into(),
            version_str: "".into(),
            rich_description: Some(Arc::new(pack_mcmeta.pack.description)),
            png_icon,
            extra: pack_type(has_assets, has_data),
        }))
    }

    // Used for resourcepack and datapack folders
    pub fn create_resource_pack(
        pack_mcmeta_bytes: &[u8],
        pack_png_bytes: Option<&[u8]>,
        has_assets: bool,
        has_data: bool,
    ) -> Option<Arc<ContentSummary>> {
        let pack_mcmeta: PackMcmeta = serde_json::from_slice(&pack_mcmeta_bytes)
            .inspect_err(|e| {
                log::error!("Error parsing pack.mcmeta: {e}");
            })
            .ok()?;

        let png_icon = pack_png_bytes.map(load_icon_bytes).flatten();

        Some(Arc::new(ContentSummary {
            id: None,
            hash: [0; 20],
            filesize: None,
            name: None,
            authors: "".into(),
            version_str: "".into(),
            rich_description: Some(Arc::new(pack_mcmeta.pack.description)),
            png_icon,
            extra: pack_type(has_assets, has_data),
        }))
    }
}

/// A pack with only world data is a datapack. One carrying assets, with or without data, is
/// treated as the resource pack it also is.
fn pack_type(has_assets: bool, has_data: bool) -> ContentType {
    if has_data && !has_assets {
        ContentType::Datapack
    } else {
        ContentType::ResourcePack
    }
}

/// Names the cached icon of the project a piece of content was installed from. Project ids are
/// alphanumeric on both sites, which keeps the key safe to use as a filename.
pub fn remote_icon_key(source: &ContentSource) -> Option<Arc<str>> {
    match source {
        ContentSource::ModrinthProject { project_id } if project_id.chars().all(|c| c.is_ascii_alphanumeric()) => {
            Some(format!("modrinth-{project_id}").into())
        },
        ContentSource::CurseforgeProject { project_id } => Some(format!("curseforge-{project_id}").into()),
        _ => None,
    }
}

fn load_icon<R: rc_zip_sync::HasCursor>(icon_file: rc_zip_sync::EntryHandle<R>) -> Option<UniqueBytes> {
    let Ok(icon_bytes) = icon_file.bytes() else {
        return None;
    };

    load_icon_bytes(&icon_bytes)
}

fn load_icon_bytes(icon_bytes: &[u8]) -> Option<UniqueBytes> {
    load_icon_bytes_inner(icon_bytes, false)
}

/// Like [`load_icon_bytes`], but always re-encodes, since project icons are often WebP or JPEG
/// and the frontend only decodes PNG
fn load_icon_bytes_as_png(icon_bytes: &[u8]) -> Option<UniqueBytes> {
    load_icon_bytes_inner(icon_bytes, true)
}

fn load_icon_bytes_inner(icon_bytes: &[u8], force_png: bool) -> Option<UniqueBytes> {
    let Ok(mut image) = image::load_from_memory(&icon_bytes) else {
        return None;
    };
    let mut changed = force_png;

    if let Some(cropped) = crop_to_content(&image) {
        image = cropped;
        changed = true;
    }

    let width = image.width();
    let height = image.height();
    if width != 64 || height != 64 {
        let filter = if width > 64 || height > 64 {
            FilterType::Lanczos3
        } else {
            FilterType::Nearest
        };
        image = image.resize(64, 64, filter);
        changed = true;
    }

    if !changed {
        return Some(icon_bytes.into());
    }

    let mut modified_bytes = Vec::new();
    let mut cursor = Cursor::new(&mut modified_bytes);
    let encoder = image::codecs::png::PngEncoder::new_with_quality(
        &mut cursor,
        image::codecs::png::CompressionType::Best,
        Default::default(),
    );
    if image.write_with_encoder(encoder).is_err() {
        return None;
    }
    return Some(modified_bytes.into());
}

fn crop_to_content(image: &DynamicImage) -> Option<DynamicImage> {
    let width = image.width();
    let height = image.height();
    let mut min_x = 0;
    let mut max_x = width;
    let mut min_y = 0;
    let mut max_y = height;

    'crop_min_x: loop {
        if min_x >= max_x {
            return None;
        }
        for y in min_y..max_y {
            if image.get_pixel(min_x, y).0[3] != 0 {
                break 'crop_min_x;
            }
        }
        min_x += 1;
    }
    'crop_max_x: loop {
        if max_x <= min_x {
            return None;
        }
        for y in min_y..max_y {
            if image.get_pixel(max_x - 1, y).0[3] != 0 {
                break 'crop_max_x;
            }
        }
        max_x -= 1;
    }
    'crop_min_y: loop {
        if min_y >= max_y {
            return None;
        }
        for x in min_x..max_x {
            if image.get_pixel(x, min_y).0[3] != 0 {
                break 'crop_min_y;
            }
        }
        min_y += 1;
    }
    'crop_max_y: loop {
        if max_y <= min_y {
            return None;
        }
        for x in min_x..max_x {
            if image.get_pixel(x, max_y - 1).0[3] != 0 {
                break 'crop_max_y;
            }
        }
        max_y -= 1;
    }

    if min_x != 0 || max_x != width || min_y != 0 || max_y != height {
        Some(image.crop_imm(min_x, min_y, max_x - min_x, max_y - min_y))
    } else {
        None
    }
}

fn create_authors_string(authors: &[Person]) -> Option<String> {
    if !authors.is_empty() {
        let mut authors_string = "By ".to_owned();
        let mut first = true;
        for author in authors {
            if first {
                first = false;
            } else {
                authors_string.push_str(", ");
            }
            authors_string.push_str(author.name());
        }
        Some(authors_string.into())
    } else {
        None
    }
}

#[derive(Debug)]
pub struct ContentSources {
    by_first_byte: Box<[Vec<([u8; 19], ContentSource)>; 256]>,
    dirty: [u32; 8],
}

impl Default for ContentSources {
    fn default() -> Self {
        Self {
            by_first_byte: Box::new([const { Vec::new() }; 256]),
            dirty: [0; 8],
        }
    }
}

impl ContentSources {
    pub fn get(&self, hash: &[u8; 20]) -> ContentSource {
        self.inner_get(hash).unwrap_or(ContentSource::Manual)
    }

    fn inner_get(&self, hash: &[u8; 20]) -> Option<ContentSource> {
        let first_byte = hash[0];
        let values = &self.by_first_byte.get(first_byte as usize)?;
        let index = values.binary_search_by_key(&&hash[1..], |v| &v.0).ok()?;
        Some(values[index].1.clone())
    }

    pub fn set(&mut self, hash: &[u8; 20], value: ContentSource) {
        // Don't replace actual source with manual source
        if value == ContentSource::Manual {
            return;
        }

        let first_byte = hash[0];
        let values = &mut self.by_first_byte[first_byte as usize];
        match values.binary_search_by_key(&&hash[1..], |v| &v.0) {
            Ok(existing) => {
                let old_source = &mut values[existing].1;
                let skip = match old_source {
                    ContentSource::ModrinthProject { project_id: _ } => {
                        old_source == &value || value == ContentSource::ModrinthUnknown
                    },
                    _ => old_source == &value,
                };
                if !skip {
                    values[existing].1 = value;
                    self.dirty[(first_byte >> 5) as usize] |= 1 << (first_byte & 0b11111);
                }
            },
            Err(new) => {
                values.insert(new, (hash[1..].try_into().unwrap(), value));
                self.dirty[(first_byte >> 5) as usize] |= 1 << (first_byte & 0b11111);
            },
        }
    }

    pub fn write_all_to_file(&self, dir: &Path) {
        _ = std::fs::create_dir_all(dir);

        for (first_byte, values) in self.by_first_byte.iter().enumerate() {
            if !values.is_empty() {
                let path = dir.join(hex::encode(&[first_byte as u8]));

                let mut data = Vec::new();
                for (key, source) in values {
                    Self::write(&mut data, key, source);
                }
                _ = crate::fs::write_safe(&path, &data);
            }
        }
    }

    pub fn write_dirty_to_folder(&mut self, dir: &Path) {
        let dirty = std::mem::take(&mut self.dirty);
        for (int_index, mut int) in dirty.into_iter().enumerate() {
            while int != 0 {
                let index = int.trailing_zeros();
                debug_assert!(index as usize + int_index as usize * 32 <= u8::MAX as usize);
                self.write_to_file(index as u8 + int_index as u8 * 32, dir);
                int &= !(1 << index);
            }
        }
    }

    pub fn write_to_file(&self, first_byte: u8, dir: &Path) {
        let path = dir.join(hex::encode(&[first_byte]));

        let mut data = Vec::new();
        let values = &self.by_first_byte[first_byte as usize];
        for (key, source) in values {
            Self::write(&mut data, key, source);
        }

        _ = crate::fs::write_safe(&path, &data);
    }

    fn write(data: &mut Vec<u8>, key: &[u8], source: &ContentSource) {
        data.extend_from_slice(key);
        match source {
            ContentSource::Manual => {
                data.push(0_u8);
                data.push(0_u8);
            },
            ContentSource::ModrinthUnknown => {
                data.push(1_u8);
                data.push(0_u8);
            },
            ContentSource::ModrinthProject { project_id } => {
                data.push(2_u8);
                if project_id.len() > 127 {
                    panic!("modrinth project id was unexpectedly big: {:?}", &project_id);
                }
                data.push(project_id.len() as u8);
                data.extend_from_slice(project_id.as_bytes());
            },
            ContentSource::CurseforgeProject { project_id } => {
                data.push(3_u8);
                data.push(4_u8);
                data.extend_from_slice(&project_id.to_le_bytes());
            },
        }
    }

    fn from_legacy(legacy: LegacyDeserializedContentSources) -> Self {
        let mut by_first_byte = Box::new([const { Vec::new() }; 256]);

        for (key, source) in legacy.0 {
            let first_byte = key[0];
            let source = match source {
                LegacyContentSource::Manual => ContentSource::Manual,
                LegacyContentSource::Modrinth => ContentSource::ModrinthUnknown,
            };
            by_first_byte[first_byte as usize].push((key[1..].try_into().unwrap(), source));
        }

        for vec in &mut *by_first_byte {
            vec.sort_by_key(|(k, _)| *k)
        }

        Self {
            by_first_byte,
            dirty: [0; 8],
        }
    }

    fn load_all(sources_dir: &Path) -> std::io::Result<ContentSources> {
        let read_dir = std::fs::read_dir(sources_dir)?;

        let mut by_first_byte = Box::new([const { Vec::<([u8; 19], ContentSource)>::new() }; 256]);

        for entry in read_dir {
            let Ok(entry) = entry else {
                continue;
            };

            let path = entry.path();
            let filename = entry.file_name();

            let Some(filename) = filename.to_str() else {
                continue;
            };

            if filename.len() != 2 {
                continue;
            }

            let mut first_byte = [0_u8; 1];
            let Ok(_) = hex::decode_to_slice(filename, &mut first_byte) else {
                continue;
            };

            let Ok(data) = std::fs::read(path) else {
                continue;
            };

            let mut cursor = Cursor::new(data);
            let values = &mut by_first_byte[first_byte[0] as usize];

            let mut key_buf = [0_u8; 19];
            let mut type_and_size_buf = [0_u8; 2];
            loop {
                if cursor.read_exact(&mut key_buf).is_err() {
                    break;
                }
                if cursor.read_exact(&mut type_and_size_buf).is_err() {
                    break;
                }

                let source = match type_and_size_buf[0] {
                    0 => {
                        debug_assert_eq!(type_and_size_buf[1], 0);
                        ContentSource::Manual
                    },
                    1 => {
                        debug_assert_eq!(type_and_size_buf[1], 0);
                        ContentSource::ModrinthUnknown
                    },
                    2 => {
                        let mut project_buf = vec![0_u8; type_and_size_buf[1] as usize];

                        if cursor.read_exact(&mut project_buf).is_err() {
                            break;
                        }

                        let Ok(project_id) = str::from_utf8(&project_buf) else {
                            continue;
                        };

                        ContentSource::ModrinthProject {
                            project_id: project_id.into(),
                        }
                    },
                    3 => {
                        debug_assert_eq!(type_and_size_buf[1], 4);
                        let mut id_buf = [0_u8; 4];

                        if cursor.read_exact(&mut id_buf).is_err() {
                            break;
                        }

                        ContentSource::CurseforgeProject {
                            project_id: u32::from_le_bytes(id_buf),
                        }
                    },
                    _ => {
                        cursor.consume(type_and_size_buf[1] as usize);
                        continue;
                    },
                };

                match values.binary_search_by_key(&key_buf, |v| v.0) {
                    Ok(existing) => {
                        values[existing] = (key_buf, source);
                    },
                    Err(new) => {
                        values.insert(new, (key_buf, source));
                    },
                }
            }
        }

        Ok(Self {
            by_first_byte,
            dirty: [0; 8],
        })
    }
}

fn create_version_string(ver: &str) -> Arc<str> {
    let ver = ver.trim_ascii();
    if ver.starts_with('v') {
        ver.into()
    } else {
        format!("v{ver}").into()
    }
}

#[serde_as]
#[derive(Deserialize)]
struct LegacyDeserializedContentSources(
    #[serde_as(as = "FxHashMap<DeserializeAsHex, _>")] FxHashMap<[u8; 20], LegacyContentSource>,
);

struct DeserializeAsHex {}

impl<'de> DeserializeAs<'de, [u8; 20]> for DeserializeAsHex {
    fn deserialize_as<D>(deserializer: D) -> Result<[u8; 20], D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        hex::serde::deserialize(deserializer)
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LegacyContentSource {
    Manual,
    Modrinth,
}

#[cfg(test)]
mod tests {
    use std::{
        ffi::OsStr,
        io::{Cursor, Write},
        path::PathBuf,
        sync::Arc,
        time::{Duration, SystemTime},
    };

    use bridge::instance::{ContentSummary, ContentType};
    use schema::content::ContentSource;

    use super::{ModMetadataManager, REMOTE_ICON_MAX_AGE, remote_icon_key};

    const PLUGIN_YML: &[u8] =
        b"name: Allium\nversion: '1.4.0'\nmain: codes.castled.allium.Allium\nauthors: [castledking, Moulberry]\n";
    const PAPER_PLUGIN_YML: &[u8] =
        b"name: Karasu\nversion: 2.1\nmain: codes.castled.karasu.Karasu\napi-version: '1.21'\n";
    const FABRIC_MOD_JSON: &[u8] =
        br#"{"schemaVersion": 1, "id": "griefprevention3d", "version": "18.4.8", "name": "GriefPrevention3D"}"#;

    fn summarize(entries: &[(&str, &[u8])]) -> Arc<ContentSummary> {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, data) in entries {
            writer.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
            writer.write_all(data).unwrap();
        }
        let jar = writer.finish().unwrap().into_inner();

        // Nothing is written while summarizing, so the directories don't need to exist
        let dir = std::env::temp_dir().join("pandora-mod-metadata-tests");
        let manager = Arc::new(ModMetadataManager::load(dir.clone().into(), dir.into()));
        manager.get_bytes(&jar, Some(OsStr::new("jar")))
    }

    fn png_icon() -> Vec<u8> {
        let image = image::RgbaImage::from_pixel(16, 16, image::Rgba([200, 80, 40, 255]));
        let mut bytes = Vec::new();
        image.write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Png).unwrap();
        bytes
    }

    #[test]
    fn reads_plugin_yml() {
        let summary = summarize(&[("plugin.yml", PLUGIN_YML)]);
        assert!(matches!(summary.extra, ContentType::BukkitPlugin));
        assert_eq!(summary.name.as_deref(), Some("Allium"));
        assert_eq!(&*summary.version_str, "v1.4.0");
        assert_eq!(&*summary.authors, "By castledking, Moulberry");
        assert!(summary.png_icon.is_none());
    }

    #[test]
    fn reads_paper_plugin_yml() {
        let summary = summarize(&[("paper-plugin.yml", PAPER_PLUGIN_YML)]);
        assert!(matches!(summary.extra, ContentType::PaperPlugin));
        assert_eq!(summary.name.as_deref(), Some("Karasu"));
        assert_eq!(&*summary.version_str, "v2.1");
    }

    #[test]
    fn plugin_yml_wins_over_paper_plugin_yml() {
        let summary = summarize(&[("paper-plugin.yml", PAPER_PLUGIN_YML), ("plugin.yml", PLUGIN_YML)]);
        assert!(matches!(summary.extra, ContentType::BukkitPlugin));
    }

    #[test]
    fn mod_descriptor_wins_over_plugin_yml() {
        let summary = summarize(&[("plugin.yml", PLUGIN_YML), ("fabric.mod.json", FABRIC_MOD_JSON)]);
        assert!(matches!(summary.extra, ContentType::Fabric));
        assert_eq!(summary.name.as_deref(), Some("GriefPrevention3D"));
    }

    #[test]
    fn reads_plugin_icon() {
        let icon = png_icon();
        let summary = summarize(&[("plugin.yml", PLUGIN_YML), ("plugin.png", &icon)]);
        assert!(summary.png_icon.is_some());
    }

    #[test]
    fn reads_bundle_manifest() {
        let manifest = b"Manifest-Version: 1.0\r\nBundle-SymbolicName: codes.castled.example;singleton:=true\r\nBundle-Version: 3.0.0\r\n";
        let summary = summarize(&[("META-INF/MANIFEST.MF", manifest)]);
        assert!(matches!(summary.extra, ContentType::JavaModule));
        assert_eq!(summary.name.as_deref(), Some("codes.castled.example"));
        assert_eq!(&*summary.version_str, "v3.0.0");
    }

    #[test]
    fn remote_icons_are_png() {
        let mut webp = Vec::new();
        image::RgbaImage::from_pixel(64, 64, image::Rgba([10, 120, 220, 255]))
            .write_to(&mut Cursor::new(&mut webp), image::ImageFormat::WebP)
            .unwrap();
        let png = super::load_icon_bytes_as_png(&webp).unwrap();
        assert_eq!(image::guess_format(&png).unwrap(), image::ImageFormat::Png);
    }

    fn png_icon_color(rgba: [u8; 4]) -> Vec<u8> {
        let image = image::RgbaImage::from_pixel(16, 16, image::Rgba(rgba));
        let mut bytes = Vec::new();
        image.write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Png).unwrap();
        bytes
    }

    fn temp_meta_dir(name: &str) -> PathBuf {
        let unique = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("pandora-mod-metadata-{name}-{unique}"));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn remote_icon_refresh_respects_ttl_and_invalidation() {
        let dir = temp_meta_dir("remote-icon-refresh");
        let manager = Arc::new(ModMetadataManager::load(dir.clone().into(), dir.clone().into()));
        let source = ContentSource::ModrinthProject {
            project_id: "ygnk0YMD".into(),
        };
        let key = remote_icon_key(&source).unwrap();

        let first = png_icon_color([200, 80, 40, 255]);
        let second = png_icon_color([40, 180, 220, 255]);

        assert_eq!(manager.claim_remote_icon_attempt(&key), Some(false));
        assert_eq!(manager.claim_remote_icon_attempt(&key), None);

        assert!(manager.store_remote_icon(key.clone(), &first));
        assert!(!manager.store_remote_icon(key.clone(), &first));

        // Fresh cached icon shouldn't trigger another fetch even if attempts are cleared
        manager.release_remote_icon_attempt(&key);
        assert_eq!(manager.claim_remote_icon_attempt(&key), None);

        // Explicit invalidation (e.g. Set Project) keeps the old icon visible while forcing a refresh
        let old_bytes = manager.remote_icon(&key).unwrap();
        manager.invalidate_remote_icon(&source);
        assert_eq!(manager.remote_icon(&key).as_ref(), Some(&old_bytes));
        assert_eq!(manager.claim_remote_icon_attempt(&key), Some(true));
        assert_eq!(manager.claim_remote_icon_attempt(&key), None);

        assert!(manager.store_remote_icon(key.clone(), &second));
        let new_bytes = manager.remote_icon(&key).unwrap();
        assert_ne!(old_bytes, new_bytes);

        // Expired cached icon still renders while claiming a background refresh
        manager.release_remote_icon_attempt(&key);
        manager.remote_icons.write().get_mut(&key).unwrap().cached_at =
            Some(SystemTime::now() - REMOTE_ICON_MAX_AGE - Duration::from_secs(60));
        assert_eq!(manager.remote_icon(&key).as_ref(), Some(&new_bytes));
        assert_eq!(manager.claim_remote_icon_attempt(&key), Some(false));

        _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn has_embedded_icon_distinguishes_jar_vs_remote_icon() {
        let dir = temp_meta_dir("embedded-icon");
        let manager = Arc::new(ModMetadataManager::load(dir.clone().into(), dir.clone().into()));
        let source = ContentSource::ModrinthProject {
            project_id: "ygnk0YMD".into(),
        };
        let key = remote_icon_key(&source).unwrap();
        let icon = png_icon();
        assert!(manager.store_remote_icon(key, &icon));

        let build_jar = |entries: &[(&str, &[u8])]| {
            let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
            let options = zip::write::SimpleFileOptions::default();
            for (name, content) in entries {
                writer.start_file(*name, options).unwrap();
                writer.write_all(content).unwrap();
            }
            writer.finish().unwrap().into_inner()
        };

        let no_icon_jar = build_jar(&[("plugin.yml", PLUGIN_YML)]);
        let no_icon_summary = manager.get_bytes(&no_icon_jar, Some(OsStr::new("jar")));
        let with_remote = manager.with_remote_icon(no_icon_summary.clone(), &source);
        assert!(with_remote.png_icon.is_some());
        assert!(!manager.has_embedded_icon(&with_remote.hash));

        let embedded_jar = build_jar(&[("plugin.yml", PLUGIN_YML), ("plugin.png", &icon)]);
        let embedded_summary = manager.get_bytes(&embedded_jar, Some(OsStr::new("jar")));
        assert!(manager.has_embedded_icon(&embedded_summary.hash));

        _ = std::fs::remove_dir_all(&dir);
    }
}
