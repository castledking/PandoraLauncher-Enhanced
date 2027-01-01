//! A Modrinth project may mix Babric, Ornithe and modern builds. Check the selected
//! release and the downloaded artifact before making any changes to an instance.
use std::{io::Read, path::Path};

use schema::{
    modrinth::{ModrinthLoader, ModrinthProjectRequest, ModrinthProjectVersion, ModrinthSideRequirement},
    server::is_before_release,
};

use super::{BackendState, ContentInstall, ContentInstallError, ContentType, InstallTarget, Loader};
use crate::metadata::items::ModrinthProjectMetadataItem;

pub(super) fn strict_target(content: &ContentInstall) -> bool {
    content.loader.is_legacy_fabric_family()
        || (content.loader == Loader::Paper && is_before_release(&content.minecraft_version))
}

pub(super) fn check_curseforge(
    content: &ContentInstall,
    kind: &ContentType,
    file: &schema::curseforge::CurseforgeFile,
) -> Result<(), ContentInstallError> {
    if !needs_check(content, kind) {
        return Ok(());
    }
    let game = schema::curseforge::game_version_label(content.minecraft_version);
    if content.loader == Loader::Paper
        && matches!(kind, ContentType::BukkitPlugin)
        && file.game_versions.as_deref().is_some_and(|games| games.contains(&game))
    {
        return Ok(());
    }
    Err(ContentInstallError::Incompatible(format!(
        "Cannot verify this CurseForge file for {} {game}",
        content.loader.pretty_name()
    )))
}

pub(super) fn needs_check(content: &ContentInstall, kind: &ContentType) -> bool {
    strict_target(content)
        && !matches!(kind, ContentType::ResourcePack | ContentType::ShaderPack | ContentType::Datapack)
        && !kind.is_modpack()
}

impl BackendState {
    pub(super) async fn check_legacy_file(
        &self,
        content: &ContentInstall,
        version: &ModrinthProjectVersion,
        path: &Path,
        kind: &ContentType,
    ) -> Result<(), ContentInstallError> {
        if !needs_check(content, kind) {
            return Ok(());
        }
        let loader = content.loader;
        let game = content.minecraft_version;
        let reject = |why: &str| {
            ContentInstallError::Incompatible(format!(
                "{} ({}) cannot be installed on {} {game}: {why}",
                version.name.as_deref().unwrap_or(&version.project_id),
                version.id,
                loader.pretty_name()
            ))
        };
        let loaders = version.loaders.as_deref().unwrap_or_default();
        if !version.game_versions.as_deref().unwrap_or_default().contains(&game)
            || !loader.modrinth_candidates(&game).iter().any(|l| loaders.contains(l))
        {
            return Err(reject("no matching game and loader on this release"));
        }
        if loader == Loader::Paper {
            return matches!(kind, ContentType::BukkitPlugin)
                .then_some(())
                .ok_or_else(|| reject("expected a Bukkit plugin"));
        }
        let server = match content.target {
            InstallTarget::Instance(id) => self
                .instance_state
                .write()
                .instances
                .get_mut(id)
                .is_some_and(|instance| instance.configuration.get().server.is_some()),
            InstallTarget::NewInstance { .. } | InstallTarget::Folder(_) | InstallTarget::ReplacePack { .. } => false,
            InstallTarget::Library => return Ok(()),
        };
        let project = self
            .meta
            .fetch(ModrinthProjectMetadataItem(&ModrinthProjectRequest {
                project_id: version.project_id.clone(),
            }))
            .await?;
        let side = if server {
            project.server_side
        } else {
            project.client_side
        };
        if side == Some(ModrinthSideRequirement::Unsupported) {
            return Err(reject(if server { "client only" } else { "server only" }));
        }
        let ambiguous = loader == Loader::Babric && !loaders.contains(&ModrinthLoader::Babric);
        let path = path.to_owned();
        let ok = tokio::task::spawn_blocking(move || compatible_jar(&path, server, ambiguous))
            .await
            .map_err(|_| reject("could not inspect mod"))?;
        ok.then_some(())
            .ok_or_else(|| reject("incompatible mod environment or unverified mappings"))
    }
}

