//! Project Poseidon, the maintained continuation of CraftBukkit for Beta 1.7.3.

use std::{path::Path, sync::Arc};

use bridge::modal_action::ProgressTracker;
use serde::Deserialize;
use ustr::Ustr;

use super::provision::{ProvisionError, ProvisionedServer, ServerLaunchTarget};
use crate::BackendState;

const LATEST: &str = "https://api.github.com/repos/retromcorg/Project-Poseidon/releases/latest";

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
    digest: Option<String>,
}

impl Release {
    /// The server that runs on its own. The `original-` jar beside it is missing its libraries.
    fn server(&self) -> Option<&Asset> {
        self.assets
            .iter()
            .find(|asset| asset.name.starts_with("poseidon-craftbukkit-") && asset.name.ends_with(".jar"))
    }
}

/// Keeps the line editor in CraftBukkit's console from drawing its `>` prompt, over and over, into
/// output that isn't a terminal.
pub(super) fn console_args() -> Vec<Arc<str>> {
    vec!["-Djline.terminal=jline.UnsupportedTerminal".into()]
}

fn jar_name(build: &str) -> String {
    format!("poseidon-{build}.jar")
}

impl BackendState {
    // V2 is a release candidate and UberBukkit's release predates GitHub's
    // digest field. Pin both independently of the stable Poseidon channel.
    pub(super) async fn provision_beta_bukkit(
        self: &Arc<Self>,
        platform: schema::server::ServerPlatform,
        server_dir: &Path,
        version: Ustr,
        tracker: &ProgressTracker,
    ) -> Result<ProvisionedServer, ProvisionError> {
        use schema::server::ServerPlatform;
        if version != schema::server::POSEIDON_VERSION {
            return Err(format!("{} requires b1.7.3", platform.pretty_name()).into());
        }
        let (build, url, sha256) = match platform {
            ServerPlatform::PoseidonV2 => (
                "2.0.0-rc-5",
                "https://github.com/legacyminecraft/Project-Poseidon-V2/releases/download/2.0.0-rc-5/poseidon-server-2.0.0-rc-5-shaded.jar",
                "34a45f1eaf100c3e20184d4dd111d12eefea3c738bb8f59a088ade9a2a6e60fd",
            ),
            ServerPlatform::UberBukkit => (
                "2.0.2-241217-1442-3a5552b",
                "https://github.com/Moresteck/uberbukkit/releases/download/2.0.2-241217-1442-3a5552b/uberbukkit-2.0.2.jar",
                "66db4b0e9060791d9233dd2475e830a9e9b54da9415539ddcecc738aeb02ce50",
            ),
            _ => unreachable!(),
        };
        let jar = url.rsplit('/').next().unwrap();
        self.download_server_file(url, &server_dir.join(jar), Some(sha256), tracker).await?;
        Ok(ProvisionedServer {
            target: ServerLaunchTarget::Java {
                jar: jar.into(),
                extra_args: console_args(),
            },
            build: Some(build.into()),
        })
    }

    /// Installs the latest build, or carries on with the installed one when GitHub can't be asked,
    /// which only answers so many requests an hour.
    pub(super) async fn provision_poseidon(
        self: &Arc<Self>,
        server_dir: &Path,
        version: Ustr,
        installed: Option<Ustr>,
        tracker: &ProgressTracker,
    ) -> Result<ProvisionedServer, ProvisionError> {
        if version != schema::server::POSEIDON_VERSION {
            return Err(format!("Project Poseidon only runs Minecraft Beta 1.7.3, not {version}").into());
        }

        let build = match self.install_latest_poseidon(server_dir, tracker).await {
            Ok(build) => build,
            Err(err) => match installed.filter(|build| server_dir.join(jar_name(build)).is_file()) {
                Some(build) => {
                    log::warn!("Starting the installed Project Poseidon {build}: {err}");
                    build
                },
                None => return Err(err),
            },
        };

        Ok(ProvisionedServer {
            target: ServerLaunchTarget::Java {
                jar: jar_name(&build).into(),
                extra_args: console_args(),
            },
            build: Some(build),
        })
    }

    async fn install_latest_poseidon(
        self: &Arc<Self>,
        server_dir: &Path,
        tracker: &ProgressTracker,
    ) -> Result<Ustr, ProvisionError> {
        let release: Release = self
            .http_client_provider
            .client()
            .get(LATEST)
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
            .map_err(|err| format!("Unable to find the latest Project Poseidon release: {err}"))?
            .json()
            .await
            .map_err(|err| format!("Unable to read the latest Project Poseidon release: {err}"))?;

        let jar = jar_name(&release.tag_name);
        if !crate::fs::is_single_component_path_str(&jar) {
            return Err("Project Poseidon's latest release has an unusable name".into());
        }
        let asset = release.server().ok_or("Project Poseidon's latest release has no server jar")?;
        let sha256 = asset
            .digest
            .as_deref()
            .and_then(|digest| digest.strip_prefix("sha256:"))
            .ok_or("Project Poseidon's latest release has no checksum")?;
        self.download_server_file(&asset.browser_download_url, &server_dir.join(&jar), Some(sha256), tracker)
            .await?;
        Ok(release.tag_name.as_str().into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_the_jar_that_runs_on_its_own() {
        let release: Release = serde_json::from_str(
            r#"{"tag_name":"1.1.12","assets":[
                {"name":"original-poseidon-craftbukkit-1.1.12.jar","browser_download_url":"https://example.com/thin","digest":null},
                {"name":"poseidon-craftbukkit-1.1.12.jar","browser_download_url":"https://example.com/server","digest":"sha256:00"}
            ]}"#,
        )
        .unwrap();
        assert_eq!(release.server().unwrap().browser_download_url, "https://example.com/server");
    }
}
