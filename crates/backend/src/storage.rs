//! What the downloads kept in the content library take up, and clearing the ones nothing uses.
//!
//! The library holds one copy of everything that was ever downloaded, under its hash. Instances
//! have their own copies of what was installed in them, except for a modpack's files: those are
//! taken from the library at every launch, so they count as used as long as the modpack is there.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::SystemTime,
};

use bridge::{
    instance::{ContentFolder, InstanceID},
    storage::{Download, DownloadUse, StorageUsage},
};
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};
use strum::IntoEnumIterator;
use walkdir::WalkDir;

use crate::{BackendState, mod_metadata::ModMetadataManager};

type Hash = [u8; 20];

/// Content sits right in its folder, or one or two folders down for loaders that sort by version.
const CONTENT_DEPTH: usize = 3;

struct LibraryFile {
    path: PathBuf,
    hash: Hash,
    size: u64,
    downloaded: SystemTime,
}

/// The file through which an instance uses a download.
#[derive(Clone, Debug, PartialEq, Eq)]
struct InstanceFile {
    folder: ContentFolder,
    filename: Arc<str>,
    /// What the download is called inside `filename`, when that's a modpack that brings it.
    in_modpack: Option<Arc<str>>,
}

/// The files in the library along with the instances that use each.
struct LibraryUse {
    files: Vec<LibraryFile>,
    /// Every instance is in here once per download, by its place in the list that was looked through.
    used_by: FxHashMap<Hash, Vec<(usize, InstanceFile)>>,
}

impl LibraryUse {
    fn uses(&self, file: &LibraryFile) -> &[(usize, InstanceFile)] {
        self.used_by.get(&file.hash).map_or(&[], Vec::as_slice)
    }

    fn instances(&self, file: &LibraryFile) -> usize {
        self.uses(file).len()
    }
}

#[derive(thiserror::Error, Debug, PartialEq, Eq)]
#[error("Wait for installs and launches to finish first")]
pub struct LibraryBusy;

impl BackendState {
    pub async fn storage_usage(self: &Arc<Self>) -> StorageUsage {
        let backend = self.clone();
        let usage = tokio::task::spawn_blocking(move || {
            let mut usage = StorageUsage::default();
            let (_, library) = backend.library_use();
            for file in &library.files {
                match library.instances(file) {
                    0 => usage.unused += file.size,
                    1 => usage.unique += file.size,
                    _ => usage.shared += file.size,
                }
            }

            let directories = &backend.directories;
            usage.game = [
                &directories.assets_root_dir,
                &directories.libraries_dir,
                &directories.runtime_base_dir,
                &directories.log_configs_dir,
            ]
            .into_par_iter()
            .map(|folder| folder_size(folder))
            .sum();
            usage
        });
        usage.await.unwrap_or_default()
    }

    /// The mods, packs and other content in the library, and which instances use them. Leaves out
    /// what else a modpack brings, such as configs.
    pub async fn downloads(self: &Arc<Self>) -> Arc<[Download]> {
        let backend = self.clone();
        let downloads = tokio::task::spawn_blocking(move || {
            let (instances, library) = backend.library_use();
            let metadata = &backend.mod_metadata_manager;
            library
                .files
                .par_iter()
                .filter(|file| is_content(&file.path))
                .map(|file| {
                    let uses = library.uses(file);
                    let source = metadata.read_content_sources().get(&file.hash);
                    let summary = metadata.get_library_file(file.hash, &file.path);
                    Download {
                        hash: file.hash,
                        size: file.size,
                        downloaded: file.downloaded,
                        filename: uses
                            .first()
                            .map(|(_, used)| used.in_modpack.clone().unwrap_or_else(|| used.filename.clone())),
                        summary: metadata.with_remote_icon(summary, &source),
                        source,
                        used_by: uses
                            .iter()
                            .map(|(instance, used)| DownloadUse {
                                instance: instances[*instance],
                                folder: used.folder,
                                filename: used.filename.clone(),
                                in_modpack: used.in_modpack.is_some(),
                            })
                            .collect(),
                    }
                })
                .collect::<Vec<_>>()
        });
        downloads.await.unwrap_or_default().into()
    }

    /// Deletes downloads that no instance uses, oldest first, until at most `keep` bytes of them
    /// are left. Returns how many bytes that freed.
    pub async fn clear_unused_content(self: &Arc<Self>, keep: u64) -> Result<u64, LibraryBusy> {
        self.delete_unused(move |unused| files_over_limit(unused, keep)).await
    }

