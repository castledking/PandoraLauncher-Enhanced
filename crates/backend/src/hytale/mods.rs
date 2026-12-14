//! The plugins and asset packs in a Hytale server's `mods` folder.
//!
//! What's here mirrors what the server does when it starts (checked against the 0.8.1 and
//! 0.9.0-pre.1 jars):
//!
//! - Plugins are the `.jar` files at the top of the folder, each with a `manifest.json` at its root.
//! - Asset packs are the `.zip` files and folders there with a `manifest.json`, and the plugins whose
//!   manifest sets `IncludesAssetPack`. Folders without one are where plugins keep their data, and
//!   the server passes over them.
//! - A mod is known by its manifest's `Group:Name`. The server's `config.json` turns mods on and off
//!   by that name, for every world. A mod it doesn't name is on unless the mod's manifest sets
//!   `DisabledByDefault` or the file sets `DefaultModsEnabled` to false.
//! - The server shuts down when two plugins or two asset packs of the same name are turned on (both
//!   are skipped when they're off). It skips a plugin whose dependencies are missing or the wrong
//!   version, and warns about mods made for other server versions but loads them.
//!
//! Pandora only adds and removes the packages themselves. It never touches the folders plugins keep
//! their data in, nor unpacked asset packs, which may be someone's own work.

mod version;

use std::{
    collections::HashMap,
    fs::File,
    io::{ErrorKind, Read},
    path::{Path, PathBuf},
    sync::{Arc, LazyLock},
};

use bridge::hytale::{HytaleMod, HytaleModChange, HytaleModKind, HytaleModList, HytaleModProblem, HytaleServerId};
use parking_lot::Mutex;
use schema::hytale;
use serde_json::{Map, Value};
use zip::ZipArchive;

use self::version::{Range, Version};
use super::{content, properties};
use crate::BackendState;

pub const MODS_DIR: &str = "mods";
const MANIFEST: &str = "manifest.json";
/// Far more than any real manifest, and little enough to read whole.
const MANIFEST_LIMIT: u64 = 1024 * 1024;
/// Where a package is copied before it's put in place, so the server never sees half of one. Not a
/// `.jar` or `.zip`, so neither the server nor a backup picks one up if Pandora stops halfway.
const ADDING_PREFIX: &str = ".pandora-adding-";
/// Dependencies on the server's own plugins, which are always there.
const BUILT_IN_GROUP: &str = "Hytale:";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Package {
    Jar,
    Zip,
    Folder,
}

impl Package {
    /// What `name` would be as a package, by its extension. Folders are told apart by the caller.
    fn of_file(name: &str) -> Option<Self> {
        let (_, extension) = name.rsplit_once('.')?;
        if extension.eq_ignore_ascii_case("jar") {
            Some(Self::Jar)
        } else if extension.eq_ignore_ascii_case("zip") {
            Some(Self::Zip)
        } else {
            None
        }
    }
}

/// The parts of a `manifest.json` Pandora uses, read leniently: anything else in it is the
/// server's business.
#[derive(Debug, Default)]
struct Manifest {
    id: Option<String>,
    name: Option<String>,
    version: Option<String>,
    description: Option<String>,
    authors: Vec<String>,
    server_version: Option<String>,
    dependencies: Vec<(String, String)>,
    disabled_by_default: bool,
    includes_asset_pack: bool,
}

impl Manifest {
    fn parse(bytes: &[u8]) -> Result<Self, String> {
        let object: Map<String, Value> =
            serde_json::from_slice(bytes).map_err(|err| format!("Its {MANIFEST} can't be read: {err}"))?;
        let text = |key: &str| {
            object
                .get(key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|text| !text.is_empty())
                .map(str::to_owned)
        };
        let flag = |key: &str| object.get(key).and_then(Value::as_bool).unwrap_or(false);

        let group = text("Group");
        let name = text("Name");
        let id = match (&group, &name) {
            (Some(group), Some(name)) if !group.contains(':') && !name.contains(':') => Some(format!("{group}:{name}")),
            _ => None,
        };
        let authors = match object.get("Authors") {
            Some(Value::Array(authors)) => authors
                .iter()
                .filter_map(|author| match author {
                    Value::Object(author) => author.get("Name").and_then(Value::as_str),
                    Value::String(author) => Some(author.as_str()),
                    _ => None,
                })
                .map(str::trim)
                .filter(|author| !author.is_empty())
                .map(str::to_owned)
                .collect(),
            _ => Vec::new(),
        };
        let dependencies = match object.get("Dependencies") {
            Some(Value::Object(dependencies)) => dependencies
                .iter()
                .map(|(id, range)| (id.clone(), range.as_str().unwrap_or("*").to_owned()))
                .collect(),
            _ => Vec::new(),
        };
        Ok(Self {
            id,
            name,
            version: text("Version"),
            description: text("Description"),
            authors,
            server_version: text("ServerVersion"),
            dependencies,
            disabled_by_default: flag("DisabledByDefault"),
            includes_asset_pack: flag("IncludesAssetPack"),
        })
    }
}

