//! The tags Modrinth and CurseForge give the projects installed content comes from, such as
//! `library` or `worldgen`. The frontend files content under a category by them.
//!
//! Each project is looked up once, in batches, when a content folder loads, and remembered in
//! `contentmeta/project_tags.json`. Tags rarely change, so they're only looked up again after
//! [`REFRESH`]. CurseForge's categories are translated into Modrinth's ids (see
//! [`curseforge_tags`]), so both sites share one set of tags.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use bridge::{
    content_label::{ContentTags, ProjectTags, modpack_file_source, project_tag_key},
    instance::{ContentType, InstanceContentSummary},
    message::MessageToFrontend,
};
use parking_lot::Mutex;
use rustc_hash::FxHashSet;
use schema::{content::ContentSource, curseforge::CURSEFORGE_API_KEY};
use serde::{Deserialize, Serialize};
use ustr::Ustr;

use crate::BackendState;

const FILE: &str = "project_tags.json";
/// How long a project's tags are used before they're looked up again.
const REFRESH: Duration = Duration::from_secs(14 * 24 * 60 * 60);
/// Projects asked about in one request.
const BATCH: usize = 100;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct StoredTags {
    tags: ProjectTags,
    /// When the site was asked, in seconds since 1970.
    checked: u64,
}

#[derive(Default)]
pub struct ContentTagStore {
    inner: Mutex<Inner>,
}

#[derive(Default)]
struct Inner {
    path: Option<PathBuf>,
    entries: HashMap<Arc<str>, StoredTags>,
    /// Projects already asked about this session, or being asked about now.
    attempted: FxHashSet<Arc<str>>,
    snapshot: Arc<ContentTags>,
}

impl Inner {
    fn update_snapshot(&mut self) {
        self.snapshot = Arc::new(
            self.entries
                .iter()
                .filter(|(_, stored)| !stored.tags.is_empty())
                .map(|(key, stored)| (key.clone(), stored.tags.clone()))
                .collect(),
        );
    }

    /// Takes the keys that have no tags yet or whose tags are old, and that nobody is asking about.
    fn claim(&mut self, keys: impl IntoIterator<Item = Arc<str>>, now: u64) -> Vec<Arc<str>> {
        let mut claimed = Vec::new();
        for key in keys {
            let fresh = self
                .entries
                .get(&key)
                .is_some_and(|stored| now.saturating_sub(stored.checked) < REFRESH.as_secs());
            if !fresh && self.attempted.insert(key.clone()) {
                claimed.push(key);
            }
        }
        claimed
    }

    /// Remembers what was found. Keys that failed can be asked about again on the next load.
    fn store(&mut self, found: Vec<(Arc<str>, ProjectTags)>, failed: &[Arc<str>], now: u64) -> bool {
        for key in failed {
            self.attempted.remove(key);
        }
        let mut changed = false;
        for (key, tags) in found {
            let previous = self.entries.insert(
                key,
                StoredTags {
                    tags: tags.clone(),
                    checked: now,
                },
            );
            changed |= previous.is_none_or(|previous| previous.tags != tags);
        }
        if changed {
            self.update_snapshot();
        }
        changed
    }
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|time| time.as_secs())
        .unwrap_or_default()
}

impl ContentTagStore {
    pub fn load(content_meta_dir: &Path) -> Self {
        let path = content_meta_dir.join(FILE);
        let entries = match crate::fs::read_json::<HashMap<Arc<str>, StoredTags>>(&path) {
            Ok(entries) => entries,
            Err(error) => {
                if path.exists() {
                    log::warn!("Unable to read the project tags, they will be looked up again: {error}");
                }
                HashMap::new()
            },
        };
        let mut inner = Inner {
            path: Some(path),
            entries,
            ..Inner::default()
        };
        inner.update_snapshot();
        Self {
            inner: Mutex::new(inner),
        }
    }

    pub fn snapshot(&self) -> Arc<ContentTags> {
        self.inner.lock().snapshot.clone()
    }

    fn save(&self) {
        let (path, bytes) = {
            let inner = self.inner.lock();
            let Some(path) = inner.path.clone() else {
                return;
            };
            match serde_json::to_vec(&inner.entries) {
                Ok(bytes) => (path, bytes),
                Err(error) => {
                    log::error!("Unable to save the project tags: {error}");
                    return;
                },
            }
        };
        if let Some(parent) = path.parent() {
            _ = std::fs::create_dir_all(parent);
        }
        if let Err(error) = crate::fs::write_safe(&path, &bytes) {
            log::error!("Unable to save the project tags: {error}");
        }
    }
}