    /// Deletes a single download, unless an instance uses it. Returns how many bytes that freed.
    pub async fn delete_download(self: &Arc<Self>, hash: Hash) -> Result<u64, LibraryBusy> {
        self.delete_unused(move |mut unused| {
            unused.retain(|file| file.hash == hash);
            unused
        })
        .await
    }

    /// Deletes what `choose` picks from the downloads that no instance uses.
    async fn delete_unused(
        self: &Arc<Self>,
        choose: impl FnOnce(Vec<&LibraryFile>) -> Vec<&LibraryFile> + Send + 'static,
    ) -> Result<u64, LibraryBusy> {
        let backend = self.clone();
        let cleared = tokio::task::spawn_blocking(move || {
            // Held throughout, so nothing starts using a file between finding and deleting it
            let Ok(_library) = backend.content_library_in_use.try_write() else {
                return Err(LibraryBusy);
            };

            let (_, library) = backend.library_use();
            let unused = library.files.iter().filter(|file| library.instances(file) == 0).collect::<Vec<_>>();

            let mut freed = 0;
            let mut deleted = FxHashSet::default();
            for file in choose(unused) {
                match std::fs::remove_file(&file.path) {
                    Ok(()) => {
                        freed += file.size;
                        deleted.insert(file.hash);
                    },
                    Err(error) => log::warn!("Unable to delete unused download {:?}: {error}", file.path),
                }
            }
            backend.mod_metadata_manager.forget(&deleted);
            log::info!("Cleared {} unused downloads, {freed} bytes", deleted.len());
            Ok(freed)
        });
        cleared.await.unwrap_or(Ok(0))
    }

    /// Brings the unused downloads down to what the user wants to keep, if they set a limit.
    pub async fn enforce_unused_content_limit(self: &Arc<Self>) {
        let Some(gib) = self.config.lock().get().resources.keep_unused_gib else {
            return;
        };
        if let Err(error) = self.clear_unused_content(u64::from(gib) << 30).await {
            log::info!("Not clearing unused downloads: {error}");
        }
    }

    /// Deletes everything that is only kept to save downloading it again, other than the content
    /// library. Returns how many bytes that freed.
    pub async fn clear_cache(self: &Arc<Self>) -> u64 {
        let backend = self.clone();
        let cleared = tokio::task::spawn_blocking(move || {
            backend.meta.delete_cache() + backend.mod_metadata_manager.delete_remote_icons()
        });
        let freed = cleared.await.unwrap_or(0);
        log::info!("Cleared the cache, {freed} bytes");
        freed
    }

    /// Also the instances that were looked through, which the library's use refers to.
    fn library_use(&self) -> (Vec<InstanceID>, LibraryUse) {
        let instances = self
            .instance_state
            .read()
            .instances
            .iter()
            .map(|instance| {
                let directories = instance.get_active_content_directories();
                let folders = ContentFolder::iter()
                    .map(|folder| (folder, directories.content_folders[folder].to_path_buf()))
                    .collect::<Vec<_>>();
                (instance.id, folders, instance.saves_path.clone())
            })
            .collect::<Vec<_>>();

        // Outside of the lock, since this goes to the disk
        let (ids, folders): (Vec<_>, Vec<_>) = instances
            .into_iter()
            .map(|(id, mut folders, saves)| {
                let worlds = std::fs::read_dir(saves).into_iter().flatten().flatten();
                folders.extend(worlds.map(|world| (ContentFolder::Datapacks, world.path().join("datapacks"))));
                (id, folders)
            })
            .unzip();

        let library = find_library_use(&self.directories.content_library_dir, &folders, &self.mod_metadata_manager);
        (ids, library)
    }
}

/// Which of `files` to delete so that no more than `keep` bytes are left, oldest first.
fn files_over_limit(mut files: Vec<&LibraryFile>, keep: u64) -> Vec<&LibraryFile> {
    files.sort_by_key(|file| file.downloaded);
    let mut left: u64 = files.iter().map(|file| file.size).sum();
    files.retain(|file| {
        let delete = left > keep;
        if delete {
            left -= file.size;
        }
        delete
    });
    files
}