fn read_limited(reader: impl Read, size: u64) -> Result<Vec<u8>, String> {
    if size > MANIFEST_LIMIT {
        return Err(format!("Its {MANIFEST} is too large"));
    }
    let mut bytes = Vec::new();
    reader
        .take(MANIFEST_LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|err| format!("Unable to read its {MANIFEST}: {err}"))?;
    if bytes.len() as u64 > MANIFEST_LIMIT {
        return Err(format!("Its {MANIFEST} is too large"));
    }
    Ok(bytes)
}

/// The manifest at the root of the package at `path`.
fn read_manifest(path: &Path, package: Package) -> Result<Manifest, String> {
    let bytes = match package {
        Package::Folder => {
            let path = path.join(MANIFEST);
            let file = File::open(&path).map_err(|err| format!("Unable to read its {MANIFEST}: {err}"))?;
            let size = file.metadata().map(|meta| meta.len()).unwrap_or(0);
            read_limited(file, size)?
        },
        Package::Jar | Package::Zip => {
            let file = File::open(path).map_err(|err| format!("Unable to open it: {err}"))?;
            let mut archive = ZipArchive::new(file).map_err(|_| "It isn't a valid archive".to_owned())?;
            let entry = match archive.by_name(MANIFEST) {
                Ok(entry) => entry,
                Err(zip::result::ZipError::FileNotFound) => return Err(format!("It has no {MANIFEST}")),
                Err(err) => return Err(format!("Unable to read its {MANIFEST}: {err}")),
            };
            let size = entry.size();
            read_limited(entry, size)?
        },
    };
    let manifest = Manifest::parse(&bytes)?;
    if manifest.id.is_none() {
        return Err(format!("Its {MANIFEST} needs a Group and a Name"));
    }
    Ok(manifest)
}

/// The version of the server in `server_dir`, read from its jar again only once the jar changes,
/// since every server summary shows it.
pub(super) fn installed_version(server_dir: &Path) -> Option<Arc<str>> {
    type Stamp = (std::time::SystemTime, u64);
    static READ: LazyLock<Mutex<HashMap<PathBuf, (Stamp, Option<Arc<str>>)>>> = LazyLock::new(Default::default);

    let jar = server_dir.join(hytale::SERVER_JAR);
    let metadata = std::fs::metadata(&jar).ok()?;
    let stamp = (metadata.modified().ok()?, metadata.len());
    if let Some((read, version)) = READ.lock().get(&jar)
        && *read == stamp
    {
        return version.clone();
    }
    let version: Option<Arc<str>> = server_version(server_dir).map(Arc::from);
    READ.lock().insert(jar, (stamp, version.clone()));
    version
}

/// `Implementation-Version` from the server jar's own manifest: `0.8.1`, or `0.9.0-pre.1.1` for a
/// pre-release.
fn server_version(server_dir: &Path) -> Option<String> {
    let mut archive = ZipArchive::new(File::open(server_dir.join(hytale::SERVER_JAR)).ok()?).ok()?;
    let entry = archive.by_name("META-INF/MANIFEST.MF").ok()?;
    let size = entry.size();
    let bytes = read_limited(entry, size).ok()?;
    String::from_utf8_lossy(&bytes).lines().find_map(|line| {
        let version = line.strip_prefix("Implementation-Version:")?.trim();
        (!version.is_empty()).then(|| version.to_owned())
    })
}

/// One package found in the folder.
struct Found {
    file_name: String,
    package: Package,
    manifest: Result<Manifest, String>,
}

impl Found {
    fn kind(&self) -> HytaleModKind {
        match self.package {
            Package::Jar if self.manifest.as_ref().is_ok_and(|manifest| manifest.includes_asset_pack) => {
                HytaleModKind::PluginWithAssets
            },
            Package::Jar => HytaleModKind::Plugin,
            Package::Zip | Package::Folder => HytaleModKind::AssetPack,
        }
    }
}

