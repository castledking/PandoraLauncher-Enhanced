//! Stable identities used by the global content-label settings, shared with modpack children,
//! and the site tags that label content automatically.

use std::{collections::HashMap, sync::Arc};

use schema::content::ContentSource;
use serde::{Deserialize, Serialize};
use ustr::Ustr;

use crate::instance::{ContentFolder, ContentSummary, ContentType, ModpackFile};

/// Project IDs and native mod/plugin IDs survive filename and version changes. Names and exact
/// filenames are only fallbacks for manual files without an identity; never guess by stripping
/// version-looking digits, which could match an unrelated file.
pub fn global_content_keys(
    folder: ContentFolder,
    source: &ContentSource,
    summary: Option<&ContentSummary>,
    filename: &str,
) -> Vec<Arc<str>> {
    let folder = folder.folder_name();
    let mut keys = Vec::new();
    match source {
        ContentSource::ModrinthProject { project_id } => keys.push(format!("{folder}:modrinth:{project_id}").into()),
        ContentSource::CurseforgeProject { project_id } => {
            keys.push(format!("{folder}:curseforge:{project_id}").into())
        },
        _ => {},
    }
    if let Some(id) = summary
        .and_then(|summary| summary.id.as_deref())
        .map(str::trim)
        .filter(|id| !id.is_empty())
    {
        keys.push(format!("{folder}:id:{}", id.to_lowercase()).into());
    }
    if keys.is_empty() {
        if let Some(name) = summary
            .and_then(|summary| summary.name.as_deref())
            .map(str::trim)
            .filter(|name| !name.is_empty())
        {
            keys.push(format!("{folder}:name:{}", name.to_lowercase()).into());
        } else {
            let filename = filename.strip_suffix(".disabled").unwrap_or(filename);
            let filename = filename.rsplit('/').next().unwrap_or(filename);
            keys.push(format!("{folder}:file:{filename}").into());
        }
    }
    keys
}

/// What Modrinth or CurseForge says about each project, keyed by [`project_tag_key`]: its tags, and
/// who made it. A project the site doesn't know isn't in it.
pub type ContentTags = HashMap<Arc<str>, ProjectTags>;

/// A project's tags: Modrinth's category ids, such as `library` or `worldgen`, with CurseForge's
/// categories translated into them. Also who made the project, for content whose own files don't
/// say.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectTags {
    /// What the project is mainly about: Modrinth's featured categories, or CurseForge's primary
    /// one.
    #[serde(default)]
    pub main: Arc<[Ustr]>,
    /// The rest. Plugins often list `library` here just for having an API.
    #[serde(default)]
    pub extra: Arc<[Ustr]>,
    /// The organization that publishes a Modrinth project, or else its team with the owner first;
    /// a CurseForge project's authors.
    #[serde(default)]
    pub creators: Arc<[Arc<str>]>,
}

impl ProjectTags {
    /// Whether the site said nothing about the project.
    pub fn is_empty(&self) -> bool {
        self.main.is_empty() && self.extra.is_empty() && self.creators.is_empty()
    }

    pub fn has_tags(&self) -> bool {
        !self.main.is_empty() || !self.extra.is_empty()
    }
}

/// The key a project's tags are kept under: `modrinth:<project id>` or `curseforge:<project id>`.
/// Content that isn't linked to either site has none.
pub fn project_tag_key(source: &ContentSource) -> Option<Arc<str>> {
    match source {
        ContentSource::ModrinthProject { project_id } => Some(format!("modrinth:{project_id}").into()),
        ContentSource::CurseforgeProject { project_id } => Some(format!("curseforge:{project_id}").into()),
        _ => None,
    }
}

/// The [`project_tag_key`] a global label key such as `mods:modrinth:AANobbMI` was made from.
pub fn project_tag_key_of_global_key(key: &str) -> Option<Arc<str>> {
    let (_, rest) = key.split_once(':')?;
    (rest.starts_with("modrinth:") || rest.starts_with("curseforge:")).then(|| rest.into())
}