fn find_library_use(
    library: &Path,
    instances: &[Vec<(ContentFolder, PathBuf)>],
    metadata: &Arc<ModMetadataManager>,
) -> LibraryUse {
    let files = read_library(library);
    let sizes = files.iter().map(|file| file.size).collect::<FxHashSet<_>>();
    // On most systems an installed file is another name for the one in the library, which saves
    // reading it to find out which one it is
    let by_identity = files
        .iter()
        .filter_map(|file| Some((file_identity(&std::fs::metadata(&file.path).ok()?)?, file.hash)))
        .collect::<FxHashMap<_, _>>();

    let used_by_instance = instances
        .par_iter()
        .map(|folders| {
            let content = folders
                .iter()
                .flat_map(|(folder, path)| {
                    let entries = WalkDir::new(path).follow_root_links(true).max_depth(CONTENT_DEPTH);
                    entries.into_iter().flatten().map(|entry| (*folder, entry))
                })
                .filter(|(_, entry)| !entry.file_type().is_dir())
                .collect::<Vec<_>>();

            content
                .par_iter()
                .flat_map_iter(|(folder, entry)| {
                    let mut used = Vec::new();
                    let filename = Arc::<str>::from(entry.file_name().to_string_lossy());
                    let brings = |in_modpack| InstanceFile {
                        folder: *folder,
                        filename: filename.clone(),
                        in_modpack,
                    };
                    if may_be_modpack(entry.path()) {
                        let summary = metadata.get_path(entry.path());
                        used.push((summary.hash, brings(None)));
                        if let Some(files) = summary.extra.modpack_files() {
                            used.extend(files.iter().map(|file| {
                                let path = file.path.as_str();
                                (file.hash, brings(Some(path.rsplit('/').next().unwrap_or(path).into())))
                            }));
                        }
                    } else if let Ok(info) = std::fs::metadata(entry.path())
                        && sizes.contains(&info.len())
                    {
                        let known = file_identity(&info).and_then(|identity| by_identity.get(&identity).copied());
                        let hash = known.or_else(|| crate::fs::get_sha1_hash(entry.path()).ok());
                        used.extend(hash.map(|hash| (hash, brings(None))));
                    }
                    used
                })
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();

    let mut used_by = FxHashMap::<Hash, Vec<(usize, InstanceFile)>>::default();
    for (instance, used) in used_by_instance.into_iter().enumerate() {
        for (hash, file) in used {
            let uses = used_by.entry(hash).or_default();
            match uses.last_mut() {
                // Only the first of an instance's copies counts, but one of its own goes before one
                // that a modpack brings
                Some((last, known)) if *last == instance => {
                    if known.in_modpack.is_some() && file.in_modpack.is_none() {
                        *known = file;
                    }
                },
                _ => uses.push((instance, file)),
            }
        }
    }
    LibraryUse { files, used_by }
}

/// Only files the library itself put there: a hash, in the folder named after how it starts.
fn read_library(library: &Path) -> Vec<LibraryFile> {
    WalkDir::new(library)
        .follow_root_links(true)
        .min_depth(2)
        .max_depth(2)
        .into_iter()
        .flatten()
        .filter(|entry| entry.file_type().is_file())
        .filter_map(|entry| {
            let mut hash = Hash::default();
            hex::decode_to_slice(entry.path().file_stem()?.to_str()?, &mut hash).ok()?;
            let info = entry.metadata().ok()?;
            Some(LibraryFile {
                size: info.len(),
                downloaded: info.modified().unwrap_or(SystemTime::UNIX_EPOCH),
                path: entry.into_path(),
                hash,
            })
        })
        .collect()
}

/// Whether a file in the library is a mod, a pack or a modpack rather than something a modpack
/// brings along, or a lock the library keeps while downloading.
fn is_content(path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| ["jar", "zip", "mrpack"].iter().any(|known| extension.eq_ignore_ascii_case(known)))
}

fn may_be_modpack(path: &Path) -> bool {
    let name = path.file_name().unwrap_or_default().to_string_lossy().to_ascii_lowercase();
    let name = name.strip_suffix(".disabled").unwrap_or(&name);
    name.ends_with(".mrpack") || name.ends_with(".zip")
}

#[cfg(unix)]
fn file_identity(info: &std::fs::Metadata) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    Some((info.dev(), info.ino()))
}

#[cfg(not(unix))]
fn file_identity(_info: &std::fs::Metadata) -> Option<(u64, u64)> {
    None
}