/// The projects a content folder's files, and its modpacks' files, come from.
fn project_keys(content: &[InstanceContentSummary]) -> Vec<Arc<str>> {
    let mut keys = Vec::new();
    for summary in content {
        keys.extend(project_tag_key(&summary.content_source));
        let parent = &summary.content_summary;
        match &parent.extra {
            ContentType::ModrinthModpack { files, .. } => {
                keys.extend(files.iter().filter_map(|file| project_tag_key(&modpack_file_source(parent, file))));
            },
            ContentType::CurseforgeModpack {
                files, unknown_files, ..
            } => {
                keys.extend(files.iter().filter_map(|file| project_tag_key(&modpack_file_source(parent, file))));
                keys.extend(unknown_files.iter().filter_map(|file| {
                    project_tag_key(&ContentSource::CurseforgeProject {
                        project_id: file.project_id,
                    })
                }));
            },
            _ => {},
        }
    }
    keys
}

/// Called after a content folder loads: looks up the tags of any of its projects that aren't
/// known yet, and tells the frontend about them.
pub(crate) fn after_content_loaded(backend: &Arc<BackendState>, content: &[InstanceContentSummary]) {
    let keys = backend.content_tags.inner.lock().claim(project_keys(content), unix_now());
    if !keys.is_empty() {
        tokio::task::spawn(look_up(backend.clone(), keys));
    }
}

async fn look_up(backend: Arc<BackendState>, keys: Vec<Arc<str>>) {
    let client = backend.http_client_provider.client();
    let mut found = Vec::new();
    let mut failed = Vec::new();

    let modrinth: Vec<&Arc<str>> = keys.iter().filter(|key| key.starts_with("modrinth:")).collect();
    for batch in modrinth.chunks(BATCH) {
        let ids: Vec<&str> = batch.iter().filter_map(|key| key.strip_prefix("modrinth:")).collect();
        match modrinth_tags(&client, &ids).await {
            Ok(mut tags) => found.extend(
                batch
                    .iter()
                    .map(|key| ((*key).clone(), tags.remove(&key["modrinth:".len()..]).unwrap_or_default())),
            ),
            Err(error) => {
                log::warn!("Unable to look up Modrinth project tags: {error}");
                failed.extend(batch.iter().map(|key| (*key).clone()));
            },
        }
    }

    let curseforge: Vec<(&Arc<str>, u32)> = keys
        .iter()
        .filter_map(|key| Some((key, key.strip_prefix("curseforge:")?.parse().ok()?)))
        .collect();
    for batch in curseforge.chunks(BATCH) {
        let ids: Vec<u32> = batch.iter().map(|(_, id)| *id).collect();
        match curseforge_project_tags(&client, &ids).await {
            Ok(mut tags) => {
                found.extend(batch.iter().map(|(key, id)| ((*key).clone(), tags.remove(id).unwrap_or_default())))
            },
            Err(error) => {
                log::warn!("Unable to look up CurseForge project tags: {error}");
                failed.extend(batch.iter().map(|(key, _)| (*key).clone()));
            },
        }
    }

    let store = &backend.content_tags;
    let changed = store.inner.lock().store(found, &failed, unix_now());
    // Saved even when nothing changed, so the new check times aren't lost
    store.save();
    if changed {
        backend.send.send(MessageToFrontend::ContentTagsUpdated { tags: store.snapshot() });
    }
}

#[derive(Deserialize)]
struct ModrinthProjectTags {
    id: Arc<str>,
    #[serde(default)]
    categories: Vec<Ustr>,
    #[serde(default)]
    additional_categories: Vec<Ustr>,
}

/// Each project's categories. A project Modrinth doesn't return is left out.
async fn modrinth_tags(client: &reqwest::Client, ids: &[&str]) -> reqwest::Result<HashMap<Arc<str>, ProjectTags>> {
    let ids = serde_json::to_string(ids).unwrap_or_default();
    let projects: Vec<ModrinthProjectTags> = client
        .get("https://api.modrinth.com/v2/projects")
        .query(&[("ids", ids)])
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    Ok(projects
        .into_iter()
        .map(|project| (project.id.clone(), modrinth_project_tags(project)))
        .collect())
}

/// Keeps the first of each tag, and leaves out of `extra` what's already in `main`.
fn project_tags(main: impl IntoIterator<Item = Ustr>, extra: impl IntoIterator<Item = Ustr>) -> ProjectTags {
    let mut seen: Vec<Ustr> = Vec::new();
    let mut take = |tags: &mut dyn Iterator<Item = Ustr>| -> Arc<[Ustr]> {
        let mut kept = Vec::new();
        for tag in tags {
            if !seen.contains(&tag) {
                seen.push(tag);
                kept.push(tag);
            }
        }
        kept.into()
    };
    let main = take(&mut main.into_iter());
    let extra = take(&mut extra.into_iter());
    ProjectTags { main, extra }
}