/// The packages at the top of `mods`, as the server would find them. Links are followed, as the
/// server does.
fn scan(mods: &Path) -> Result<Vec<Found>, String> {
    let read_dir = match std::fs::read_dir(mods) {
        Ok(read_dir) => read_dir,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(format!("Unable to read the mods folder: {err}")),
    };
    let mut found = Vec::new();
    for entry in read_dir.flatten() {
        let Ok(file_name) = entry.file_name().into_string() else {
            continue;
        };
        if file_name.starts_with(ADDING_PREFIX) {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = std::fs::metadata(&path) else {
            continue;
        };
        let package = if meta.is_dir() {
            // Only folders with a manifest are asset packs; the rest hold plugin data
            if !path.join(MANIFEST).is_file() {
                continue;
            }
            Package::Folder
        } else if meta.is_file()
            && let Some(package) = Package::of_file(&file_name)
        {
            package
        } else {
            continue;
        };
        let manifest = read_manifest(&path, package);
        found.push(Found {
            file_name,
            package,
            manifest,
        });
    }
    Ok(found)
}

/// Which of `found` the server would turn down or warn about, alongside whether each is enabled.
fn check(found: &[Found], switches: &properties::ModSwitches, server_version: Option<&str>) -> Vec<HytaleMod> {
    let enabled: Vec<bool> = found
        .iter()
        .map(|found| match &found.manifest {
            Ok(manifest) => switches.enabled(manifest.id.as_deref().unwrap_or_default(), manifest.disabled_by_default),
            Err(_) => false,
        })
        .collect();

    // Plugins and asset packs are registered apart, so only the same kind clashes
    let mut plugins: HashMap<&str, usize> = HashMap::new();
    let mut packs: HashMap<&str, usize> = HashMap::new();
    // What's loaded, for dependencies
    let mut loaded: HashMap<&str, Option<&str>> = HashMap::new();
    for (found, enabled) in found.iter().zip(&enabled) {
        let Ok(manifest) = &found.manifest else {
            continue;
        };
        let id = manifest.id.as_deref().unwrap_or_default();
        if found.package == Package::Jar {
            *plugins.entry(id).or_default() += 1;
        }
        if found.kind() != HytaleModKind::Plugin {
            *packs.entry(id).or_default() += 1;
        }
        if *enabled {
            loaded.insert(id, manifest.version.as_deref());
        }
    }

    let server_version = server_version.and_then(Version::parse);
    let mut mods: Vec<HytaleMod> = found
        .iter()
        .zip(enabled)
        .map(|(found, enabled)| {
            let mut problems = Vec::new();
            let manifest = match &found.manifest {
                Ok(manifest) => manifest,
                Err(err) => {
                    problems.push(HytaleModProblem::Unreadable(err.as_str().into()));
                    return HytaleMod {
                        file_name: found.file_name.as_str().into(),
                        folder: found.package == Package::Folder,
                        kind: found.kind(),
                        id: None,
                        name: found.file_name.as_str().into(),
                        version: None,
                        description: None,
                        authors: Arc::from([]),
                        enabled: false,
                        problems: problems.into(),
                        origin: None,
                    };
                },
            };
            let id = manifest.id.as_deref().unwrap_or_default();

            if enabled {
                let duplicate = |counts: &HashMap<&str, usize>| counts.get(id).is_some_and(|count| *count > 1);
                if (found.package == Package::Jar && duplicate(&plugins))
                    || (found.kind() != HytaleModKind::Plugin && duplicate(&packs))
                {
                    problems.push(HytaleModProblem::Duplicate);
                }

                for (dependency, wanted) in &manifest.dependencies {
                    if dependency.starts_with(BUILT_IN_GROUP) {
                        continue;
                    }
                    match loaded.get(dependency.as_str()) {
                        None => problems.push(HytaleModProblem::MissingDependency {
                            id: dependency.as_str().into(),
                        }),
                        Some(installed) => {
                            // Pandora can't tell what the server makes of versions it can't read
                            let range = Range::parse(wanted);
                            let version = installed.and_then(Version::parse);
                            if let (Some(range), Some(version)) = (range, version)
                                && !range.matches(&version)
                            {
                                problems.push(HytaleModProblem::DependencyVersion {
                                    id: dependency.as_str().into(),
                                    wanted: wanted.as_str().into(),
                                    installed: installed.unwrap_or_default().into(),
                                });
                            }
                        },
                    }
                }

                match &manifest.server_version {
                    None => problems.push(HytaleModProblem::NoServerVersion),
                    Some(wanted) => {
                        if let (Some(range), Some(server_version)) = (Range::parse(wanted), &server_version)
                            && !range.matches(server_version)
                        {
                            problems.push(HytaleModProblem::ServerVersion {
                                wanted: wanted.as_str().into(),
                            });
                        }
                    },
                }
            }

            HytaleMod {
                file_name: found.file_name.as_str().into(),
                folder: found.package == Package::Folder,
                kind: found.kind(),
                id: Some(id.into()),
                name: manifest.name.as_deref().unwrap_or(&found.file_name).into(),
                version: manifest.version.as_deref().map(Into::into),
                description: manifest.description.as_deref().map(Into::into),
                authors: manifest.authors.iter().map(|author| author.as_str().into()).collect(),
                enabled,
                problems: problems.into(),
                origin: None,
            }
        })
        .collect();
    mods.sort_by_cached_key(|m| (m.name.to_lowercase(), m.file_name.clone()));
    mods
}

/// Everything in the `mods` folder of the server in `root`, with the projects Pandora knows the
/// packages came from.
pub(super) fn list_in(root: &Path) -> Result<HytaleModList, String> {
    let server_dir = root.join(hytale::GAME_DIR).join(hytale::SERVER_DIR);
    let mut list = list(&server_dir)?;
    content::attach_origins(root, &server_dir.join(MODS_DIR), &mut list);
    Ok(list)
}

/// The `.jar` and `.zip` files in `mods` that Pandora may replace: not links, nor half-added
/// copies.
pub(super) fn package_files(mods: &Path) -> Result<Vec<String>, String> {
    Ok(scan(mods)?
        .into_iter()
        .filter(|found| found.package != Package::Folder)
        .filter(|found| mods.join(&found.file_name).symlink_metadata().is_ok_and(|meta| meta.is_file()))
        .map(|found| found.file_name)
        .collect())
}

/// Everything in the `mods` folder of the server working in `server_dir`.
pub fn list(server_dir: &Path) -> Result<HytaleModList, String> {
    let found = scan(&server_dir.join(MODS_DIR))?;
    let (switches, switches_error) = match properties::mod_switches(&server_dir.join(properties::CONFIG_FILE)) {
        Ok(switches) => (switches, None),
        Err(err) => (properties::ModSwitches::default(), Some(err.into())),
    };
    let server_version = server_version(server_dir);
    Ok(HytaleModList {
        mods: check(&found, &switches, server_version.as_deref()).into(),
        server_version: server_version.map(Into::into),
        switches_error,
    })
}

/// The package called `file_name` in `mods`, checked to be one the list shows.
fn listed(mods: &Path, file_name: &str) -> Result<(PathBuf, Package), String> {
    if !crate::fs::is_single_component_path_str(file_name) || file_name.starts_with(ADDING_PREFIX) {
        return Err("That isn't a mod in this server's mods folder".into());
    }
    let path = mods.join(file_name);
    let meta = std::fs::metadata(&path).map_err(|_| format!("{file_name} is no longer in the mods folder"))?;
    let package = if meta.is_dir() {
        Package::Folder
    } else {
        Package::of_file(file_name)
            .filter(|_| meta.is_file())
            .ok_or("That isn't a mod in this server's mods folder")?
    };
    Ok((path, package))
}

fn set_enabled(server_dir: &Path, file_name: &str, enabled: bool) -> Result<(), String> {
    let (path, package) = listed(&server_dir.join(MODS_DIR), file_name)?;
    // The name comes from the package itself, never from the frontend
    let manifest =
        read_manifest(&path, package).map_err(|err| format!("{file_name} can't be turned on or off. {err}."))?;
    let id = manifest.id.expect("read_manifest checks for an ID");
    properties::set_mod_enabled(&server_dir.join(properties::CONFIG_FILE), &id, enabled)
}

fn remove(server_dir: &Path, file_name: &str) -> Result<(), String> {
    let (path, package) = listed(&server_dir.join(MODS_DIR), file_name)?;
    let is_file = path.symlink_metadata().is_ok_and(|meta| meta.is_file());
    if package == Package::Folder || !is_file {
        return Err(format!(
            "Pandora only removes .jar and .zip files. Open the mods folder to remove {file_name}."
        ));
    }
    std::fs::remove_file(&path).map_err(|err| format!("Unable to remove {file_name}: {err}"))
}

/// Checks that the file at `path` is a package Pandora can put in a `mods` folder under its own
/// name. Answers with that name and the mod's ID.
fn check_package(path: &Path) -> Result<(&str, String), String> {
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| crate::fs::is_single_component_path_str(name) && !name.starts_with(ADDING_PREFIX))
        .ok_or_else(|| format!("{} doesn't have a name Pandora can use", path.display()))?;
    let package = Package::of_file(file_name)
        .ok_or_else(|| format!("{file_name} isn't a Hytale mod. Plugins are .jar files and asset packs .zip files."))?;
    if !std::fs::metadata(path).is_ok_and(|meta| meta.is_file()) {
        return Err(format!("{file_name} isn't a file"));
    }
    let manifest = read_manifest(path, package).map_err(|err| format!("{file_name} isn't a Hytale mod. {err}."))?;
    Ok((file_name, manifest.id.expect("read_manifest checks for an ID")))
}