fn folder_size(folder: &Path) -> u64 {
    WalkDir::new(folder)
        .follow_root_links(true)
        .into_iter()
        .flatten()
        .filter(|entry| entry.file_type().is_file())
        .filter_map(|entry| entry.metadata().ok())
        .map(|info| info.len())
        .sum()
}

/// Empties a folder but leaves the folder itself. Returns how many bytes that freed.
pub(crate) fn delete_contents(folder: &Path) -> u64 {
    let mut freed = 0;
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let path = entry.path();
        let is_folder = entry.file_type().is_ok_and(|kind| kind.is_dir());
        let size = if is_folder {
            folder_size(&path)
        } else {
            entry.metadata().map_or(0, |info| info.len())
        };
        let deleted = if is_folder {
            std::fs::remove_dir_all(&path)
        } else {
            std::fs::remove_file(&path)
        };
        match deleted {
            Ok(()) => freed += size,
            Err(error) => log::warn!("Unable to delete {path:?} from the cache: {error}"),
        }
    }
    freed
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use sha1::{Digest, Sha1};

    use super::*;

    struct Folders(PathBuf);

    impl Folders {
        fn new(name: &str) -> Self {
            let root = std::env::temp_dir().join(format!("pandora-storage-{}-{name}", std::process::id()));
            _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(root.join("library")).unwrap();
            Self(root)
        }

        fn library(&self) -> PathBuf {
            self.0.join("library")
        }

        fn metadata(&self) -> Arc<ModMetadataManager> {
            Arc::new(ModMetadataManager::load(self.0.join("meta").into(), self.library().into()))
        }

        fn download(&self, content: &[u8], extension: &str) -> Hash {
            let hash: Hash = Sha1::digest(content).into();
            let path = crate::fs::create_content_library_path(&self.library(), hash, Some(extension));
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, content).unwrap();
            hash
        }

        fn put(&self, path: &str, content: &[u8]) {
            let path = self.0.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, content).unwrap();
        }
    }

    impl Drop for Folders {
        fn drop(&mut self) {
            _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn modpack(files: &[(&str, Hash)]) -> Vec<u8> {
        use std::io::Write;

        let files = files
            .iter()
            .map(|(path, hash)| {
                serde_json::json!({
                    "path": path,
                    "hashes": { "sha1": hex::encode(hash), "sha512": "" },
                    "downloads": ["https://cdn.modrinth.com/data/abc/versions/def/file.jar"],
                    "fileSize": 1,
                })
            })
            .collect::<Vec<_>>();
        let index = serde_json::json!({
            "formatVersion": 1,
            "game": "minecraft",
            "versionId": "1",
            "name": "Pack",
            "files": files,
            "dependencies": { "minecraft": "1.21.1" },
        });

        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        zip.start_file("modrinth.index.json", zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(index.to_string().as_bytes()).unwrap();
        zip.finish().unwrap().into_inner()
    }

    #[test]
    fn counts_the_instances_that_use_each_download() {
        let folders = Folders::new("counts");
        let shared = folders.download(b"in both instances", "jar");
        let unique = folders.download(b"in one instance", "jar");
        let disabled = folders.download(b"switched off", "jar");
        let datapack = folders.download(b"in a world", "jar");
        let unused = folders.download(b"left over", "jar");
        folders.put("a/mods/shared.jar", b"in both instances");
        folders.put("a/mods/copy of shared.jar", b"in both instances");
        folders.put("a/mods/1.21/unique.jar", b"in one instance");
        folders.put("a/saves/World/datapacks/pack.jar", b"in a world");
        folders.put("b/mods/shared.jar", b"in both instances");
        folders.put("b/mods/off.jar.disabled", b"switched off");
        // As long as the unused download, but not it
        folders.put("b/mods/other.jar", b"right one");
        std::fs::write(folders.library().join("notes.txt"), "not a download").unwrap();

        let instances = [
            vec![
                (ContentFolder::Mods, folders.0.join("a/mods")),
                (ContentFolder::Datapacks, folders.0.join("a/saves/World/datapacks")),
            ],
            vec![
                (ContentFolder::Mods, folders.0.join("b/mods")),
                (ContentFolder::ResourcePacks, folders.0.join("b/not there")),
            ],
        ];
        let library = find_library_use(&folders.library(), &instances, &folders.metadata());

        let count = |hash: Hash| library.instances(library.files.iter().find(|file| file.hash == hash).unwrap());
        assert_eq!(library.files.len(), 5);
        assert_eq!(count(shared), 2);
        assert_eq!(count(unique), 1);
        assert_eq!(count(disabled), 1);
        assert_eq!(count(datapack), 1);
        assert_eq!(count(unused), 0);

        let own = |folder, filename: &str| InstanceFile {
            folder,
            filename: filename.into(),
            in_modpack: None,
        };
        assert_eq!(library.used_by[&unique], [(0, own(ContentFolder::Mods, "unique.jar"))]);
        assert_eq!(library.used_by[&disabled], [(1, own(ContentFolder::Mods, "off.jar.disabled"))]);
        assert_eq!(library.used_by[&datapack], [(0, own(ContentFolder::Datapacks, "pack.jar"))]);
        assert_eq!(library.used_by[&shared].iter().map(|(instance, _)| *instance).collect::<Vec<_>>(), [0, 1]);
    }

    #[test]
    fn files_a_modpack_brings_are_in_use() {
        let folders = Folders::new("modpack");
        let child = folders.download(b"only in the library", "jar");
        let other = folders.download(b"from a deleted modpack", "jar");
        folders.put("a/mods/pack.mrpack", &modpack(&[("mods/child.jar", child)]));

        let instances = [vec![(ContentFolder::Mods, folders.0.join("a/mods"))]];
        let library = find_library_use(&folders.library(), &instances, &folders.metadata());

        let from_pack = InstanceFile {
            folder: ContentFolder::Mods,
            filename: "pack.mrpack".into(),
            in_modpack: Some("child.jar".into()),
        };
        assert_eq!(library.used_by[&child], [(0, from_pack)]);
        assert_eq!(library.used_by.get(&other), None);

        // The instance's own copy is the one to show, whichever of the two is found first
        for name in ["a first.jar", "z last.jar"] {
            folders.put(&format!("a/mods/{name}"), b"only in the library");
            let library = find_library_use(&folders.library(), &instances, &folders.metadata());
            assert_eq!(library.used_by[&child].len(), 1);
            assert_eq!(&*library.used_by[&child][0].1.filename, name);
            std::fs::remove_file(folders.0.join("a/mods").join(name)).unwrap();
        }
    }

    #[test]
    fn only_mods_and_packs_are_listed_as_downloads() {
        for (name, listed) in [
            ("a.jar", true),
            ("a.zip", true),
            ("a.mrpack", true),
            ("a.json", false),
            ("a.lock", false),
            ("a", false),
        ] {
            assert_eq!(is_content(Path::new(name)), listed, "{name}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_hard_linked_install_is_recognised() {
        let folders = Folders::new("linked");
        let hash = folders.download(b"linked", "jar");
        std::fs::create_dir_all(folders.0.join("a/mods")).unwrap();
        std::fs::hard_link(
            crate::fs::create_content_library_path(&folders.library(), hash, Some("jar")),
            folders.0.join("a/mods/linked.jar"),
        )
        .unwrap();

        let instances = [vec![(ContentFolder::Mods, folders.0.join("a/mods"))]];
        let library = find_library_use(&folders.library(), &instances, &folders.metadata());

        assert_eq!(library.instances(&library.files[0]), 1);
    }

    #[test]
    fn keeps_the_newest_downloads_up_to_the_limit() {
        let file = |name: &str, size, age: u64| LibraryFile {
            path: name.into(),
            hash: Hash::default(),
            size,
            downloaded: SystemTime::UNIX_EPOCH + Duration::from_secs(1000 - age),
        };
        let files = [file("new", 10, 1), file("old", 10, 300), file("middle", 10, 20)];
        let deleted = |keep| {
            files_over_limit(files.iter().collect(), keep)
                .into_iter()
                .map(|file| file.path.to_str().unwrap())
                .collect::<Vec<_>>()
        };

        assert_eq!(deleted(30), [""; 0]);
        assert_eq!(deleted(29), ["old"]);
        assert_eq!(deleted(10), ["old", "middle"]);
        assert_eq!(deleted(0), ["old", "middle", "new"]);
    }

    #[test]
    fn emptying_a_folder_leaves_the_folder() {
        let folders = Folders::new("empty");
        folders.put("cache/top.json", b"12345");
        folders.put("cache/deep/er/file.json", b"123");

        assert_eq!(delete_contents(&folders.0.join("cache")), 8);

        assert_eq!(std::fs::read_dir(folders.0.join("cache")).unwrap().count(), 0);
        assert_eq!(delete_contents(&folders.0.join("not there")), 0);
    }
}
