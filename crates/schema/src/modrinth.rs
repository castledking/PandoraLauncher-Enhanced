use std::sync::Arc;

use serde::{Deserialize, Serialize};
use strum::EnumIter;
use ustr::Ustr;

use crate::loader::Loader;

pub const MODRINTH_SEARCH_URL: &str = "https://api.modrinth.com/v2/search";

#[derive(Debug, Clone, Hash, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct ModrinthSearchRequest {
    pub query: Option<Arc<str>>,
    pub facets: Option<Arc<str>>,
    pub index: ModrinthSearchIndex,
    pub offset: usize,
    pub limit: usize,
}

#[derive(Debug, Clone, Hash, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct ModrinthProjectVersionsRequest {
    pub project_id: Arc<str>,
    pub game_versions: Option<Arc<[Arc<str>]>>,
    pub loaders: Option<Arc<[ModrinthLoader]>>,
}

#[derive(Debug, Clone, Hash, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct ModrinthChangelogRequest {
    pub version_id: Arc<str>,
}

#[derive(Default, Debug, Copy, Clone, Hash, PartialEq, Eq, PartialOrd, Ord, Serialize, EnumIter)]
#[serde(rename_all = "lowercase")]
pub enum ModrinthSearchIndex {
    #[default]
    Relevance,
    Downloads,
    Follows,
    Newest,
    Updated,
}

impl ModrinthSearchIndex {
    pub fn as_str(&self) -> &'static str {
        match self {
            ModrinthSearchIndex::Relevance => "relevance",
            ModrinthSearchIndex::Downloads => "downloads",
            ModrinthSearchIndex::Follows => "follows",
            ModrinthSearchIndex::Newest => "newest",
            ModrinthSearchIndex::Updated => "updated",
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct ModrinthSearchResult {
    pub hits: Arc<[ModrinthHit]>,
    pub offset: usize,
    pub limit: usize,
    pub total_hits: usize,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ModrinthHit {
    pub slug: Option<Arc<str>>,
    pub title: Option<Arc<str>>,
    pub description: Option<Arc<str>>,
    /// Full project tags, including secondary categories and loaders omitted from the badges.
    pub categories: Option<Arc<[Ustr]>>,
    pub client_side: Option<ModrinthSideRequirement>,
    pub server_side: Option<ModrinthSideRequirement>,
    pub environment: Option<Arc<[ModrinthEnvironment]>>,
    pub project_type: ModrinthProjectType,
    pub downloads: u64,
    pub icon_url: Option<Arc<str>>,
    // pub color: Option<u32>,
    // pub thread_id: Option<Arc<str>>,
    // pub monetization_status: Option<ModrinthMonetizationStatus>,
    pub project_id: Arc<str>,
    pub author: Arc<str>,
    pub display_categories: Option<Arc<[Ustr]>>,
    // pub versions: Arc<[Arc<str>]>,
    // pub follows: usize,
    // pub date_created: DateTime<Utc>,
    // pub date_modified: DateTime<Utc>,
    // pub latest_version: Option<Arc<str>>,
    // pub license: Arc<str>,
    // pub gallery: Option<Arc<[Arc<str>]>>,
    // pub featured_gallery: Option<Arc<str>>,
}

#[derive(PartialEq, Eq, Debug, Copy, Clone, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ModrinthSideRequirement {
    Required,
    Optional,
    Unsupported,
    #[serde(other)]
    Unknown,
}

#[derive(PartialEq, Eq, Debug, Copy, Clone, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ModrinthEnvironment {
    ClientAndServer,
    ClientOnly,
    ClientOnlyServerOptional,
    SingleplayerOnly,
    ServerOnly,
    ServerOnlyClientOptional,
    DedicatedServerOnly,
    ClientOrServer,
    ClientOrServerPrefersBoth,
    #[serde(other)]
    Unknown,
}

impl ModrinthEnvironment {
    pub fn as_str(self) -> &'static str {
        match self {
            ModrinthEnvironment::ClientAndServer => "client_and_server",
            ModrinthEnvironment::ClientOnly => "client_only",
            ModrinthEnvironment::ClientOnlyServerOptional => "client_only_server_optional",
            ModrinthEnvironment::SingleplayerOnly => "singleplayer_only",
            ModrinthEnvironment::ServerOnly => "server_only",
            ModrinthEnvironment::ServerOnlyClientOptional => "server_only_client_optional",
            ModrinthEnvironment::DedicatedServerOnly => "dedicated_server_only",
            ModrinthEnvironment::ClientOrServer => "client_or_server",
            ModrinthEnvironment::ClientOrServerPrefersBoth => "client_or_server_prefers_both",
            ModrinthEnvironment::Unknown => "unknown",
        }
    }
}

