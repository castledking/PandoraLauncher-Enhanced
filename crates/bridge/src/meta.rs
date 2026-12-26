use std::sync::Arc;

use schema::{
    curseforge::{
        CurseforgeChangelogRequest, CurseforgeChangelogResult, CurseforgeGetModFilesRequest,
        CurseforgeGetModFilesResult, CurseforgeSearchRequest, CurseforgeSearchResult,
    },
    fabric_loader_manifest::FabricLoaderManifest,
    fabric_meta::FabricGameVersions,
    forge::{ForgeMavenManifest, NeoforgeMavenManifest},
    loader::Loader,
    modrinth::{
        ModrinthChangelogRequest, ModrinthChangelogResult, ModrinthProjectRequest, ModrinthProjectResult,
        ModrinthProjectVersionsRequest, ModrinthProjectVersionsResult, ModrinthSearchRequest, ModrinthSearchResult,
    },
    version_manifest::MinecraftVersionManifest,
};

#[derive(Debug, Clone, Hash, PartialEq, Eq, PartialOrd, Ord)]
pub enum MetadataRequest {
    MinecraftVersionManifest,
    /// The versions of a loader built on Fabric Loader.
    FabricLoaderManifest(Loader),
    /// The Minecraft versions such a loader is for.
    FabricGameVersions(Loader),
    ForgeMavenManifest,
    NeoforgeMavenManifest,
    ModrinthSearch(ModrinthSearchRequest),
    ModrinthProjectVersions(ModrinthProjectVersionsRequest),
    ModrinthProject(ModrinthProjectRequest),
    ModrinthChangelog(ModrinthChangelogRequest),
    CurseforgeSearch(CurseforgeSearchRequest),
    CurseforgeGetModFiles(CurseforgeGetModFilesRequest),
    CurseforgeChangelog(CurseforgeChangelogRequest),
    ModrinthDisclosures(schema::modrinth::ModrinthDisclosuresRequest),
    CurseforgeMod(schema::curseforge::CurseforgeModRequest),
    CurseforgeDescription(schema::curseforge::CurseforgeDescriptionRequest),
}

#[derive(Debug)]
pub enum MetadataResult {
    MinecraftVersionManifest(Arc<MinecraftVersionManifest>),
    FabricLoaderManifest(Arc<FabricLoaderManifest>),
    FabricGameVersions(Arc<FabricGameVersions>),
    ForgeMavenManifest(Arc<ForgeMavenManifest>),
    NeoforgeMavenManifest(Arc<NeoforgeMavenManifest>),
    ModrinthSearchResult(Arc<ModrinthSearchResult>),
    ModrinthProjectVersionsResult(Arc<ModrinthProjectVersionsResult>),
    ModrinthProjectResult(Arc<ModrinthProjectResult>),
    ModrinthChangelogResult(Arc<ModrinthChangelogResult>),
    CurseforgeSearchResult(Arc<CurseforgeSearchResult>),
    CurseforgeGetModFilesResult(Arc<CurseforgeGetModFilesResult>),
    CurseforgeChangelogResult(Arc<CurseforgeChangelogResult>),
    ModrinthDisclosuresResult(Arc<schema::modrinth::ModrinthDisclosuresResult>),
    CurseforgeModResult(Arc<schema::curseforge::CurseforgeModResult>),
    CurseforgeDescriptionResult(Arc<schema::curseforge::CurseforgeDescriptionResult>),
}