fn compatible_jar(path: &Path, server: bool, ambiguous: bool) -> bool {
    let Ok(file) = std::fs::File::open(path) else {
        return false;
    };
    let Ok(mut jar) = zip::ZipArchive::new(file) else {
        return false;
    };
    let Some(manifest) = jar
        .by_name("fabric.mod.json")
        .ok()
        .and_then(|file| serde_json::from_reader::<_, serde_json::Value>(file.take(1024 * 1024)).ok())
    else {
        return false;
    };
    let allowed = if server { "server" } else { "client" };
    if !matches!(manifest["environment"].as_str(), None | Some("*")) && manifest["environment"] != allowed {
        return false;
    }
    if !ambiguous {
        return true;
    }

    // A Fabric-only tag and a Beta version also occur on multi-version projects.
    // Require the exact normalized dependency and evidence of Babric intermediary
    // names. Ornithe uses net/minecraft/unmapped/C_* instead.
    if manifest["depends"]["minecraft"] != "1.0.0-beta.7.3" {
        return false;
    }
    let mut found = false;
    let compatible = check_classes(&mut jar, |bytes| {
        found |= memchr::memmem::find(bytes, b"net/minecraft/class_").is_some();
        memchr::memmem::find(bytes, b"net/minecraft/unmapped/").is_none()
    });
    compatible && found
}

// Even releases explicitly tagged Beta can import the post-Beta configuration
// API (e.g. BukkitVersion 0.3.1). Poseidon V1, V2 and UberBukkit all lack it.
pub(super) async fn check_beta_bukkit(path: &Path) -> Result<(), ContentInstallError> {
    let path = path.to_owned();
    let ok = tokio::task::spawn_blocking(move || {
        let Ok(file) = std::fs::File::open(path) else {
            return false;
        };
        let Ok(mut jar) = zip::ZipArchive::new(file) else {
            return false;
        };
        check_classes(&mut jar, |bytes| memchr::memmem::find(bytes, b"org/bukkit/configuration/").is_none())
    })
    .await
    .map_err(|_| ContentInstallError::Incompatible("Could not inspect plugin".into()))?;
    ok.then_some(()).ok_or_else(|| {
        ContentInstallError::Incompatible(
            "Cannot verify this Beta Bukkit plugin. It references a newer configuration API or could not be inspected."
                .into(),
        )
    })
}

fn check_classes(jar: &mut zip::ZipArchive<std::fs::File>, mut accept: impl FnMut(&[u8]) -> bool) -> bool {
    let mut budget = 32 * 1024 * 1024;
    let mut bytes = Vec::new();
    for i in 0..jar.len() {
        let Ok(entry) = jar.by_index(i) else { return false };
        if !entry.name().ends_with(".class") {
            continue;
        }
        bytes.clear();
        if entry.take(budget + 1).read_to_end(&mut bytes).is_err() || bytes.len() as u64 > budget {
            return false;
        }
        budget -= bytes.len() as u64;
        if !accept(&bytes) {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use zip::{ZipWriter, write::SimpleFileOptions};

    #[test]
    fn a_craftbukkit_build_number_is_not_a_beta_game_release() {
        let content = ContentInstall {
            target: InstallTarget::Library,
            loader: Loader::Paper,
            minecraft_version: "b1.7.3".into(),
            files: [].into(),
        };
        for game in ["CB 1060", "1.7.3", "Beta 1.7.3"] {
            let file = serde_json::from_value(serde_json::json!({
                "id": 123, "modId": 456, "fileName": "plugin.jar", "releaseType": 1,
                "fileLength": 10, "gameVersions": [game], "hashes": [], "dependencies": []
            }))
            .unwrap();
            assert_eq!(
                check_curseforge(&content, &ContentType::BukkitPlugin, &file).is_ok(),
                game == "Beta 1.7.3"
            );
        }
    }

    #[test]
    fn fabric_only_beta_files_require_positive_mapping_and_side_evidence() {
        let path = std::env::temp_dir().join(format!("{}.jar", uuid::Uuid::new_v4()));
        let write_mod = |side: &str, version: &str, reference: &str| {
            let mut jar = ZipWriter::new(std::fs::File::create(&path).unwrap());
            jar.start_file("fabric.mod.json", SimpleFileOptions::default()).unwrap();
            let json = serde_json::json!({"environment":side,"depends":{"minecraft":version}});
            jar.write_all(json.to_string().as_bytes()).unwrap();
            jar.start_file("Example.class", SimpleFileOptions::default()).unwrap();
            jar.write_all(reference.as_bytes()).unwrap();
            jar.finish().unwrap();
        };
        let beta = "1.0.0-beta.7.3";
        let babric = "net/minecraft/class_12";
        write_mod("client", beta, babric);
        assert!(compatible_jar(&path, false, true));
        assert!(!compatible_jar(&path, true, false));
        write_mod("server", beta, babric);
        assert!(!compatible_jar(&path, false, false));
        assert!(compatible_jar(&path, true, true));
        write_mod("*", beta, "net/minecraft/unmapped/C_123");
        assert!(!compatible_jar(&path, false, true));
        write_mod("*", "1.7.3", babric);
        assert!(!compatible_jar(&path, false, true));
        std::fs::remove_file(path).unwrap();
    }
}