pub fn modpack_file_source(parent: &ContentSummary, file: &ModpackFile) -> ContentSource {
    match (&parent.extra, &file.project_id) {
        (ContentType::ModrinthModpack { .. }, Some(project_id)) => ContentSource::ModrinthProject {
            project_id: project_id.clone(),
        },
        (ContentType::CurseforgeModpack { .. }, Some(project_id)) => project_id
            .parse()
            .ok()
            .map(|project_id| ContentSource::CurseforgeProject { project_id })
            .unwrap_or_default(),
        _ => ContentSource::Manual,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        instance::{ModpackFilePath, ModpackFileSource, UNKNOWN_CONTENT_SUMMARY},
        safe_path::SafePath,
    };

    #[test]
    fn tag_keys_name_the_site_and_project() {
        let modrinth = ContentSource::ModrinthProject {
            project_id: "AANobbMI".into(),
        };
        let curseforge = ContentSource::CurseforgeProject { project_id: 238222 };
        assert_eq!(project_tag_key(&modrinth).as_deref(), Some("modrinth:AANobbMI"));
        assert_eq!(project_tag_key(&curseforge).as_deref(), Some("curseforge:238222"));
        assert_eq!(project_tag_key(&ContentSource::Manual), None);

        // A global label's key leads back to the same project
        let keys = global_content_keys(ContentFolder::Plugins, &modrinth, None, "plugin.jar");
        assert_eq!(project_tag_key_of_global_key(&keys[0]).as_deref(), Some("modrinth:AANobbMI"));
        assert_eq!(project_tag_key_of_global_key("mods:id:sodium"), None);
        assert_eq!(project_tag_key_of_global_key("mods:file:modrinth:x.jar"), None);
    }

    #[test]
    fn identity_survives_versions_disabled_state_and_manual_installation() {
        let mut old = (**UNKNOWN_CONTENT_SUMMARY).clone();
        old.id = Some("sodium".into());
        old.version_str = "0.6".into();
        let mut new = old.clone();
        new.version_str = "0.7".into();
        let source = ContentSource::ModrinthProject {
            project_id: "AANobbMI".into(),
        };
        let a = global_content_keys(ContentFolder::Mods, &source, Some(&old), "sodium-0.6.jar");
        let b = global_content_keys(ContentFolder::Mods, &source, Some(&new), "sodium-0.7.jar.disabled");
        assert_eq!(a, b);
        let manual = global_content_keys(ContentFolder::Mods, &ContentSource::Manual, Some(&new), "renamed.jar");
        assert!(manual.iter().any(|key| a.contains(key)));
        let plugin = global_content_keys(ContentFolder::Plugins, &source, Some(&new), "sodium.jar");
        assert!(plugin.iter().all(|key| !a.contains(key)));
    }

    #[test]
    fn modpack_resource_pack_matches_standalone_project_before_download() {
        let mut pack = (**UNKNOWN_CONTENT_SUMMARY).clone();
        pack.extra = ContentType::ModrinthModpack {
            files: Arc::new([]),
            dependencies: Default::default(),
        };
        let file = ModpackFile {
            source: ModpackFileSource::DownloadUrl {
                url: "https://example.com/pack.zip".into(),
                size: 1,
            },
            path: ModpackFilePath::Path(SafePath::new("resourcepacks/pack-1.zip").unwrap()),
            hash: [0; 20],
            summary: None,
            default_disabled: false,
            disabled_third_party_downloads: false,
            project_id: Some("pack-project".into()),
        };
        let child = global_content_keys(
            ContentFolder::ResourcePacks,
            &modpack_file_source(&pack, &file),
            None,
            file.path.as_str(),
        );
        let standalone = global_content_keys(
            ContentFolder::ResourcePacks,
            &ContentSource::ModrinthProject {
                project_id: "pack-project".into(),
            },
            None,
            "pack-2.zip.disabled",
        );
        assert_eq!(child, standalone);
    }

    #[test]
    fn unidentified_files_use_exact_names_without_guessing_versions() {
        let keys = |filename: &str| global_content_keys(ContentFolder::Shaders, &ContentSource::Manual, None, filename);
        assert_eq!(keys("shaderpacks/Shader2.zip"), keys("Shader2.zip.disabled"));
        assert_ne!(keys("Shader2.zip"), keys("Shader3.zip"));
        assert_ne!(
            keys("Shader2.zip"),
            global_content_keys(ContentFolder::ResourcePacks, &ContentSource::Manual, None, "Shader2.zip")
        );
    }
}