/// The featured categories are the main ones; the additional ones are only searchable.
fn modrinth_project_tags(project: ModrinthProjectTags) -> ProjectTags {
    project_tags(project.categories, project.additional_categories)
}

#[derive(Deserialize)]
struct CurseforgeMods {
    data: Vec<CurseforgeModTags>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CurseforgeModTags {
    id: u32,
    #[serde(default)]
    primary_category_id: Option<u32>,
    #[serde(default)]
    categories: Vec<CurseforgeCategoryId>,
}

#[derive(Deserialize)]
struct CurseforgeCategoryId {
    id: u32,
}

async fn curseforge_project_tags(client: &reqwest::Client, ids: &[u32]) -> reqwest::Result<HashMap<u32, ProjectTags>> {
    let mods: CurseforgeMods = client
        .post("https://api.curseforge.com/v1/mods")
        .header("x-api-key", CURSEFORGE_API_KEY)
        .json(&serde_json::json!({ "modIds": ids, "filterPcOnly": true }))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    Ok(mods.data.into_iter().map(|project| (project.id, curseforge_mod_tags(&project))).collect())
}

/// The project's categories as Modrinth tags. Its primary category is the main one; without one,
/// every category is.
fn curseforge_mod_tags(project: &CurseforgeModTags) -> ProjectTags {
    let tags = |ids: &mut dyn Iterator<Item = u32>| -> Vec<Ustr> {
        ids.flat_map(curseforge_tags).map(|tag| Ustr::from(tag)).collect()
    };
    let all = project.categories.iter().map(|category| category.id);
    match project.primary_category_id {
        Some(primary) => project_tags(tags(&mut std::iter::once(primary)), tags(&mut all.filter(|id| *id != primary))),
        None => project_tags(tags(&mut all.into_iter()), []),
    }
}

/// The Modrinth tags a CurseForge category (for Minecraft) corresponds to. Categories with no
/// close match, such as "Miscellaneous" or a single mod's addons, have none.
fn curseforge_tags(category_id: u32) -> &'static [&'static str] {
    match category_id {
        // Bukkit plugins
        115 | 116 | 130 => &["management"], // Admin Tools, Anti-Griefing Tools, Website Administration
        117 => &["social"],                 // Chat Related
        122 => &["library"],                // Developer Tools
        123 => &["economy"],                // Economy
        124 | 128 => &["utility"],          // World Editing and Management, Informational
        129 => &["game-mechanics"],         // Mechanics
        131 => &["worldgen"],               // World Generators
        132 => &["adventure"],              // Role Playing
        134 => &["transportation"],         // Teleportation
        // Mods
        406..=410 => &["worldgen"], // World Gen, Biomes, Ores and Resources, Structures, Dimensions
        411 => &["mobs"],           // Mobs
        412 | 413 | 415..=418 | 4558 | 4843 => &["technology"], // Technology and its kinds, Redstone
        414 => &["transportation"], // Player Transport
        419 => &["magic"],          // Magic
        420 => &["storage"],        // Storage
        421 => &["library"],        // API and Library
        422 => &["adventure"],      // Adventure and RPG
        423 => &["utility"],        // Map and Information
        424 => &["decoration"],     // Cosmetic
        434 => &["equipment"],      // Armor, Tools, and Weapons
        435 => &["management", "utility"], // Server Utility
        436 => &["food"],           // Food
        5191 | 6821 => &["utility"], // Utility & QoL, Bug Fixes
        6814 => &["optimization"],  // Performance
        // Resource packs
        393 => &["16x"],
        394 => &["32x"],
        395 => &["64x"],
        396 => &["128x"],
        397 => &["256x"],
        398 => &["512x+"],
        399 | 401 | 402 => &["themed"], // Steampunk, Modern, Medieval
        400 => &["realistic"],          // Photo Realistic
        403 => &["vanilla-like"],       // Traditional
        4465 | 6946 => &["modded"],     // Mod Support (resource and data packs)
        5244 => &["fonts"],             // Font Packs
        // Shaders
        6553 => &["realistic"],
        6554 | 6949 => &["fantasy"], // Fantasy (shaders and data packs)
        6555 => &["vanilla-like"],
        // Data packs
        6948 => &["adventure"],
        6950 => &["library"],
        6951 => &["technology"],
        6952 => &["magic"],
        6953 => &["utility"],
        _ => &[],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tags(tags: &[Ustr]) -> Vec<&str> {
        tags.iter().map(|tag| tag.as_str()).collect()
    }

    fn library() -> ProjectTags {
        ProjectTags {
            main: Arc::from([Ustr::from("library")]),
            extra: Arc::from([]),
        }
    }

    #[test]
    fn modrinth_featured_categories_are_the_main_ones() {
        // Multiverse-Core, as Modrinth describes it
        let project: ModrinthProjectTags = serde_json::from_str(
            r#"{"id":"3wmN97b8","categories":["management","transportation","worldgen"],
                "additional_categories":["library","storage","worldgen"]}"#,
        )
        .unwrap();
        let project = modrinth_project_tags(project);
        assert_eq!(tags(&project.main), ["management", "transportation", "worldgen"]);
        assert_eq!(tags(&project.extra), ["library", "storage"]);

        let bare: ModrinthProjectTags = serde_json::from_str(r#"{"id":"abc"}"#).unwrap();
        assert!(modrinth_project_tags(bare).is_empty());
    }

    #[test]
    fn curseforge_categories_become_modrinth_tags() {
        // Just Enough Items, as CurseForge describes it
        let jei: CurseforgeModTags =
            serde_json::from_str(r#"{"id":238222,"primaryCategoryId":423,"categories":[{"id":423},{"id":421}]}"#)
                .unwrap();
        let jei = curseforge_mod_tags(&jei);
        assert_eq!(tags(&jei.main), ["utility"]);
        assert_eq!(tags(&jei.extra), ["library"]);

        // Miscellaneous (425) has no match, Server Utility gives two, and without a primary
        // category every category is a main one
        let project: CurseforgeModTags =
            serde_json::from_str(r#"{"id":1,"categories":[{"id":421},{"id":425},{"id":435}]}"#).unwrap();
        let project = curseforge_mod_tags(&project);
        assert_eq!(tags(&project.main), ["library", "management", "utility"]);
        assert!(project.extra.is_empty());

        let unknown: CurseforgeModTags = serde_json::from_str(r#"{"id":1,"categories":[{"id":999999}]}"#).unwrap();
        assert!(curseforge_mod_tags(&unknown).is_empty());
    }

    #[test]
    fn every_mapped_tag_is_a_modrinth_category() {
        let known = [
            "management",
            "social",
            "library",
            "economy",
            "utility",
            "game-mechanics",
            "worldgen",
            "adventure",
            "transportation",
            "mobs",
            "technology",
            "magic",
            "storage",
            "decoration",
            "equipment",
            "food",
            "optimization",
            "16x",
            "32x",
            "64x",
            "128x",
            "256x",
            "512x+",
            "themed",
            "realistic",
            "vanilla-like",
            "modded",
            "fonts",
            "fantasy",
        ];
        for id in 0..12000 {
            for tag in curseforge_tags(id) {
                assert!(known.contains(tag), "{tag} from CurseForge category {id}");
            }
        }
    }

    #[test]
    fn projects_are_asked_about_once_then_again_when_old() {
        let mut inner = Inner::default();
        let key: Arc<str> = "modrinth:abc".into();
        let now = 1_000_000_000;

        assert_eq!(inner.claim([key.clone(), key.clone()], now), [key.clone()]);
        assert!(inner.claim([key.clone()], now).is_empty(), "already being asked about");

        // A failed lookup can be tried again on the next load
        assert!(!inner.store(Vec::new(), &[key.clone()], now));
        assert_eq!(inner.claim([key.clone()], now), [key.clone()]);

        assert!(inner.store(vec![(key.clone(), library())], &[], now));
        assert_eq!(inner.snapshot[&key], library());
        inner.attempted.clear(); // a new session
        assert!(inner.claim([key.clone()], now + 60).is_empty(), "still fresh");
        assert_eq!(inner.claim([key.clone()], now + REFRESH.as_secs()), [key.clone()]);

        // The same answer again isn't a change, and projects with no tags stay out of the snapshot
        assert!(!inner.store(vec![(key.clone(), library())], &[], now));
        let empty: Arc<str> = "curseforge:1".into();
        assert!(inner.store(vec![(empty.clone(), ProjectTags::default())], &[], now));
        assert!(!inner.snapshot.contains_key(&empty));
        assert!(inner.claim([empty], now).is_empty(), "known to have no tags");
    }

    #[test]
    fn stored_tags_survive_a_restart() {
        let dir = std::env::temp_dir().join(format!("pandora-project-tags-{}", std::process::id()));
        let store = ContentTagStore::load(&dir);
        store.inner.lock().store(vec![("modrinth:abc".into(), library())], &[], 5);
        store.save();

        let reloaded = ContentTagStore::load(&dir);
        _ = std::fs::remove_dir_all(&dir);
        assert_eq!(reloaded.snapshot()["modrinth:abc"], library());
        assert_eq!(reloaded.inner.lock().entries["modrinth:abc"].checked, 5);
    }
}