#[derive(Default, Debug, Copy, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ModrinthProjectType {
    Mod,
    Plugin,
    Modpack,
    Resourcepack,
    Shader,
    Datapack,
    #[serde(other)]
    #[default]
    Other,
}

impl ModrinthProjectType {
    pub fn as_str(self) -> &'static str {
        match self {
            ModrinthProjectType::Mod => "mod",
            ModrinthProjectType::Plugin => "plugin",
            ModrinthProjectType::Modpack => "modpack",
            ModrinthProjectType::Resourcepack => "resourcepack",
            ModrinthProjectType::Shader => "shader",
            ModrinthProjectType::Datapack => "datapack",
            ModrinthProjectType::Other => "other",
        }
    }

    pub fn mod_or_modpack(self) -> bool {
        match self {
            Self::Mod | Self::Modpack => true,
            _ => false,
        }
    }

    /// Mods, plugins and modpacks are the project types that are tied to a mod loader, and so the
    /// only ones the search can filter by game version or loader.
    pub fn has_loader_and_version(self) -> bool {
        match self {
            Self::Mod | Self::Plugin | Self::Modpack => true,
            _ => false,
        }
    }

    /// Modpacks are described purely by categories on Modrinth and carry no `loaders`, so their
    /// loader facet has to go through `categories` instead.
    pub fn loader_facet_uses_categories(self) -> bool {
        self == Self::Modpack
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct ModrinthProjectVersionsResult(pub Arc<[ModrinthProjectVersion]>);

#[derive(Debug, Clone, Deserialize)]
pub struct ModrinthChangelogResult {
    pub changelog: Option<Arc<str>>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ModrinthProjectVersion {
    pub game_versions: Option<Arc<[Ustr]>>,
    pub loaders: Option<Arc<[ModrinthLoader]>>,
    pub id: Arc<str>,
    pub project_id: Arc<str>,
    pub name: Option<Arc<str>>,
    pub version_number: Option<Arc<str>>,
    pub date_published: Option<Arc<str>>,
    pub dependencies: Option<Vec<ModrinthDependency>>,
    pub version_type: Option<ModrinthVersionType>,
    pub status: Option<ModrinthVersionStatus>,
    pub files: Arc<[ModrinthFile]>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ModrinthDependency {
    pub version_id: Option<Arc<str>>,
    pub project_id: Option<Arc<str>>,
    pub file_name: Option<Arc<str>>,
    pub dependency_type: ModrinthDependencyType,
}

#[derive(PartialEq, Eq, Debug, Copy, Clone, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ModrinthDependencyType {
    Required,
    Optional,
    Incompatible,
    Embedded,
}

#[derive(enumset::EnumSetType, Debug, Deserialize, Serialize, Hash, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
pub enum ModrinthLoader {
    // Mods
    Fabric,
    Forge,
    NeoForge,
    Babric,
    Ornithe,
    #[serde(rename = "legacy-fabric")]
    LegacyFabric,
    // Resourcepacks
    Minecraft,
    // Shaders
    Iris,
    Optifine,
    Canvas,
    // Datapacks
    Datapack,
    // Plugins
    Paper,
    Spigot,
    Bukkit,
    Purpur,
    Folia,
    // Other
    #[serde(other)]
    Unknown,
}

impl ModrinthLoader {
    pub fn install_directory(self) -> Option<&'static str> {
        match self {
            ModrinthLoader::Fabric
            | ModrinthLoader::Forge
            | ModrinthLoader::NeoForge
            | ModrinthLoader::Babric
            | ModrinthLoader::Ornithe
            | ModrinthLoader::LegacyFabric => Some("mods"),
            ModrinthLoader::Minecraft => Some("resourcepacks"),
            ModrinthLoader::Iris | ModrinthLoader::Optifine => Some("shaderpacks"),
            ModrinthLoader::Canvas => Some("resourcepacks"),
            // Where a client instance keeps datapacks, as the Modrinth App does; a server's are
            // moved into its world when installed
            ModrinthLoader::Datapack => Some("datapacks"),
            ModrinthLoader::Paper
            | ModrinthLoader::Spigot
            | ModrinthLoader::Bukkit
            | ModrinthLoader::Purpur
            | ModrinthLoader::Folia => Some("plugins"),
            ModrinthLoader::Unknown => None,
        }
    }

    pub fn pretty_name(self) -> &'static str {
        match self {
            Self::Fabric => "Fabric",
            Self::Forge => "Forge",
            Self::NeoForge => "NeoForge",
            Self::Babric => "Babric",
            Self::Ornithe => "Ornithe",
            Self::LegacyFabric => "Legacy Fabric",
            Self::Minecraft => "Minecraft",
            Self::Iris => "Iris",
            Self::Optifine => "Optifine",
            Self::Canvas => "Canvas",
            Self::Datapack => "Datapack",
            Self::Paper => "Paper",
            Self::Spigot => "Spigot",
            Self::Bukkit => "Bukkit",
            Self::Purpur => "Purpur",
            Self::Folia => "Folia",
            Self::Unknown => "Unknown",
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::Fabric => "fabric",
            Self::Forge => "forge",
            Self::NeoForge => "neoforge",
            Self::Babric => "babric",
            Self::Ornithe => "ornithe",
            Self::LegacyFabric => "legacy-fabric",
            Self::Minecraft => "minecraft",
            Self::Iris => "iris",
            Self::Optifine => "optifine",
            Self::Canvas => "canvas",
            Self::Datapack => "datapack",
            Self::Paper => "paper",
            Self::Spigot => "spigot",
            Self::Bukkit => "bukkit",
            Self::Purpur => "purpur",
            Self::Folia => "folia",
            Self::Unknown => "unknown",
        }
    }

    pub fn from_name(str: &str) -> Self {
        match str {
            "Fabric" | "fabric" => Self::Fabric,
            "Forge" | "forge" => Self::Forge,
            "NeoForge" | "neoforge" => Self::NeoForge,
            "Babric" | "babric" => Self::Babric,
            "Ornithe" | "ornithe" => Self::Ornithe,
            "Legacy Fabric" | "legacy-fabric" => Self::LegacyFabric,
            "Minecraft" | "minecraft" => Self::Minecraft,
            "Iris" | "iris" => Self::Iris,
            "Optifine" | "optifine" => Self::Optifine,
            "Canvas" | "canvas" => Self::Canvas,
            "Datapack" | "datapack" => Self::Datapack,
            "Paper" | "paper" => Self::Paper,
            "Spigot" | "spigot" => Self::Spigot,
            "Bukkit" | "bukkit" => Self::Bukkit,
            "Purpur" | "purpur" => Self::Purpur,
            "Folia" | "folia" => Self::Folia,
            _ => Self::Unknown,
        }
    }

    pub fn as_pandora(self) -> Option<Loader> {
        match self {
            ModrinthLoader::Fabric => Some(Loader::Fabric),
            ModrinthLoader::Forge => Some(Loader::Forge),
            ModrinthLoader::NeoForge => Some(Loader::NeoForge),
            ModrinthLoader::Babric => Some(Loader::Babric),
            ModrinthLoader::Ornithe => Some(Loader::OrnitheFabric),
            ModrinthLoader::LegacyFabric => Some(Loader::LegacyFabric),
            ModrinthLoader::Minecraft => None,
            ModrinthLoader::Iris => None,
            ModrinthLoader::Optifine => None,
            ModrinthLoader::Canvas => None,
            ModrinthLoader::Datapack => None,
            ModrinthLoader::Paper | ModrinthLoader::Spigot | ModrinthLoader::Bukkit | ModrinthLoader::Purpur => {
                Some(Loader::Paper)
            },
            // Folia-only plugins can't run on a Paper server
            ModrinthLoader::Folia => None,
            ModrinthLoader::Unknown => None,
        }
    }
}

