use std::{fs, path::Path, sync::Arc};

use anyhow::{Context, Result, bail};
use bridge::modal_action::{ModalAction, ProgressTracker, ProgressTrackerFinishType};
use schema::{
    instance::InstanceConfiguration,
    server::{ServerConfiguration, ServerCustomJar, ServerPlatform, parse_server_properties},
};
use serde::Deserialize;

use crate::BackendState;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AtLauncherServer {
    name: String,
    minecraft_version: String,
    loader_version: Option<AtLauncherServerLoader>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AtLauncherServerLoader {
    #[serde(rename = "type")]
    name: String,
    raw_version: Option<String>,
    version: String,
}

pub(super) async fn import_servers(backend: Arc<BackendState>, paths: Vec<Arc<Path>>, modal: ModalAction) {
    if paths.is_empty() {
        modal.set_finished();
        return;
    }

    let servers_dir = backend.directories.servers_dir.clone();
    let progress = modal.clone();
    let outcome = tokio::task::spawn_blocking(move || {
        let overall = progress.push_tracker("Importing ATLauncher servers".into());
        overall.set_total(paths.len());
        let mut failures = Vec::new();
        for source in paths {
            if progress.has_requested_cancel() {
                break;
            }
            let label = source.file_name().unwrap_or(source.as_os_str()).to_string_lossy();
            let copy = progress.push_tracker(format!("Importing server {label}").into());
            let result = import_server(&source, &servers_dir, &copy, &progress);
            if progress.has_requested_cancel() {
                copy.set_finished(ProgressTrackerFinishType::Fast);
                break;
            }
            copy.set_finished(ProgressTrackerFinishType::from_err(result.is_err()));
            overall.add_count(1);
            if let Err(error) = result {
                log::warn!("Unable to import ATLauncher server {}: {error:#}", source.display());
                failures.push(format!("{label}: {error:#}"));
            }
        }
        overall.set_finished(ProgressTrackerFinishType::from_err(!failures.is_empty()));
        failures
    })
    .await;

    match outcome {
        Ok(failures) if failures.is_empty() => modal.set_finished(),
        Ok(failures) => modal.set_finished_with_error(failures.join("\n").into()),
        Err(error) => modal.set_finished_with_error(format!("Server import was interrupted: {error}").into()),
    }
}

fn import_server(source: &Path, servers_dir: &Path, progress: &ProgressTracker, modal: &ModalAction) -> Result<()> {
    let source = source.canonicalize()?;
    let source_info = fs::read(source.join("server.json")).context("Reading server.json")?;
    let metadata: AtLauncherServer = serde_json::from_slice(&source_info).context("Parsing server.json")?;
    let name = sanitize_filename::sanitize_with_options(
        metadata.name.trim(),
        sanitize_filename::Options {
            windows: true,
            ..Default::default()
        },
    );
    let name = name.trim_start_matches('.').trim();
    let name = if name.is_empty() { "Imported server" } else { name };

    // Reserve the destination first. Write its config last so the servers watcher only loads
    // the instance once the world and its files are in place.
    fs::create_dir_all(servers_dir)?;
    let servers_dir = servers_dir.canonicalize()?;
    if servers_dir.starts_with(&source) {
        bail!("The server cannot be imported into its own folder");
    }
    let mut config = metadata.configuration()?;
    let name = crate::fs::unique_name(&servers_dir, name, true);
    let destination = servers_dir.join(&*name);
    fs::create_dir(&destination).context("Creating the server folder")?;

    let result = (|| -> Result<()> {
        let game_dir = destination.join(".minecraft");
        fs::create_dir(&game_dir)?;
        crate::fs::copy_server_content(&source, &game_dir, &|copied, total| {
            progress.set_total(total as usize);
            progress.set_count(copied as usize);
            !modal.has_requested_cancel()
        })
        .context("Copying server files")?;

        let server = config.server.as_mut().expect("server import configuration");
        server.eula_accepted = fs::read_to_string(game_dir.join("eula.txt")).is_ok_and(|text| {
            parse_server_properties(&text)
                .iter()
                .rfind(|entry| &*entry.key == "eula")
                .is_some_and(|entry| entry.value.eq_ignore_ascii_case("true"))
        });
        server.custom_jar =
            installed_jar(&game_dir, server.platform, &metadata.minecraft_version).map(|file| ServerCustomJar {
                enabled: true,
                file: file.into(),
            });

        if game_dir.join("server.png").is_file() {
            fs::copy(game_dir.join("server.png"), destination.join("icon.png")).context("Copying server icon")?;
        }
        crate::fs::write_safe(&destination.join("info_v1.json"), &serde_json::to_vec(&config)?)
            .context("Saving imported server settings")?;
        Ok(())
    })();

    if result.is_err()
        && let Err(error) = fs::remove_dir_all(&destination)
    {
        log::warn!("Unable to remove incomplete server import {}: {error}", destination.display());
    }
    result
}

impl AtLauncherServer {
    fn configuration(&self) -> Result<InstanceConfiguration> {
        let minecraft_version = &self.minecraft_version;
        if !valid_version(minecraft_version) {
            bail!("Invalid Minecraft version in server.json");
        }
        let platform = match self.loader_version.as_ref().map(|loader| loader.name.to_ascii_lowercase()).as_deref() {
            None | Some("vanilla") => ServerPlatform::Vanilla,
            Some("fabric") => ServerPlatform::Fabric,
            Some("forge") => ServerPlatform::Forge,
            Some("neoforge") => ServerPlatform::NeoForge,
            Some("paper") => ServerPlatform::Paper,
            Some("purpur") => ServerPlatform::Purpur,
            Some(name) => bail!("Pandora does not support importing {name} servers"),
        };

        let mut config = InstanceConfiguration::new(minecraft_version.as_str().into(), platform.loader());
        config.server = Some(ServerConfiguration::new(platform));
        if let Some(loader) = &self.loader_version
            && platform.uses_mods()
        {
            let version = loader.raw_version.as_deref().filter(|v| !v.is_empty()).unwrap_or(&loader.version);
            if !valid_version(version) {
                bail!("Invalid {} loader version in server.json", platform.pretty_name());
            }
            let forge_prefix = format!("{minecraft_version}-");
            config.preferred_loader_version =
                Some(if platform == ServerPlatform::Forge && !version.starts_with(&forge_prefix) {
                    format!("{forge_prefix}{version}").as_str().into()
                } else {
                    version.into()
                });
        }
        Ok(config)
    }
}

fn valid_version(version: &str) -> bool {
    version.bytes().any(|byte| byte.is_ascii_alphanumeric())
        && version.bytes().all(|byte| byte.is_ascii_alphanumeric() || b".-_+".contains(&byte))
}

fn installed_jar(game_dir: &Path, platform: ServerPlatform, version: &str) -> Option<String> {
    let known_name = match platform {
        ServerPlatform::Vanilla => format!("minecraft_server.{version}.jar"),
        ServerPlatform::Fabric => "fabric-server-launch.jar".to_owned(),
        ServerPlatform::Paper | ServerPlatform::Purpur => {
            let prefix = format!("{}-", platform.pretty_name().to_ascii_lowercase());
            let mut candidates = fs::read_dir(game_dir).ok()?.flatten().filter_map(|entry| {
                let name = entry.file_name().into_string().ok()?;
                (name.starts_with(&prefix) && name.ends_with(".jar") && entry.path().is_file()).then_some(name)
            });
            let candidate = candidates.next()?;
            // Leave ambiguous directories to the normal platform downloader.
            return candidates.next().is_none().then_some(candidate);
        },
        // The normal Forge and NeoForge provisioner reuses their installed libraries and
        // selects the platform-specific Java arguments itself.
        _ => return None,
    };
    game_dir.join(&known_name).is_file().then_some(known_name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    struct TestDirectory(PathBuf);

    impl TestDirectory {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!("pandora-server-import-{}", uuid::Uuid::new_v4()));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    const FABRIC_SERVER: &str = r#"{
        "name": "Fabric Survival", "minecraftVersion": "1.21.1",
        "loaderVersion": { "type": "Fabric", "version": "0.16.10", "rawVersion": "0.16.10" }
    }"#;

    #[test]
    fn scans_server_only_and_imports_an_independent_copy() {
        let root = TestDirectory::new();
        let launcher_root = root.0.join("ATLauncher");
        let source = launcher_root.join("servers/FabricSurvival");
        fs::create_dir_all(source.join("world/region")).unwrap();
        fs::write(source.join("server.json"), FABRIC_SERVER).unwrap();
        fs::write(source.join("world/region/r.0.0.mca"), "world data").unwrap();
        fs::write(source.join("server.properties"), "server-port=25566\n").unwrap();
        fs::write(source.join("eula.txt"), "# Accepted in ATLauncher\neula=true\n").unwrap();
        fs::write(source.join("fabric-server-launch.jar"), "test jar").unwrap();

        let scan = super::super::get_import_from_other_launcher_job(
            bridge::import::OtherLauncher::ATLauncher,
            launcher_root.into(),
        )
        .unwrap();
        assert!(scan.paths.is_empty());
        assert_eq!(&*scan.server_paths[0], source.as_path());

        let destination = root.0.join("Pandora/servers");
        let progress = ModalAction::default().push_tracker("Import".into());
        import_server(&scan.server_paths[0], &destination, &progress, &ModalAction::default()).unwrap();
        import_server(&scan.server_paths[0], &destination, &progress, &ModalAction::default()).unwrap();
        assert_eq!(fs::read_dir(&destination).unwrap().count(), 2);
        let cancelled = ModalAction::default();
        cancelled.request_cancel.cancel();
        assert!(import_server(&source, &destination, &progress, &cancelled).is_err());
        assert_eq!(fs::read_dir(&destination).unwrap().count(), 2);
        let server_dir = destination.join("Fabric Survival");
        let config: InstanceConfiguration =
            serde_json::from_slice(&fs::read(server_dir.join("info_v1.json")).unwrap()).unwrap();
        assert_eq!(config.minecraft_version.as_str(), "1.21.1");
        assert_eq!(config.preferred_loader_version.unwrap().as_str(), "0.16.10");
        let server = config.server.unwrap();
        assert_eq!(server.platform, ServerPlatform::Fabric);
        assert!(server.eula_accepted);
        assert_eq!(server.active_custom_jar(), Some("fabric-server-launch.jar"));

        let game_dir = server_dir.join(".minecraft");
        assert_eq!(fs::read_to_string(game_dir.join("world/region/r.0.0.mca")).unwrap(), "world data");
        fs::write(game_dir.join("server.properties"), "server-port=25567\n").unwrap();
        assert_eq!(fs::read_to_string(source.join("server.properties")).unwrap(), "server-port=25566\n");
    }

    #[test]
    fn preserves_forge_version_and_rejects_unsupported_loaders() {
        let mut metadata: AtLauncherServer = serde_json::from_str(
            r#"{
            "name": "Forge World", "minecraftVersion": "1.20.1",
            "loaderVersion": { "type": "Forge", "version": "47.4.0" }
        }"#,
        )
        .unwrap();
        let config = metadata.configuration().unwrap();
        assert_eq!(config.server.unwrap().platform, ServerPlatform::Forge);
        assert_eq!(config.preferred_loader_version.unwrap().as_str(), "1.20.1-47.4.0");

        metadata.loader_version.as_mut().unwrap().name = "Quilt".to_owned();
        assert!(metadata.configuration().unwrap_err().to_string().contains("quilt"));
    }

    #[cfg(unix)]
    #[test]
    fn failed_copy_leaves_no_partial_server_or_external_links() {
        let root = TestDirectory::new();
        let source = root.0.join("source");
        let outside = root.0.join("other-server");
        let destination = root.0.join("servers");
        fs::create_dir(&source).unwrap();
        fs::create_dir(&outside).unwrap();
        fs::write(source.join("server.json"), FABRIC_SERVER).unwrap();
        std::os::unix::fs::symlink(&outside, source.join("world")).unwrap();

        let progress = ModalAction::default().push_tracker("Import".into());
        let result = import_server(&source, &destination, &progress, &ModalAction::default()).unwrap_err();
        assert!(format!("{result:#}").contains("points outside the server folder"));
        assert_eq!(fs::read_dir(&destination).unwrap().count(), 0);
        assert!(source.join("world").is_dir());
    }
}
