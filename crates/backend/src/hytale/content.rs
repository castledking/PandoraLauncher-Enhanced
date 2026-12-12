//! Hytale mods from CurseForge and Modtale: finding them, installing them into a server, and
//! finding newer files for the ones installed.
//!
//! A project's file is picked for the server's version the way each site labels files. CurseForge
//! labels them with the server's minor version (`0.8` for 0.8.1). Modtale labels them with full
//! server versions, which are matched on that same minor version. A project with no file for the
//! server's version gets its newest file, and the mods list flags it if its manifest asks for
//! another version. Releases come before betas and alphas.
//!
//! CurseForge recognises files by fingerprint, so mods added by hand are checked for updates too.
//! Modtale gives no hashes, so Pandora records which files it installed from where, in
//! [`ORIGINS_FILE`] beside the server's record. Each record keeps the file's size and SHA-1, so a
//! file swapped by hand isn't taken for the one installed.

use std::{
    collections::BTreeMap,
    io::Write,
    path::{Path, PathBuf},
    sync::Arc,
};

use bridge::hytale::{
    HytaleContentHit, HytaleContentKind, HytaleContentQuery, HytaleContentResults, HytaleContentSort,
    HytaleContentSource, HytaleModChange, HytaleModList, HytaleModOrigin, HytaleModUpdate, HytaleServerId,
};
use futures::StreamExt;
use parking_lot::Mutex;
use schema::{
    curseforge::CURSEFORGE_API_KEY,
    hytale,
    modtale::{MODTALE_API_URL, ModtaleDownloadUrl, ModtaleProjectPage, ModtaleVersion, ModtaleVersions},
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sha1::{Digest, Sha1};

use super::mods::{self, MODS_DIR};
use crate::BackendState;

pub const CURSEFORGE_GAME_ID: u32 = 70216;
const CURSEFORGE_API_URL: &str = "https://api.curseforge.com/v1";
/// CurseForge's Hytale "Mods" class: plugins and asset packs. Its other classes are worlds,
/// prefabs, early plugins and translations, which don't go in the `mods` folder.
const CURSEFORGE_MODS_CLASS: u32 = 9137;
const PAGE_SIZE: u32 = 20;
/// Files a project has that are looked through for the best one.
const FILES_PAGE_SIZE: u32 = 50;
/// Far larger than any mod on either site. A download past it is stopped.
const DOWNLOAD_LIMIT: u64 = 1 << 30;
/// Projects looked up at once in an update check.
const LOOKUPS_AT_ONCE: usize = 6;
/// Pandora's record of where it installed a server's mods from.
pub(super) const ORIGINS_FILE: &str = "mod_origins.json";
/// Hosts each site's mods are downloaded from, and their subdomains. Modtale's downloads go on to
/// signed links to its Cloudflare R2 storage.
fn download_hosts(source: HytaleContentSource) -> &'static [&'static str] {
    match source {
        HytaleContentSource::Curseforge => &["forgecdn.net", "curseforge.com"],
        HytaleContentSource::Modtale => &["modtale.net", "r2.cloudflarestorage.com"],
    }
}

/// Keeps one change to an origins file from overwriting another.
static ORIGINS_LOCK: Mutex<()> = Mutex::new(());