/// Copies the packages at `paths` into `mods`, after checking every one of them. Answers with what
/// was added. If one can't be copied, the ones copied before it are removed again.
pub(super) fn add(server_dir: &Path, paths: &[PathBuf]) -> Result<Vec<String>, String> {
    if paths.is_empty() {
        return Ok(Vec::new());
    }
    let mods = server_dir.join(MODS_DIR);
    let installed = scan(&mods)?;
    let mut ids: HashMap<String, String> = installed
        .iter()
        .filter_map(|found| Some((found.manifest.as_ref().ok()?.id.clone()?, found.file_name.clone())))
        .collect();

    let mut adding = Vec::new();
    for path in paths {
        let (file_name, id) = check_package(path)?;
        if mods.join(file_name).symlink_metadata().is_ok()
            || adding.iter().any(|(_, name): &(&PathBuf, &str)| name.eq_ignore_ascii_case(file_name))
        {
            return Err(format!(
                "There's already a {file_name} in the mods folder. Remove it first to replace it."
            ));
        }
        if let Some(other) = ids.insert(id.clone(), file_name.to_owned()) {
            return Err(format!(
                "{file_name} is {id}, which {other} already is. Remove {other} first to replace it."
            ));
        }
        adding.push((path, file_name));
    }

    std::fs::create_dir_all(&mods).map_err(|err| format!("Unable to make the mods folder: {err}"))?;
    let mut added: Vec<String> = Vec::new();
    let undo = |added: &[String]| {
        for name in added {
            _ = std::fs::remove_file(mods.join(name));
        }
    };
    for (path, file_name) in adding {
        let partial = mods.join(format!("{ADDING_PREFIX}{}.part", uuid::Uuid::new_v4()));
        let copied = std::fs::copy(path, &partial).and_then(|_| {
            // Checked again: nothing else writes here, but a rename would replace a file silently
            if mods.join(file_name).symlink_metadata().is_ok() {
                return Err(std::io::Error::from(ErrorKind::AlreadyExists));
            }
            std::fs::rename(&partial, mods.join(file_name))
        });
        if let Err(err) = copied {
            _ = std::fs::remove_file(&partial);
            undo(&added);
            return Err(format!("Unable to copy {file_name} into the mods folder: {err}"));
        }
        added.push(file_name.to_owned());
    }
    Ok(added)
}