#[derive(Debug, Copy, Clone, Deserialize, Serialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum ModrinthVersionType {
    Release,
    Beta,
    Alpha,
    #[serde(other)]
    Other,
}

#[derive(Debug, Copy, Clone, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ModrinthVersionStatus {
    Listed,
    Archived,
    Draft,
    Unlisted,
    Scheduled,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ModrinthFile {
    pub hashes: ModrinthHashes,
    pub url: Arc<str>,
    pub filename: Arc<str>,
    pub primary: bool,
    pub size: usize,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ModrinthHashes {
    pub sha1: Arc<str>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha512: Option<Arc<str>>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ModrinthVersionFileUpdateResult(pub ModrinthProjectVersion);

#[derive(Debug, Clone, Hash, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct ModrinthVersionsFromHashesRequest {
    pub hashes: Arc<[Arc<str>]>,
    pub algorithm: Arc<str>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ModrinthVersionsFromHashesResponse(pub std::collections::HashMap<Arc<str>, Option<ModrinthProjectVersion>>);

#[derive(Debug, Clone, Hash, PartialEq, Eq, Serialize)]
pub struct ModrinthProjectsRequest {
    pub ids: Arc<[Arc<str>]>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ModrinthProjectsResponse(pub Arc<[ModrinthProjectResult]>);

pub const MODRINTH_PROJECT_URL: &str = "https://api.modrinth.com/v2/project";

#[derive(Debug, Clone, Hash, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct ModrinthProjectRequest {
    pub project_id: Arc<str>,
}

/// A project's content disclosures, from `/v3/project/{id}/disclosures`.
#[derive(Debug, Clone, Hash, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct ModrinthDisclosuresRequest {
    pub project_id: Arc<str>,
}

/// What a project discloses about itself before anyone downloads it: advertising, paid features,
/// telemetry, generative AI and so on. Modrinth shows these in the Details panel of a project page.
#[derive(Debug, Clone, Deserialize)]
pub struct ModrinthDisclosuresResult {
    #[serde(default)]
    pub disclosures: Vec<ModrinthDisclosure>,
}

impl ModrinthDisclosuresResult {
    /// The disclosures the project still makes. One its creator removed stays in the list with a
    /// deletion time.
    pub fn active(&self) -> impl Iterator<Item = &ModrinthDisclosureKind> {
        self.disclosures
            .iter()
            .filter(|disclosure| disclosure.deleted_at.is_none())
            .map(|disclosure| &disclosure.kind)
            .filter(|kind| !matches!(kind, ModrinthDisclosureKind::Unknown))
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct ModrinthDisclosure {
    #[serde(flatten)]
    pub kind: ModrinthDisclosureKind,
    #[serde(default)]
    pub deleted_at: Option<Arc<str>>,
}

/// The kinds of disclosure, with whatever detail the creator gave. Free-form values such as the
/// telemetry consent are kept as strings, so that one Modrinth adds later doesn't stop the rest of
/// the list from loading.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ModrinthDisclosureKind {
    AiContent {
        #[serde(default)]
        note: Option<Arc<str>>,
        /// Any of `code`, `assets` and `text`.
        #[serde(default)]
        uses: Vec<Arc<str>>,
    },
    AiFunctionality {
        #[serde(default)]
        note: Option<Arc<str>>,
    },
    Advertisements {
        #[serde(default)]
        note: Option<Arc<str>>,
    },
    EpilepsyTriggers {
        #[serde(default)]
        note: Option<Arc<str>>,
    },
    SystemInteractions {
        #[serde(default)]
        note: Option<Arc<str>>,
        #[serde(default)]
        interactions: Vec<Arc<str>>,
    },
    Telemetry {
        /// `opt_in`, `opt_out` or `always_active`.
        #[serde(default)]
        consent: Option<Arc<str>>,
        #[serde(default)]
        data_collected: Vec<Arc<str>>,
    },
    DerivativeWork {
        #[serde(default)]
        sources: Vec<ModrinthDerivativeSource>,
    },
    PaidFeatures {
        #[serde(default)]
        features: Vec<Arc<str>>,
    },
    Archived {
        #[serde(default)]
        note: Option<Arc<str>>,
    },
    /// A kind this launcher doesn't know yet.
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ModrinthDerivativeSource {
    pub label: Arc<str>,
    #[serde(default)]
    pub link: Option<Arc<str>>,
    #[serde(default)]
    pub note: Option<Arc<str>>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ModrinthProjectResult {
    pub id: Arc<str>,
    pub slug: Option<Arc<str>>,
    pub title: Option<Arc<str>>,
    pub description: Option<Arc<str>>,
    pub body: Option<Arc<str>>,
    pub project_type: ModrinthProjectType,
    pub downloads: u64,
    pub followers: usize,
    pub icon_url: Option<Arc<str>>,
    pub client_side: Option<ModrinthSideRequirement>,
    pub server_side: Option<ModrinthSideRequirement>,
    pub environment: Option<Arc<[ModrinthEnvironment]>>,
    pub categories: Option<Arc<[ustr::Ustr]>>,
    pub additional_categories: Option<Arc<[ustr::Ustr]>>,
    pub game_versions: Option<Arc<[Arc<str>]>>,
    pub loaders: Option<Arc<[ModrinthLoader]>>,
    pub license: Option<ModrinthLicense>,
    pub source_url: Option<Arc<str>>,
    pub issues_url: Option<Arc<str>>,
    pub wiki_url: Option<Arc<str>>,
    pub discord_url: Option<Arc<str>>,
    pub gallery: Option<Arc<[ModrinthGalleryImage]>>,
    pub published: Option<Arc<str>>,
    pub updated: Option<Arc<str>>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ModrinthLicense {
    pub id: Arc<str>,
    pub name: Arc<str>,
    pub url: Option<Arc<str>>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ModrinthGalleryImage {
    pub url: Arc<str>,
    pub featured: bool,
    pub title: Option<Arc<str>>,
    pub description: Option<Arc<str>>,
}

#[cfg(test)]
mod disclosure_tests {
    use super::{ModrinthDisclosureKind, ModrinthDisclosuresResult};

    #[test]
    fn reads_disclosures_and_skips_removed_and_unknown_ones() {
        // Essential's, as the API answered it, plus a removed one and a kind from the future
        let json = r#"{"disclosures":[
            {"type":"advertisements","note":"A list of featured servers is visible in the multiplayer menu","updated_at":"2026-08-13T16:36:47Z"},
            {"type":"paid_features","features":["Optional cosmetics are available for purchase"],"updated_at":"2026-08-13T16:34:31Z"},
            {"type":"telemetry","consent":"opt_out","data_collected":["https://essential.gg/privacy-policy"],"updated_at":"2026-08-13T16:29:52Z"},
            {"type":"archived","note":null,"updated_at":"2026-08-13T16:29:52Z","deleted_at":"2026-09-01T00:00:00Z"},
            {"type":"something_new","whatever":1,"updated_at":"2026-08-13T16:29:52Z"}
        ]}"#;
        let result: ModrinthDisclosuresResult = serde_json::from_str(json).unwrap();
        let active: Vec<_> = result.active().collect();
        assert_eq!(active.len(), 3);
        assert!(matches!(active[0], ModrinthDisclosureKind::Advertisements { note: Some(_) }));
        assert!(matches!(active[1], ModrinthDisclosureKind::PaidFeatures { features } if features.len() == 1));
        assert!(
            matches!(active[2], ModrinthDisclosureKind::Telemetry { consent: Some(consent), .. } if &**consent == "opt_out")
        );
    }
}