#[derive(Debug, Default, Serialize, Deserialize)]
struct Origins {
    /// By file name in the `mods` folder.
    #[serde(default)]
    files: BTreeMap<String, Origin>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Origin {
    source: HytaleContentSource,
    project: Arc<str>,
    /// CurseForge's file number or Modtale's version number.
    file: Arc<str>,
    size: u64,
    sha1: String,
}

fn read_origins(root: &Path) -> Origins {
    std::fs::read(root.join(ORIGINS_FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// Reads the origins of the server in `root`, changes them, and writes them back without the
/// files no longer in `mods`.
fn change_origins(root: &Path, change: impl FnOnce(&mut Origins)) {
    let _lock = ORIGINS_LOCK.lock();
    let mut origins = read_origins(root);
    change(&mut origins);
    let mods = root.join(hytale::GAME_DIR).join(hytale::SERVER_DIR).join(MODS_DIR);
    origins.files.retain(|file_name, _| mods.join(file_name).is_file());
    let written = serde_json::to_vec_pretty(&origins)
        .map_err(std::io::Error::other)
        .and_then(|bytes| crate::fs::write_safe(&root.join(ORIGINS_FILE), &bytes));
    if let Err(err) = written {
        log::warn!("Unable to record where {}'s mods came from: {err}", root.display());
    }
}

pub(super) fn forget_origin(root: &Path, file_name: &str) {
    if read_origins(root).files.contains_key(file_name) {
        change_origins(root, |origins| _ = origins.files.remove(file_name));
    }
}

/// Fills in [`bridge::hytale::HytaleMod::origin`] for the packages Pandora knows the projects of.
/// Checked by size only, which is cheap enough to do on every listing.
pub(super) fn attach_origins(root: &Path, mods: &Path, list: &mut HytaleModList) {
    let origins = read_origins(root);
    if origins.files.is_empty() {
        return;
    }
    list.mods = list
        .mods
        .iter()
        .map(|installed| {
            let mut installed = installed.clone();
            if let Some(origin) = origins.files.get(&*installed.file_name)
                && !installed.folder
                && std::fs::metadata(mods.join(&*installed.file_name)).is_ok_and(|meta| meta.len() == origin.size)
            {
                installed.origin = Some(HytaleModOrigin {
                    source: origin.source,
                    project_id: origin.project.clone(),
                });
            }
            installed
        })
        .collect();
}

struct Hashed {
    size: u64,
    sha1: String,
    fingerprint: u32,
}

fn hash(path: &Path) -> std::io::Result<Hashed> {
    let bytes = std::fs::read(path)?;
    Ok(Hashed {
        size: bytes.len() as u64,
        sha1: hex::encode(Sha1::digest(&bytes)),
        fingerprint: schema::curseforge::fingerprint(&bytes),
    })
}

/// `0.8` for server version `0.8.1` or `0.8.0-pre.2`.
fn minor_version(version: &str) -> Option<&str> {
    let release = version.split('-').next()?.trim();
    let mut dots = release.match_indices('.').map(|(at, _)| at);
    match (dots.next(), dots.next()) {
        (Some(_), Some(second)) => Some(&release[..second]),
        (Some(_), None) => Some(release),
        _ => None,
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CurseforgeSearch {
    data: Vec<CurseforgeProject>,
    pagination: CurseforgePagination,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CurseforgePagination {
    total_count: u64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CurseforgeProject {
    id: u32,
    name: Arc<str>,
    #[serde(default)]
    slug: Option<Arc<str>>,
    #[serde(default)]
    summary: Option<Arc<str>>,
    #[serde(default)]
    download_count: u64,
    #[serde(default)]
    logo: Option<CurseforgeLogo>,
    #[serde(default)]
    authors: Vec<CurseforgeAuthor>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CurseforgeLogo {
    #[serde(default)]
    thumbnail_url: Option<Arc<str>>,
}

#[derive(Debug, Deserialize)]
struct CurseforgeAuthor {
    name: Arc<str>,
}

#[derive(Debug, Deserialize)]
struct CurseforgeFiles {
    data: Vec<CurseforgeFile>,
}

#[derive(Debug, Deserialize)]
struct CurseforgeFileResponse {
    data: CurseforgeFile,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CurseforgeFile {
    id: u32,
    mod_id: u32,
    #[serde(default)]
    display_name: Option<Arc<str>>,
    file_name: Arc<str>,
    /// 1 for a release, 2 for a beta and 3 for an alpha.
    release_type: u32,
    /// Missing when the author doesn't allow downloads outside CurseForge.
    #[serde(default)]
    download_url: Option<Arc<str>>,
    #[serde(default)]
    is_available: Option<bool>,
}

#[derive(Debug, Deserialize)]
struct CurseforgeFingerprints {
    data: CurseforgeFingerprintData,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CurseforgeFingerprintData {
    #[serde(default)]
    exact_matches: Vec<CurseforgeMatch>,
}

#[derive(Debug, Deserialize)]
struct CurseforgeMatch {
    file: CurseforgeMatchFile,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CurseforgeMatchFile {
    id: u32,
    mod_id: u32,
    file_fingerprint: u32,
}

/// The newest file, preferring releases.
fn pick_curseforge(files: &[CurseforgeFile]) -> Option<&CurseforgeFile> {
    let newest = |release_only: bool| {
        files
            .iter()
            .filter(|file| file.is_available != Some(false))
            .filter(|file| !release_only || file.release_type == 1)
            .max_by_key(|file| file.id)
    };
    newest(true).or_else(|| newest(false))
}

/// The newest version made for the server's minor version, or the newest of all when none is,
/// preferring releases.
fn pick_modtale<'a>(versions: &'a [ModtaleVersion], minor: Option<&str>) -> Option<&'a ModtaleVersion> {
    let suits = |version: &ModtaleVersion| {
        minor.is_some_and(|minor| {
            version
                .game_versions
                .iter()
                .any(|game_version| minor_version(game_version) == Some(minor))
        })
    };
    let candidates: Vec<&ModtaleVersion> = if versions.iter().any(suits) {
        versions.iter().filter(|version| suits(version)).collect()
    } else {
        versions.iter().collect()
    };
    let newest = |release_only: bool| {
        candidates
            .iter()
            .copied()
            .filter(|version| {
                !release_only
                    || version.channel.as_deref().is_none_or(|channel| channel.eq_ignore_ascii_case("RELEASE"))
            })
            .max_by(|a, b| a.release_date.cmp(&b.release_date))
    };
    newest(true).or_else(|| newest(false))
}

/// The name Modtale's file is stored under, without the UUID its CDN puts in front.
fn modtale_file_name(file_url: &str) -> &str {
    let name = file_url.rsplit('/').next().unwrap_or(file_url);
    match name.split_at_checked(37) {
        Some((prefix, rest))
            if !rest.is_empty() && prefix.ends_with('-') && uuid::Uuid::parse_str(&prefix[..36]).is_ok() =>
        {
            rest
        },
        _ => name,
    }
}

fn curseforge_project(project_id: &str) -> Result<u32, String> {
    project_id.parse().map_err(|_| "That isn't a CurseForge project".to_owned())
}

fn modtale_project(project_id: &str) -> Result<uuid::Uuid, String> {
    uuid::Uuid::parse_str(project_id).map_err(|_| "That isn't a Modtale project".to_owned())
}

/// A file picked to download.
struct Picked {
    source: HytaleContentSource,
    project: Arc<str>,
    file: Arc<str>,
    file_name: String,
    download: Download,
}

enum Download {
    Url(Arc<str>),
    Modtale {
        project: uuid::Uuid,
        version: Arc<str>,
    },
}

impl Picked {
    fn curseforge(file: &CurseforgeFile, title: &str) -> Result<Self, String> {
        let url = file.download_url.clone().ok_or_else(|| {
            format!(
                "The author of {title} only allows downloads from CurseForge's own app. Download it from its page \
                 and add it from a file."
            )
        })?;
        Ok(Self {
            source: HytaleContentSource::Curseforge,
            project: file.mod_id.to_string().into(),
            file: file.id.to_string().into(),
            file_name: file.file_name.to_string(),
            download: Download::Url(url),
        })
    }

    fn modtale(project: uuid::Uuid, version: &ModtaleVersion) -> Self {
        Self {
            source: HytaleContentSource::Modtale,
            project: project.to_string().into(),
            file: version.version_number.clone(),
            file_name: modtale_file_name(&version.file_url).to_owned(),
            download: Download::Modtale {
                project,
                version: version.version_number.clone(),
            },
        }
    }
}

/// A folder downloads are kept in until they're added, removed again afterwards.
struct Stage(PathBuf);

impl Stage {
    fn new(temp: &Path) -> Result<Self, String> {
        let dir = temp.join(format!("hytale-mod-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).map_err(|err| format!("Unable to make a folder to download into: {err}"))?;
        Ok(Self(dir))
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        _ = std::fs::remove_dir_all(&self.0);
    }
}

fn allowed_download(source: HytaleContentSource, url: &url::Url) -> bool {
    url.scheme() == "https"
        && url.host_str().is_some_and(|host| {
            download_hosts(source)
                .iter()
                .any(|allowed| host == *allowed || host.ends_with(&format!(".{allowed}")))
        })
}

fn unreachable(source: HytaleContentSource, err: reqwest::Error) -> String {
    match err.status() {
        Some(status) => format!("{} answered with {status}", source.name()),
        None => format!("Unable to reach {}: {err}", source.name()),
    }
}

async fn fetch<T: DeserializeOwned>(
    source: HytaleContentSource,
    request: reqwest::RequestBuilder,
) -> Result<T, String> {
    let response = request
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|err| unreachable(source, err))?;
    response
        .json()
        .await
        .map_err(|err| format!("{} gave an answer Pandora can't read: {err}", source.name()))
}

impl BackendState {
    fn curseforge(&self, path: &str) -> reqwest::RequestBuilder {
        self.http_client_provider
            .client()
            .get(format!("{CURSEFORGE_API_URL}{path}"))
            .header("x-api-key", CURSEFORGE_API_KEY)
    }

    fn modtale(&self, segments: &[&str]) -> reqwest::RequestBuilder {
        let mut url = url::Url::parse(MODTALE_API_URL).expect("the Modtale API URL is valid");
        url.path_segments_mut().expect("the Modtale API URL has a path").extend(segments);
        self.http_client_provider.client().get(url)
    }

    pub(crate) async fn search_hytale_content(
        &self,
        query: HytaleContentQuery,
    ) -> Result<HytaleContentResults, Arc<str>> {
        let search = query.search.trim();
        let results = match query.source {
            HytaleContentSource::Curseforge => {
                let sort_field = match query.sort {
                    HytaleContentSort::Relevance => 2,
                    HytaleContentSort::Downloads => 6,
                    HytaleContentSort::Updated => 3,
                    HytaleContentSort::Newest => 11,
                };
                let mut request = self.curseforge("/mods/search").query(&[
                    ("gameId", CURSEFORGE_GAME_ID),
                    ("classId", CURSEFORGE_MODS_CLASS),
                    ("sortField", sort_field),
                    ("index", query.page * PAGE_SIZE),
                    ("pageSize", PAGE_SIZE),
                ]);
                request = request.query(&[("sortOrder", "desc")]);
                if !search.is_empty() {
                    request = request.query(&[("searchFilter", search)]);
                }
                let found: CurseforgeSearch = fetch(query.source, request).await?;
                HytaleContentResults {
                    hits: found.data.into_iter().map(curseforge_hit).collect(),
                    total: found.pagination.total_count,
                    page_size: PAGE_SIZE,
                }
            },
            HytaleContentSource::Modtale => {
                let classification = match query.kind {
                    HytaleContentKind::Mods => "PLUGIN",
                    HytaleContentKind::DataPacks => "DATA",
                    HytaleContentKind::ArtPacks => "ART",
                };
                let sort = match query.sort {
                    HytaleContentSort::Relevance => "relevance",
                    HytaleContentSort::Downloads => "downloads",
                    HytaleContentSort::Updated => "updated",
                    HytaleContentSort::Newest => "newest",
                };
                let request = self.modtale(&["projects"]).query(&[
                    ("page", query.page.to_string().as_str()),
                    ("size", PAGE_SIZE.to_string().as_str()),
                    ("classification", classification),
                    ("sort", sort),
                    ("search", search),
                ]);
                let found: ModtaleProjectPage = fetch(query.source, request).await?;
                HytaleContentResults {
                    hits: found
                        .content
                        .iter()
                        .map(|project| HytaleContentHit {
                            source: HytaleContentSource::Modtale,
                            project_id: project.id.clone(),
                            title: project.title.clone(),
                            summary: one_line(project.description.as_deref().unwrap_or_default()),
                            authors: project.author.clone().unwrap_or_default(),
                            icon_url: project.image_url.clone().filter(|url| !url.is_empty()),
                            downloads: project.download_count,
                            page_url: format!("https://modtale.net/mod/{}", project.id).into(),
                        })
                        .collect(),
                    total: found.total_elements,
                    page_size: PAGE_SIZE,
                }
            },
        };
        Ok(results)
    }

    /// The files of a CurseForge project made for the server's minor version, or all of them when
    /// none are.
    async fn curseforge_files(&self, project: u32, minor: Option<&str>) -> Result<Vec<CurseforgeFile>, String> {
        let source = HytaleContentSource::Curseforge;
        let files = |game_version: Option<&str>| {
            let mut request =
                self.curseforge(&format!("/mods/{project}/files")).query(&[("pageSize", FILES_PAGE_SIZE)]);
            if let Some(game_version) = game_version {
                request = request.query(&[("gameVersion", game_version)]);
            }
            fetch::<CurseforgeFiles>(source, request)
        };
        if let Some(minor) = minor {
            let suited = files(Some(minor)).await?.data;
            if !suited.is_empty() {
                return Ok(suited);
            }
        }
        Ok(files(None).await?.data)
    }

    async fn modtale_versions(&self, project: uuid::Uuid) -> Result<Arc<[ModtaleVersion]>, String> {
        let request = self.modtale(&["projects", &project.to_string(), "versions"]);
        Ok(fetch::<ModtaleVersions>(HytaleContentSource::Modtale, request).await?.versions)
    }

    /// The file of a project that best suits the server.
    async fn pick(&self, source: HytaleContentSource, project_id: &str, minor: Option<&str>) -> Result<Picked, String> {
        match source {
            HytaleContentSource::Curseforge => {
                let project = curseforge_project(project_id)?;
                let files = self.curseforge_files(project, minor).await?;
                let file = pick_curseforge(&files).ok_or("That project has no files to download")?;
                Picked::curseforge(file, file.display_name.as_deref().unwrap_or(&file.file_name))
            },
            HytaleContentSource::Modtale => {
                let project = modtale_project(project_id)?;
                let versions = self.modtale_versions(project).await?;
                let version = pick_modtale(&versions, minor).ok_or("That project has no files to download")?;
                Ok(Picked::modtale(project, version))
            },
        }
    }

    /// The file an update check found.
    async fn picked_update(&self, update: &HytaleModUpdate) -> Result<Picked, String> {
        match update.source {
            HytaleContentSource::Curseforge => {
                let project = curseforge_project(&update.project_id)?;
                let file_id: u32 = update.file_id.parse().map_err(|_| "That isn't a CurseForge file")?;
                let request = self.curseforge(&format!("/mods/{project}/files/{file_id}"));
                let file = fetch::<CurseforgeFileResponse>(update.source, request).await?.data;
                if file.mod_id != project {
                    return Err("CurseForge gave a file from another project".into());
                }
                Picked::curseforge(&file, &update.file_name)
            },
            HytaleContentSource::Modtale => {
                let project = modtale_project(&update.project_id)?;
                let versions = self.modtale_versions(project).await?;
                let version = versions
                    .iter()
                    .find(|version| version.version_number == update.file_id)
                    .ok_or_else(|| format!("Modtale no longer has version {} of {}", update.label, update.file_name))?;
                Ok(Picked::modtale(project, version))
            },
        }
    }

    /// Downloads `picked` into `stage`, under the name it goes in the `mods` folder by.
    async fn download(&self, picked: &Picked, stage: &Stage) -> Result<PathBuf, String> {
        let url = match &picked.download {
            Download::Url(url) => url.to_string(),
            Download::Modtale { project, version } => {
                let request = self.modtale(&["projects", &project.to_string(), "versions", version, "download-url"]);
                let link: ModtaleDownloadUrl = fetch(picked.source, request).await?;
                if !link.download_url.starts_with('/') || link.download_url.starts_with("//") {
                    return Err("Modtale gave a download link Pandora can't use".into());
                }
                format!("{MODTALE_API_URL}{}", link.download_url)
            },
        };
        let url = url::Url::parse(&url)
            .map_err(|_| format!("{} gave a download link Pandora can't use", picked.source.name()))?;
        if !allowed_download(picked.source, &url) {
            return Err(format!("{} gave a download link to somewhere else", picked.source.name()));
        }
        let mut response = self
            .http_client_provider
            .redirecting()
            .get(url)
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
            .map_err(|err| unreachable(picked.source, err))?;
        if !allowed_download(picked.source, response.url()) {
            return Err(format!("{}'s download went somewhere else", picked.source.name()));
        }
        if !crate::fs::is_single_component_path_str(&picked.file_name) {
            return Err(format!("{} gave the file a name Pandora can't use", picked.source.name()));
        }
        let path = stage.0.join(&picked.file_name);
        let mut file = std::fs::File::create(&path).map_err(|err| format!("Unable to save the download: {err}"))?;
        let mut size = 0u64;
        while let Some(chunk) = response.chunk().await.map_err(|err| unreachable(picked.source, err))? {
            size += chunk.len() as u64;
            if size > DOWNLOAD_LIMIT {
                return Err(format!("{} is larger than any mod should be", picked.file_name));
            }
            file.write_all(&chunk).map_err(|err| format!("Unable to save the download: {err}"))?;
        }
        Ok(path)
    }

    /// Installs or updates a stopped server's mods from CurseForge or Modtale. Answers with the
    /// list as it is afterwards.
    pub(crate) async fn fetch_hytale_mods(
        &self,
        id: HytaleServerId,
        change: HytaleModChange,
    ) -> Result<HytaleModList, Arc<str>> {
        let result = self.fetch_hytale_mods_locked(id, change).await;
        // Clears the busy state the file lock showed
        self.send_hytale_servers();
        let root = result?;
        tokio::task::spawn_blocking(move || mods::list_in(&root))
            .await
            .map_err(|err| err.to_string())?
            .map_err(Into::into)
    }

    async fn fetch_hytale_mods_locked(
        &self,
        id: HytaleServerId,
        change: HytaleModChange,
    ) -> Result<Arc<Path>, Arc<str>> {
        let (root, _unlock) = self.lock_hytale_files(id).map_err(|err| Arc::<str>::from(err.to_string()))?;
        let server_dir = root.join(hytale::GAME_DIR).join(hytale::SERVER_DIR);
        if !server_dir.join(hytale::SERVER_JAR).is_file() {
            return Err(format!("The Hytale server files are missing from {}", server_dir.display()).into());
        }
        let server = root.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let version = mods::installed_version(&server_dir);
        let minor = version.as_deref().and_then(minor_version);
        let stage = Stage::new(&self.directories.temp_dir)?;
        mods::clear_partial(&server_dir.join(MODS_DIR));

        match change {
            HytaleModChange::Install { source, project_id } => {
                let picked = self.pick(source, &project_id, minor).await?;
                let path = self.download(&picked, &stage).await?;
                let (added, hashed) = {
                    let (server_dir, path) = (server_dir.clone(), path.clone());
                    blocking(move || {
                        let added = mods::add(&server_dir, std::slice::from_ref(&path))?;
                        let hashed = hash(&path).map_err(|err| err.to_string())?;
                        Ok((added, hashed))
                    })
                    .await?
                };
                for file_name in added {
                    log::info!("Installed {file_name} from {} on Hytale server {server}", source.name());
                    record(&root, file_name, &picked, &hashed);
                }
            },
            HytaleModChange::Update { updates } => {
                for update in updates.iter() {
                    let picked = self.picked_update(update).await?;
                    let path = self.download(&picked, &stage).await?;
                    let old = update.file_name.to_string();
                    let (file_name, hashed) = {
                        let (server_dir, path, old) = (server_dir.clone(), path.clone(), old.clone());
                        blocking(move || {
                            let file_name = mods::replace(&server_dir, &old, &path)?;
                            let hashed = hash(&path).map_err(|err| err.to_string())?;
                            Ok((file_name, hashed))
                        })
                        .await?
                    };
                    _ = std::fs::remove_file(&path);
                    log::info!("Updated {old} to {file_name} from {} on Hytale server {server}", update.source.name());
                    if file_name != old {
                        forget_origin(&root, &old);
                    }
                    record(&root, file_name, &picked, &hashed);
                }
            },
            HytaleModChange::SetEnabled { .. } | HytaleModChange::Add { .. } | HytaleModChange::Remove { .. } => {
                return Err("Only downloads are handled here".into());
            },
        }
        Ok(root)
    }

    pub(crate) async fn check_hytale_mod_updates(
        &self,
        id: HytaleServerId,
    ) -> Result<Arc<[HytaleModUpdate]>, Arc<str>> {
        let root = self
            .hytale
            .entries
            .lock()
            .get(&id)
            .map(|entry| entry.root.clone())
            .ok_or("Unable to find that Hytale server")?;
        let server_dir = root.join(hytale::GAME_DIR).join(hytale::SERVER_DIR);
        let minor = mods::installed_version(&server_dir).as_deref().and_then(minor_version).map(str::to_owned);
        let mods_dir = server_dir.join(MODS_DIR);
        let local: Vec<(String, Hashed)> = blocking(move || {
            Ok(mods::package_files(&mods_dir)?
                .into_iter()
                .filter_map(|file_name| {
                    let hashed = hash(&mods_dir.join(&file_name)).ok()?;
                    Some((file_name, hashed))
                })
                .collect())
        })
        .await?;
        if local.is_empty() {
            return Ok(Arc::from([]));
        }

        // Files Pandora recorded, then the rest by fingerprint
        let origins = read_origins(&root);
        let mut known: Vec<(String, Origin)> = Vec::new();
        let mut unknown: Vec<(String, Hashed)> = Vec::new();
        for (file_name, hashed) in local {
            match origins.files.get(&file_name) {
                Some(origin) if origin.sha1 == hashed.sha1 => known.push((file_name, origin.clone())),
                _ => unknown.push((file_name, hashed)),
            }
        }
        if !unknown.is_empty() {
            let source = HytaleContentSource::Curseforge;
            let fingerprints: Vec<u32> = unknown.iter().map(|(_, hashed)| hashed.fingerprint).collect();
            let request = self
                .http_client_provider
                .client()
                .post(format!("{CURSEFORGE_API_URL}/fingerprints/{CURSEFORGE_GAME_ID}"))
                .header("x-api-key", CURSEFORGE_API_KEY)
                .json(&serde_json::json!({ "fingerprints": fingerprints }));
            let matches = fetch::<CurseforgeFingerprints>(source, request).await?.data.exact_matches;
            let mut found = Vec::new();
            for (file_name, hashed) in unknown {
                let Some(matched) = matches.iter().find(|matched| matched.file.file_fingerprint == hashed.fingerprint)
                else {
                    continue;
                };
                let origin = Origin {
                    source,
                    project: matched.file.mod_id.to_string().into(),
                    file: matched.file.id.to_string().into(),
                    size: hashed.size,
                    sha1: hashed.sha1,
                };
                found.push((file_name, origin));
            }
            let stale: Vec<String> = origins
                .files
                .keys()
                .filter(|name| !known.iter().any(|(known, _)| known == *name))
                .cloned()
                .collect();
            if !found.is_empty() || !stale.is_empty() {
                let found = found.clone();
                change_origins(&root, move |origins| {
                    for name in stale {
                        origins.files.remove(&name);
                    }
                    origins.files.extend(found);
                });
            }
            known.extend(found);
        }

        let minor = minor.as_deref();
        let checked: Vec<Result<Option<HytaleModUpdate>, String>> = futures::stream::iter(known)
            .map(|(file_name, origin)| async move { self.newer_file(file_name, &origin, minor).await })
            .buffer_unordered(LOOKUPS_AT_ONCE)
            .collect()
            .await;
        let failed = checked.iter().filter(|result| result.is_err()).count();
        let mut updates = Vec::new();
        let mut first_error = None;
        for result in checked {
            match result {
                Ok(update) => updates.extend(update),
                Err(err) => {
                    log::warn!("Unable to check a mod of Hytale server {} for updates: {err}", root.display());
                    first_error.get_or_insert(err);
                },
            }
        }
        if let Some(err) = first_error
            && updates.is_empty()
            && failed > 0
        {
            return Err(err.into());
        }
        updates.sort_by(|a, b| a.file_name.to_lowercase().cmp(&b.file_name.to_lowercase()));
        Ok(updates.into())
    }

    /// The file that should replace `file_name`, if there's a newer one.
    async fn newer_file(
        &self,
        file_name: String,
        origin: &Origin,
        minor: Option<&str>,
    ) -> Result<Option<HytaleModUpdate>, String> {
        match origin.source {
            HytaleContentSource::Curseforge => {
                let project = curseforge_project(&origin.project)?;
                let installed: u32 = origin.file.parse().unwrap_or(0);
                let files = self.curseforge_files(project, minor).await?;
                let Some(best) = pick_curseforge(&files).filter(|best| best.id > installed) else {
                    return Ok(None);
                };
                Ok(Some(HytaleModUpdate {
                    file_name: file_name.into(),
                    source: origin.source,
                    project_id: origin.project.clone(),
                    file_id: best.id.to_string().into(),
                    label: best.display_name.clone().unwrap_or_else(|| best.file_name.clone()),
                }))
            },
            HytaleContentSource::Modtale => {
                let project = modtale_project(&origin.project)?;
                let versions = self.modtale_versions(project).await?;
                let Some(best) = pick_modtale(&versions, minor) else {
                    return Ok(None);
                };
                let installed = versions.iter().find(|version| version.version_number == origin.file);
                let newer = match installed {
                    Some(installed) => best.release_date > installed.release_date,
                    None => best.version_number != origin.file,
                };
                Ok(newer.then(|| HytaleModUpdate {
                    file_name: file_name.into(),
                    source: origin.source,
                    project_id: origin.project.clone(),
                    file_id: best.version_number.clone(),
                    label: best.version_number.clone(),
                }))
            },
        }
    }
}

fn curseforge_hit(project: CurseforgeProject) -> HytaleContentHit {
    let page_url = match project.slug.as_deref().filter(|slug| !slug.is_empty()) {
        Some(slug) => {
            let mut url =
                url::Url::parse("https://www.curseforge.com/hytale/mods").expect("the CurseForge URL is valid");
            url.path_segments_mut().expect("the CurseForge URL has a path").push(slug);
            url.to_string()
        },
        None => format!("https://www.curseforge.com/projects/{}", project.id),
    };
    let authors: Vec<&str> = project.authors.iter().map(|author| &*author.name).collect();
    HytaleContentHit {
        source: HytaleContentSource::Curseforge,
        project_id: project.id.to_string().into(),
        title: project.name,
        summary: one_line(project.summary.as_deref().unwrap_or_default()),
        authors: authors.join(", ").into(),
        icon_url: project.logo.and_then(|logo| logo.thumbnail_url).filter(|url| !url.is_empty()),
        downloads: project.download_count,
        page_url: page_url.into(),
    }
}

fn one_line(text: &str) -> Arc<str> {
    text.split_whitespace().collect::<Vec<_>>().join(" ").into()
}

fn record(root: &Path, file_name: String, picked: &Picked, hashed: &Hashed) {
    let origin = Origin {
        source: picked.source,
        project: picked.project.clone(),
        file: picked.file.clone(),
        size: hashed.size,
        sha1: hashed.sha1.clone(),
    };
    change_origins(root, move |origins| _ = origins.files.insert(file_name, origin));
}

async fn blocking<T: Send + 'static>(work: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
    tokio::task::spawn_blocking(work).await.map_err(|err| err.to_string())?
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use schema::modtale::ModtaleVersion;

    use super::{minor_version, modtale_file_name, pick_modtale};

    fn version(number: &str, channel: &str, game_versions: &[&str], date: &str) -> ModtaleVersion {
        ModtaleVersion {
            version_number: number.into(),
            channel: Some(channel.into()),
            game_versions: game_versions.iter().map(|version| Arc::from(*version)).collect(),
            file_url: format!("files/plugin/{number}.jar").into(),
            release_date: Some(date.into()),
        }
    }

    #[test]
    fn server_versions_are_matched_on_their_minor_version() {
        assert_eq!(minor_version("0.8.1"), Some("0.8"));
        assert_eq!(minor_version("0.9.0-pre.1.1"), Some("0.9"));
        assert_eq!(minor_version("0.8"), Some("0.8"));
        assert_eq!(minor_version("Early Access"), None);
    }

    #[test]
    fn modtale_files_lose_the_uuid_in_front() {
        assert_eq!(
            modtale_file_name("files/plugin/7c5ac823-9ccc-4a73-94dc-832baf40e18d-HytaleMetrics-Hytale-1.3.0.jar"),
            "HytaleMetrics-Hytale-1.3.0.jar"
        );
        assert_eq!(modtale_file_name("files/data/Pack.zip"), "Pack.zip");
        assert_eq!(
            modtale_file_name("files/data/not-a-uuid-at-the-front-of-this-name.zip"),
            "not-a-uuid-at-the-front-of-this-name.zip"
        );
    }

    #[test]
    fn modtale_versions_for_the_server_come_first() {
        let versions = [
            version("2.0", "RELEASE", &["0.9.0"], "2026-12-01"),
            version("1.5", "RELEASE", &["0.8.0", "0.8.1"], "2026-11-01"),
            version("1.6-beta", "BETA", &["0.8.1"], "2026-11-15"),
            version("1.0", "RELEASE", &["2026.01.13-dcad8778f"], "2026-01-20"),
        ];
        // A release for 0.8 beats a newer beta for it, and a newer release for 0.9
        assert_eq!(&*pick_modtale(&versions, Some("0.8")).unwrap().version_number, "1.5");
        assert_eq!(&*pick_modtale(&versions, Some("0.9")).unwrap().version_number, "2.0");
        // Nothing for 0.7, so the newest release of all
        assert_eq!(&*pick_modtale(&versions, Some("0.7")).unwrap().version_number, "2.0");
        assert_eq!(&*pick_modtale(&versions, None).unwrap().version_number, "2.0");
        // Only betas for this version
        let betas = [
            version("3.0-beta", "BETA", &["0.10.0"], "2027-01-01"),
            versions[0].clone(),
        ];
        assert_eq!(&*pick_modtale(&betas, Some("0.10")).unwrap().version_number, "3.0-beta");
    }
}
