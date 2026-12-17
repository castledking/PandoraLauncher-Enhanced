//! Downloads the official Pumpkin server and prepares it for Pandora's piped console.

use std::{
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

use bridge::modal_action::ProgressTracker;
use serde::Deserialize;
use ustr::Ustr;

use super::provision::{ProvisionError, ProvisionedServer, ServerLaunchTarget};
use crate::BackendState;

const REPO: &str = "https://github.com/Pumpkin-MC/Pumpkin";
const CACHE_LIFETIME: Duration = Duration::from_secs(600);
const RELEASES: &str = "https://api.github.com/repos/Pumpkin-MC/Pumpkin/releases?per_page=100";

fn asset_name() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => Some("pumpkin-X64-Linux"),
        ("linux", "aarch64") => Some("pumpkin-ARM64-Linux"),
        ("macos", "aarch64") => Some("pumpkin-ARM64-macOS"),
        ("windows", "x86_64") => Some("pumpkin-X64-Windows.exe"),
        ("windows", "aarch64") => Some("pumpkin-ARM64-Windows.exe"),
        _ => None,
    }
}

fn java_version(tag: &str) -> Option<&str> {
    fn numeric_version(version: &str) -> bool {
        version.len() <= 32
            && version.split('.').count() >= 2
            && version
                .split('.')
                .all(|part| !part.is_empty() && part.bytes().all(|c| c.is_ascii_digit()))
    }

    let (pumpkin, games) = tag.split_once('+')?;
    let (java, bedrock) = games.split_once('-')?;
    (numeric_version(pumpkin) && numeric_version(java) && numeric_version(bedrock)).then_some(java)
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    digest: Option<String>,
}

#[derive(Clone)]
pub(super) struct PumpkinRelease {
    tag: Ustr,
    pub(super) version: Ustr,
    sha256: String,
}

fn select_release(release: Release, name: &str) -> Option<PumpkinRelease> {
    if release.draft || release.prerelease {
        return None;
    }
    let version = java_version(&release.tag_name)?;
    let asset = release.assets.into_iter().find(|asset| asset.name == name)?;
    let checksum = asset.digest.as_deref()?.strip_prefix("sha256:")?;
    valid_sha256(checksum).then(|| PumpkinRelease {
        tag: release.tag_name.as_str().into(),
        version: version.into(),
        sha256: checksum.to_owned(),
    })
}

fn valid_sha256(checksum: &str) -> bool {
    checksum.len() == 64 && checksum.bytes().all(|c| c.is_ascii_hexdigit())
}

impl BackendState {
    pub(super) async fn pumpkin_releases(&self) -> Result<Vec<PumpkinRelease>, ProvisionError> {
        let Some(name) = asset_name() else {
            return Ok(Vec::new());
        };
        let mut cache = self.servers.pumpkin_releases.lock().await;
        if let Some((fetched, releases)) = &*cache
            && fetched.elapsed() < CACHE_LIFETIME
        {
            return Ok(releases.clone());
        }

        let client = self.http_client_provider.client();
        let response = client
            .get(RELEASES)
            .send()
            .await
            .map_err(|err| format!("Unable to list PumpkinMC releases: {err}"))?;
        let releases: Vec<PumpkinRelease> =
            if matches!(response.status(), reqwest::StatusCode::FORBIDDEN | reqwest::StatusCode::TOO_MANY_REQUESTS) {
                // GitHub's anonymous REST quota is shared by users behind the same IP.
                // The releases site can still resolve the latest stable tag and its checksum asset.
                let latest = client
                    .get(format!("{REPO}/releases/latest"))
                    .send()
                    .await
                    .and_then(reqwest::Response::error_for_status)
                    .map_err(|err| format!("Unable to find the latest PumpkinMC release: {err}"))?;
                let tag = latest
                    .url()
                    .path()
                    .strip_prefix("/Pumpkin-MC/Pumpkin/releases/tag/")
                    .ok_or("GitHub did not identify a stable PumpkinMC release")?
                    .replace("%2B", "+");
                self.pumpkin_release_checksum(&tag, name).await?.into_iter().collect()
            } else {
                let releases: Vec<Release> = response
                    .error_for_status()
                    .map_err(|err| format!("Unable to list PumpkinMC releases: {err}"))?
                    .json()
                    .await
                    .map_err(|err| format!("Unable to read PumpkinMC releases: {err}"))?;
                releases.into_iter().filter_map(|release| select_release(release, name)).collect()
            };

        *cache = Some((Instant::now(), releases.clone()));
        Ok(releases)
    }

    async fn pumpkin_release_checksum(&self, tag: &str, name: &str) -> Result<Option<PumpkinRelease>, ProvisionError> {
        let version = java_version(tag).ok_or("Unrecognized PumpkinMC release tag")?;
        let response = self
            .http_client_provider
            .redirecting()
            .get(format!("{REPO}/releases/download/{tag}/checksums.sha256"))
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
            .map_err(|err| format!("Unable to verify PumpkinMC release {tag}: {err}"))?;
        let text = response
            .text()
            .await
            .map_err(|err| format!("Unable to read PumpkinMC checksums: {err}"))?;
        Ok(text.lines().find_map(|line| {
            let (checksum, filename) = line.split_once(char::is_whitespace)?;
            (filename.trim() == name && valid_sha256(checksum)).then(|| PumpkinRelease {
                tag: tag.into(),
                version: version.into(),
                sha256: checksum.to_owned(),
            })
        }))
    }