/// Puts the package at `path` in place of `old`, an installed package, as an update does. Answers
/// with the new package's name. If it can't be put in place, `old` stays.
pub(super) fn replace(server_dir: &Path, old: &str, path: &Path) -> Result<String, String> {
    let mods = server_dir.join(MODS_DIR);
    let (old_path, package) = listed(&mods, old)?;
    if package == Package::Folder || !old_path.symlink_metadata().is_ok_and(|meta| meta.is_file()) {
        return Err(format!("Pandora only replaces .jar and .zip files, and {old} isn't one"));
    }
    let (file_name, id) = check_package(path)?;
    for found in scan(&mods)? {
        if found.file_name == old {
            continue;
        }
        if found.file_name.eq_ignore_ascii_case(file_name) {
            return Err(format!(
                "There's already a {file_name} in the mods folder. Remove it first to update {old}."
            ));
        }
        if found.manifest.as_ref().is_ok_and(|manifest| manifest.id.as_deref() == Some(id.as_str())) {
            return Err(format!(
                "{file_name} is {id}, which {} already is. Remove {} first to update {old}.",
                found.file_name, found.file_name
            ));
        }
    }

    let unique = uuid::Uuid::new_v4();
    let partial = mods.join(format!("{ADDING_PREFIX}{unique}.part"));
    let aside = mods.join(format!("{ADDING_PREFIX}{unique}.old"));
    if let Err(err) = std::fs::copy(path, &partial) {
        _ = std::fs::remove_file(&partial);
        return Err(format!("Unable to copy {file_name} into the mods folder: {err}"));
    }
    if let Err(err) = std::fs::rename(&old_path, &aside) {
        _ = std::fs::remove_file(&partial);
        return Err(format!("Unable to move {old} out of the way: {err}"));
    }
    let placed = if mods.join(file_name).symlink_metadata().is_ok() {
        Err(std::io::Error::from(ErrorKind::AlreadyExists))
    } else {
        std::fs::rename(&partial, mods.join(file_name))
    };
    if let Err(err) = placed {
        _ = std::fs::remove_file(&partial);
        return match std::fs::rename(&aside, &old_path) {
            Ok(()) => Err(format!("Unable to put {file_name} in the mods folder: {err}")),
            Err(undo) => Err(format!(
                "Unable to put {file_name} in the mods folder: {err}. {old} couldn't be put back either ({undo}), \
                 and is in the mods folder as {}.",
                aside.file_name().unwrap_or_default().to_string_lossy()
            )),
        };
    }
    if let Err(err) = std::fs::remove_file(&aside) {
        log::warn!("Unable to remove the replaced {old}: {err}");
    }
    Ok(file_name.to_owned())
}

/// Clears copies left by an add that Pandora didn't get to finish. A package an update moved aside
/// (`.old`) stays, since it may be the only copy left.
pub(super) fn clear_partial(mods: &Path) {
    let Ok(read_dir) = std::fs::read_dir(mods) else {
        return;
    };
    for entry in read_dir.flatten() {
        let is_partial = entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.starts_with(ADDING_PREFIX) && name.ends_with(".part"));
        if is_partial && entry.file_type().is_ok_and(|kind| kind.is_file()) {
            _ = std::fs::remove_file(entry.path());
        }
    }
}

impl BackendState {
    pub(crate) fn get_hytale_mods(&self, id: HytaleServerId) -> Result<HytaleModList, Arc<str>> {
        let root = self
            .hytale
            .entries
            .lock()
            .get(&id)
            .map(|entry| entry.root.clone())
            .ok_or("Unable to find that Hytale server")?;
        list_in(&root).map_err(Into::into)
    }

    pub(crate) fn change_hytale_mods(
        &self,
        id: HytaleServerId,
        change: HytaleModChange,
    ) -> Result<HytaleModList, Arc<str>> {
        let result = self.change_hytale_mods_locked(id, change);
        // Clears the busy state the file lock showed
        self.send_hytale_servers();
        list_in(&result?).map_err(Into::into)
    }

    /// Answers with the server's folder, to list from afterwards.
    fn change_hytale_mods_locked(&self, id: HytaleServerId, change: HytaleModChange) -> Result<Arc<Path>, Arc<str>> {
        let (root, _unlock) = self.lock_hytale_files(id).map_err(|err| Arc::<str>::from(err.to_string()))?;
        let server_dir = root.join(hytale::GAME_DIR).join(hytale::SERVER_DIR);
        if !server_dir.join(hytale::SERVER_JAR).is_file() {
            return Err(format!("The Hytale server files are missing from {}", server_dir.display()).into());
        }
        let server = root.file_name().unwrap_or_default().to_string_lossy();
        match change {
            HytaleModChange::SetEnabled { file_name, enabled } => {
                set_enabled(&server_dir, &file_name, enabled)?;
                let state = if enabled { "on" } else { "off" };
                log::info!("Turned {file_name} {state} for Hytale server {server}");
            },
            HytaleModChange::Add { paths } => {
                clear_partial(&server_dir.join(MODS_DIR));
                for file_name in add(&server_dir, &paths)? {
                    log::info!("Added {file_name} to Hytale server {server}");
                }
            },
            HytaleModChange::Remove { file_name } => {
                remove(&server_dir, &file_name)?;
                content::forget_origin(&root, &file_name);
                log::info!("Removed {file_name} from Hytale server {server}");
            },
            HytaleModChange::Install { .. } | HytaleModChange::Update { .. } => {
                return Err("Downloads are handled apart".into());
            },
        }
        Ok(root)
    }
}