    pub(super) async fn provision_pumpkin(
        self: &Arc<Self>,
        server_dir: &Path,
        version: Ustr,
        build: Option<Ustr>,
        tracker: &ProgressTracker,
    ) -> Result<ProvisionedServer, ProvisionError> {
        let name = asset_name().ok_or("PumpkinMC has no official binary for this system")?;
        let binary = |tag| format!("{tag}-{name}");
        let (tag, executable) = if let Some(tag) = build
            && java_version(tag.as_str()) == Some(version.as_str())
            && server_dir.join(binary(tag)).is_file()
        {
            (tag, binary(tag))
        } else {
            let release = match build {
                Some(tag) if java_version(tag.as_str()) == Some(version.as_str()) => self
                    .pumpkin_release_checksum(tag.as_str(), name)
                    .await?
                    .ok_or_else(|| format!("PumpkinMC release {tag} has no verified build for this system"))?,
                _ => self
                    .pumpkin_releases()
                    .await?
                    .into_iter()
                    .find(|release| release.version == version)
                    .ok_or_else(|| format!("PumpkinMC has no official build of Minecraft {version} for this system"))?,
            };
            let executable = binary(release.tag);
            // The URL is assembled from a validated release tag and the host's fixed asset name.
            let url = format!("{REPO}/releases/download/{}/{name}", release.tag);
            self.download_server_file(&url, &server_dir.join(&executable), Some(&release.sha256), tracker)
                .await?;
            (release.tag, executable)
        };

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(server_dir.join(&executable), std::fs::Permissions::from_mode(0o755))
                .map_err(|err| format!("Unable to make PumpkinMC executable: {err}"))?;
        }
        Ok(ProvisionedServer {
            target: ServerLaunchTarget::Native { executable },
            build: Some(tag),
        })
    }
}

/// The server fills missing settings with its defaults on startup. These are the settings
/// Pandora needs for a Java server and a console driven through stdin.
pub(super) fn prepare_config(server_dir: &Path) -> Result<(), String> {
    use toml_edit::{DocumentMut, value};

    let path = server_dir.join("pumpkin.toml");
    let mut config = match std::fs::read_to_string(&path) {
        Ok(contents) => contents.parse::<DocumentMut>().map_err(|err| format!("Invalid pumpkin.toml: {err}"))?,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => r#"
[networking.bedrock]
enabled = false

[networking.bedrock.nethernet]
enabled = false
"#
        .parse()
        .expect("valid default Pumpkin configuration"),
        Err(err) => return Err(format!("Unable to read pumpkin.toml: {err}")),
    };

    if let Some(commands) = config.get("commands") {
        if commands.get("use_console").and_then(toml_edit::Item::as_bool) == Some(true)
            && commands.get("use_tty").and_then(toml_edit::Item::as_bool) == Some(false)
        {
            return Ok(());
        }
        if !commands.is_table_like() {
            return Err("The commands section in pumpkin.toml must be a TOML table".into());
        }
    }
    config["commands"]["use_console"] = value(true);
    config["commands"]["use_tty"] = value(false);

    crate::fs::write_safe(&path, config.to_string().as_bytes())
        .map_err(|err| format!("Unable to save pumpkin.toml: {err}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(tag: &str, asset: &str, digest: Option<String>) -> Release {
        Release {
            tag_name: tag.into(),
            draft: false,
            prerelease: false,
            assets: vec![Asset {
                name: asset.into(),
                digest,
            }],
        }
    }

    #[test]
    fn discovery_needs_a_stable_tag_a_matching_asset_and_a_sha256() {
        let name = "pumpkin-X64-Linux";
        let tag = "0.3.0+26.4-26.70";
        let digest = format!("sha256:{}", "42".repeat(32));
        let matching = select_release(release(tag, name, Some(digest.clone())), name).unwrap();
        assert_eq!(matching.tag.as_str(), tag);
        assert_eq!(matching.version.as_str(), "26.4");
        assert!(select_release(release(tag, "pumpkin-X64-v3-Linux", Some(digest.clone())), name).is_none());
        assert!(select_release(release(tag, name, None), name).is_none());
        assert!(select_release(release(tag, name, Some("sha256:invalid".into())), name).is_none());
        assert!(select_release(release("0.1.0-dev+26.2-26.45", name, Some(digest.clone())), name).is_none());
        let mut pre = release(tag, name, Some(digest));
        pre.prerelease = true;
        assert!(select_release(pre, name).is_none());
    }

    #[test]
    fn config_updates_the_console_and_preserves_other_settings() {
        let dir = std::env::temp_dir().join(format!("pandora-pumpkin-config-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        let result = std::panic::catch_unwind(|| {
            let path = dir.join("pumpkin.toml");
            prepare_config(&dir).unwrap();
            let defaults = std::fs::read_to_string(&path).unwrap();
            assert!(defaults.contains("[networking.bedrock.nethernet]\nenabled = false"));
            let original = "# Keep this comment\n[commands]\nuse_tty = true\nlog_console = false\n\n[networking.java]\naddress = '127.0.0.1:25570'\n";
            std::fs::write(&path, original).unwrap();
            prepare_config(&dir).unwrap();
            let result = std::fs::read_to_string(&path).unwrap();
            assert!(result.contains("# Keep this comment"));
            assert!(result.contains("log_console = false"));
            assert!(result.contains("address = '127.0.0.1:25570'"));
            assert!(result.contains("use_tty = false"));
            assert!(result.contains("use_console = true"));
        });
        std::fs::remove_dir_all(dir).unwrap();
        result.unwrap();
    }
}