#[cfg(test)]
mod tests {
    use std::{
        io::Write,
        path::{Path, PathBuf},
    };

    use bridge::hytale::{HytaleModKind, HytaleModProblem};

    use super::{ADDING_PREFIX, MODS_DIR, add, clear_partial, list, remove, replace, set_enabled};
    use crate::hytale::properties::CONFIG_FILE;

    struct Folder(PathBuf);

    impl Folder {
        fn new(test: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("pandora-hytale-mods-{test}-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(dir.join("Server").join(MODS_DIR)).unwrap();
            std::fs::create_dir_all(dir.join("Downloads")).unwrap();
            Self(dir)
        }

        fn server(&self) -> PathBuf {
            self.0.join("Server")
        }

        fn mods(&self) -> PathBuf {
            self.server().join(MODS_DIR)
        }

        fn downloads(&self) -> PathBuf {
            self.0.join("Downloads")
        }

        fn config(&self) -> String {
            std::fs::read_to_string(self.server().join(CONFIG_FILE)).unwrap()
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn archive(path: &Path, entries: &[(&str, &str)]) {
        let mut writer = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
        for (name, contents) in entries {
            writer.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
            writer.write_all(contents.as_bytes()).unwrap();
        }
        writer.finish().unwrap();
    }

    fn manifest(group: &str, name: &str, extra: &str) -> String {
        format!(r#"{{"Group": "{group}", "Name": "{name}", "Version": "1.2.0", "ServerVersion": ">=0.8.0"{extra}}}"#)
    }

    /// A server jar reporting `version`, for the server version checks.
    fn server_jar(folder: &Folder, version: &str) {
        let manifest = format!("Manifest-Version: 1.0\r\nImplementation-Version: {version}\r\n");
        archive(&folder.server().join(schema::hytale::SERVER_JAR), &[("META-INF/MANIFEST.MF", &manifest)]);
    }

    #[test]
    fn the_list_matches_what_the_server_loads() {
        let folder = Folder::new("list");
        server_jar(&folder, "0.8.1");
        let mods = folder.mods();
        archive(
            &mods.join("Walls.jar"),
            &[(
                "manifest.json",
                &manifest(
                    "Castle",
                    "Walls",
                    r#", "Description": "Stone walls", "Authors": [{"Name": "Mason"}, {"Url": "x"}], "IncludesAssetPack": true"#,
                ),
            )],
        );
        archive(&mods.join("Banners.ZIP"), &[("manifest.json", &manifest("Castle", "Banners", ""))]);
        std::fs::create_dir(mods.join("Garden")).unwrap();
        std::fs::write(mods.join("Garden").join("manifest.json"), manifest("Castle", "Garden", "")).unwrap();
        // Plugin data, a stray file and an unfinished copy are not mods
        std::fs::create_dir(mods.join("Castle_Walls")).unwrap();
        std::fs::write(mods.join("Castle_Walls").join("settings.json"), "{}").unwrap();
        std::fs::write(mods.join("notes.txt"), "hi").unwrap();
        std::fs::write(mods.join(format!("{ADDING_PREFIX}1.part")), "partial").unwrap();
        // No manifest, and one without a name
        archive(&mods.join("Broken.jar"), &[("plugin.yml", "")]);
        archive(&mods.join("Nameless.zip"), &[("manifest.json", r#"{"Group": "Castle"}"#)]);

        let list = list(&folder.server()).unwrap();
        assert_eq!(list.server_version.as_deref(), Some("0.8.1"));
        assert_eq!(list.switches_error, None);
        let names: Vec<&str> = list.mods.iter().map(|m| &*m.file_name).collect();
        assert_eq!(names, ["Banners.ZIP", "Broken.jar", "Garden", "Nameless.zip", "Walls.jar"]);

        let walls = &list.mods[4];
        assert_eq!(walls.kind, HytaleModKind::PluginWithAssets);
        assert_eq!(walls.id.as_deref(), Some("Castle:Walls"));
        assert_eq!(&*walls.name, "Walls");
        assert_eq!(walls.version.as_deref(), Some("1.2.0"));
        assert_eq!(walls.description.as_deref(), Some("Stone walls"));
        assert_eq!(walls.authors.len(), 1);
        assert!(walls.enabled && walls.problems.is_empty(), "{walls:?}");

        assert_eq!(list.mods[0].kind, HytaleModKind::AssetPack);
        assert!(list.mods[2].folder && list.mods[2].kind == HytaleModKind::AssetPack);
        for broken in [&list.mods[1], &list.mods[3]] {
            assert!(!broken.enabled && broken.id.is_none());
            assert!(matches!(broken.problems[..], [HytaleModProblem::Unreadable(_)]), "{broken:?}");
        }
    }

    #[test]
    fn problems_are_found_as_the_server_finds_them() {
        let folder = Folder::new("problems");
        server_jar(&folder, "0.9.0-pre.1.1");
        let mods = folder.mods();
        let plugin = |file: &str, group: &str, name: &str, extra: &str| {
            archive(&mods.join(file), &[("manifest.json", &manifest(group, name, extra))]);
        };
        // >=0.8.0 doesn't cover a pre-release
        plugin("Old.jar", "Castle", "Old", "");
        plugin(
            "Fresh.jar",
            "Castle",
            "Fresh",
            r#", "ServerVersion": ">=0.9.0-pre.1", "Dependencies": {"Hytale:AssetEditor": "*", "Castle:Old": ">=1.0.0", "Castle:Gone": "*", "Castle:Off": "*", "Castle:Picky": "^2.0.0"}"#,
        );
        plugin("Off.jar", "Castle", "Off", r#", "DisabledByDefault": true"#);
        plugin("Picky.jar", "Castle", "Picky", r#", "ServerVersion": "*""#);
        archive(
            &mods.join("Unversioned.jar"),
            &[("manifest.json", r#"{"Group": "Castle", "Name": "Loose"}"#)],
        );
        // The same plugin twice, and a pack sharing a plugin's name, which doesn't clash. Twins
        // that are off are both skipped, which the server is fine with.
        plugin("Twin-1.jar", "Castle", "Twin", r#", "ServerVersion": "*""#);
        plugin("Twin-2.jar", "Castle", "Twin", r#", "ServerVersion": "*""#);
        plugin("Asleep-1.jar", "Castle", "Asleep", r#", "DisabledByDefault": true"#);
        plugin("Asleep-2.jar", "Castle", "Asleep", r#", "DisabledByDefault": true"#);
        archive(
            &mods.join("Picky.zip"),
            &[("manifest.json", &manifest("Castle", "Picky", r#", "ServerVersion": "*""#))],
        );

        let list = list(&folder.server()).unwrap();
        let problems = |file: &str| {
            let found = list.mods.iter().find(|m| &*m.file_name == file).unwrap();
            (found.enabled, found.problems.to_vec())
        };
        assert_eq!(
            problems("Old.jar"),
            (
                true,
                vec![HytaleModProblem::ServerVersion {
                    wanted: ">=0.8.0".into()
                }]
            )
        );
        assert_eq!(
            problems("Fresh.jar"),
            (
                true,
                vec![
                    HytaleModProblem::MissingDependency {
                        id: "Castle:Gone".into()
                    },
                    HytaleModProblem::MissingDependency {
                        id: "Castle:Off".into()
                    },
                    HytaleModProblem::DependencyVersion {
                        id: "Castle:Picky".into(),
                        wanted: "^2.0.0".into(),
                        installed: "1.2.0".into(),
                    },
                ]
            )
        );
        // Turned off, so the server doesn't check it
        assert_eq!(problems("Off.jar"), (false, vec![]));
        assert_eq!(problems("Unversioned.jar"), (true, vec![HytaleModProblem::NoServerVersion]));
        assert_eq!(problems("Twin-1.jar"), (true, vec![HytaleModProblem::Duplicate]));
        assert_eq!(problems("Twin-2.jar"), (true, vec![HytaleModProblem::Duplicate]));
        assert_eq!(problems("Asleep-1.jar"), (false, vec![]));
        assert_eq!(problems("Picky.jar"), (true, vec![]));
        assert_eq!(problems("Picky.zip"), (true, vec![]));
    }

    #[test]
    fn switches_are_saved_by_the_mods_own_name() {
        let folder = Folder::new("switches");
        server_jar(&folder, "0.8.1");
        archive(
            &folder.mods().join("walls-v2.jar"),
            &[("manifest.json", &manifest("Castle", "Walls", ""))],
        );
        archive(&folder.mods().join("Broken.jar"), &[("plugin.yml", "")]);

        set_enabled(&folder.server(), "walls-v2.jar", false).unwrap();
        assert!(
            folder.config().contains("\"Castle:Walls\": {\n      \"Enabled\": false"),
            "{}",
            folder.config()
        );
        assert!(!list(&folder.server()).unwrap().mods[1].enabled);
        set_enabled(&folder.server(), "walls-v2.jar", true).unwrap();
        assert!(list(&folder.server()).unwrap().mods[1].enabled);

        for bad in ["Broken.jar", "missing.jar", "../walls-v2.jar", "", "notes.txt"] {
            assert!(set_enabled(&folder.server(), bad, false).is_err(), "{bad}");
        }

        // A file the server can't read leaves the switches alone
        std::fs::write(folder.server().join(CONFIG_FILE), r#"{"Version": 3}"#).unwrap();
        let list = list(&folder.server()).unwrap();
        assert!(list.switches_error.unwrap().contains("older format"));
        assert!(set_enabled(&folder.server(), "walls-v2.jar", false).is_err());
        assert_eq!(folder.config(), r#"{"Version": 3}"#);
    }

    #[test]
    fn updates_replace_one_package_or_leave_it_alone() {
        let folder = Folder::new("replace");
        let (mods, downloads) = (folder.mods(), folder.downloads());
        archive(&mods.join("Walls-1.0.jar"), &[("manifest.json", &manifest("Castle", "Walls", ""))]);
        archive(&mods.join("Banners.zip"), &[("manifest.json", &manifest("Castle", "Banners", ""))]);
        archive(&downloads.join("Walls-2.0.jar"), &[("manifest.json", &manifest("Castle", "Walls", ""))]);
        archive(&downloads.join("Banners.jar"), &[("manifest.json", &manifest("Castle", "Banners", ""))]);
        archive(&downloads.join("Broken.jar"), &[("plugin.yml", "")]);
        std::fs::create_dir(mods.join("Walls")).unwrap();

        // A package that isn't a mod, or is another installed mod, leaves the old one in place
        for bad in ["Broken.jar", "Banners.jar"] {
            assert!(replace(&folder.server(), "Walls-1.0.jar", &downloads.join(bad)).is_err(), "{bad}");
            assert!(mods.join("Walls-1.0.jar").is_file(), "{bad}");
        }
        // Folders aren't replaced, and only listed packages are
        assert!(replace(&folder.server(), "Walls", &downloads.join("Walls-2.0.jar")).is_err());
        assert!(replace(&folder.server(), "../Walls-1.0.jar", &downloads.join("Walls-2.0.jar")).is_err());

        let added = replace(&folder.server(), "Walls-1.0.jar", &downloads.join("Walls-2.0.jar")).unwrap();
        assert_eq!(added, "Walls-2.0.jar");
        assert!(!mods.join("Walls-1.0.jar").exists());
        assert!(mods.join("Walls-2.0.jar").is_file());
        assert!(mods.join("Walls").is_dir(), "the plugin's data stays");
        let leftovers: Vec<_> = std::fs::read_dir(&mods)
            .unwrap()
            .flatten()
            .filter(|entry| entry.file_name().to_string_lossy().starts_with(ADDING_PREFIX))
            .collect();
        assert!(leftovers.is_empty());

        // A package an interrupted update moved aside is never cleared away
        std::fs::write(mods.join(format!("{ADDING_PREFIX}1.old")), "only copy").unwrap();
        std::fs::write(mods.join(format!("{ADDING_PREFIX}2.part")), "partial").unwrap();
        clear_partial(&mods);
        assert!(mods.join(format!("{ADDING_PREFIX}1.old")).exists());
        assert!(!mods.join(format!("{ADDING_PREFIX}2.part")).exists());
    }

    #[test]
    fn packages_are_checked_before_any_is_added() {
        let folder = Folder::new("add");
        let downloads = folder.downloads();
        archive(&downloads.join("Walls.jar"), &[("manifest.json", &manifest("Castle", "Walls", ""))]);
        archive(&downloads.join("Banners.zip"), &[("manifest.json", &manifest("Castle", "Banners", ""))]);
        archive(&downloads.join("Walls-copy.jar"), &[("manifest.json", &manifest("Castle", "Walls", ""))]);
        archive(&downloads.join("Broken.jar"), &[("plugin.yml", "")]);
        std::fs::write(downloads.join("notes.txt"), "hi").unwrap();
        std::fs::remove_dir(folder.mods()).unwrap();

        // One bad package stops the whole batch, before anything is copied
        for bad in ["Broken.jar", "notes.txt", "Walls-copy.jar", "Missing.jar"] {
            let paths = [downloads.join("Walls.jar"), downloads.join(bad)];
            assert!(add(&folder.server(), &paths).is_err(), "{bad}");
            assert!(!folder.mods().exists(), "{bad}");
        }

        let added = add(&folder.server(), &[downloads.join("Walls.jar"), downloads.join("Banners.zip")]).unwrap();
        assert_eq!(added, ["Walls.jar", "Banners.zip"]);
        let in_mods: Vec<String> = std::fs::read_dir(folder.mods())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        assert_eq!(in_mods.len(), 2, "{in_mods:?}");

        // Already there by file name, or as the same mod under another name
        let err = add(&folder.server(), &[downloads.join("Walls.jar")]).unwrap_err();
        assert!(err.contains("already a Walls.jar"), "{err}");
        let err = add(&folder.server(), &[downloads.join("Walls-copy.jar")]).unwrap_err();
        assert!(err.contains("Castle:Walls"), "{err}");
    }

    #[test]
    fn only_packages_are_removed() {
        let folder = Folder::new("remove");
        let mods = folder.mods();
        archive(&mods.join("Walls.jar"), &[("manifest.json", &manifest("Castle", "Walls", ""))]);
        std::fs::create_dir(mods.join("Castle_Walls")).unwrap();
        std::fs::create_dir(mods.join("Garden")).unwrap();
        std::fs::write(mods.join("Garden").join("manifest.json"), manifest("Castle", "Garden", "")).unwrap();

        for bad in ["Garden", "Castle_Walls", "../Server", "Missing.jar", ""] {
            assert!(remove(&folder.server(), bad).is_err(), "{bad}");
        }
        assert!(mods.join("Garden").join("manifest.json").exists());

        remove(&folder.server(), "Walls.jar").unwrap();
        assert!(!mods.join("Walls.jar").exists());
        // The plugin's data stays
        assert!(mods.join("Castle_Walls").is_dir());
    }

    #[cfg(unix)]
    #[test]
    fn links_are_listed_but_never_removed() {
        let folder = Folder::new("links");
        let target = folder.downloads().join("Walls.jar");
        archive(&target, &[("manifest.json", &manifest("Castle", "Walls", ""))]);
        std::os::unix::fs::symlink(&target, folder.mods().join("Walls.jar")).unwrap();

        let list = list(&folder.server()).unwrap();
        assert_eq!(list.mods[0].id.as_deref(), Some("Castle:Walls"));
        assert!(remove(&folder.server(), "Walls.jar").is_err());
        assert!(target.exists());
    }
}
