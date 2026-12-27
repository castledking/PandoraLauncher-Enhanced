//! Sugarcane, a Paper fork that comes in two editions: one on Paper and one on Canvas.
//!
//! What there is to download comes from the `PANDORA_LIST.txt` of its latest release, or from the
//! names of the jars on its releases when there is no such file. `docs/sugarcane/PANDORA_LIST.md`
//! describes the file.

use std::{
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

use bridge::modal_action::ProgressTracker;
use schema::server::ServerPlatform;
use serde::Deserialize;
use ustr::Ustr;

use super::provision::{ProvisionError, ProvisionedServer, ServerLaunchTarget};
use crate::BackendState;

const REPO: &str = "https://github.com/castledking/Sugarcane";
const RELEASES: &str = "https://api.github.com/repos/castledking/Sugarcane/releases?per_page=100";
const CACHE_LIFETIME: Duration = Duration::from_secs(600);

/// What Sugarcane asks for on every version, even where Minecraft itself would do with less.
pub(super) const MIN_JAVA: u32 = 25;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct SugarcaneBuild {
    /// Which edition it is: [`ServerPlatform::Sugarcane`] or [`ServerPlatform::SugarcaneCanvas`].
    platform: ServerPlatform,
    pub(super) version: Ustr,
    build: u32,
    java: u32,
    sha256: String,
    url: String,
}

#[derive(Deserialize)]
struct Release {
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
    digest: Option<String>,
}

fn edition(name: &str) -> Option<ServerPlatform> {
    match name.to_ascii_lowercase().as_str() {
        "paper" => Some(ServerPlatform::Sugarcane),
        "canvas" => Some(ServerPlatform::SugarcaneCanvas),
        _ => None,
    }
}

fn is_version(version: &str) -> bool {
    version.len() <= 32
        && version.starts_with(|c: char| c.is_ascii_digit())
        && version.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-'))
}

fn is_sha256(checksum: &str) -> bool {
    checksum.len() == 64 && checksum.bytes().all(|c| c.is_ascii_hexdigit())
}

/// A line of `PANDORA_LIST.txt`: `<minecraft> <edition> <build> <java> <sha256> <jar>`. Lines that
/// don't make sense are skipped rather than taking the rest of the list with them, so that there can
/// be editions and columns this launcher doesn't know about yet.
fn parse_line(line: &str) -> Option<SugarcaneBuild> {
    let mut columns = line.split_whitespace();
    let version = columns.next().filter(|version| is_version(version))?;
    let platform = edition(columns.next()?)?;
    let build = columns.next()?.parse().ok()?;
    let java = columns.next()?.parse().ok()?;
    let sha256 = columns.next().filter(|sha256| is_sha256(sha256))?.to_owned();
    let jar = columns.next()?;
    let url = if jar.starts_with("https://") {
        jar.to_owned()
    } else if jar.ends_with(".jar") && crate::fs::is_single_component_path_str(jar) {
        format!("{REPO}/releases/download/build-{build}/{jar}")
    } else {
        return None;
    };
    Some(SugarcaneBuild {
        platform,
        version: version.into(),
        build,
        java,
        sha256,
        url,
    })
}

fn parse_list(list: &str) -> Vec<SugarcaneBuild> {
    let builds = list
        .lines()
        .map(|line| line.trim_start_matches('\u{feff}').trim())
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .filter_map(|line| {
            let build = parse_line(line);
            if build.is_none() {
                log::debug!("Skipping a line of Sugarcane's PANDORA_LIST.txt: {line}");
            }
            build
        });
    newest(builds)
}

/// The build in a jar called `sugarcane-26.4.1-16.jar` or `sugarcane-26.4.1-canvas-16.jar`.
fn parse_asset(asset: Asset) -> Option<SugarcaneBuild> {
    let name = asset.name.strip_suffix(".jar")?.strip_prefix("sugarcane-")?;
    let (name, build) = name.rsplit_once('-')?;
    let (version, platform) = match name.rsplit_once('-') {
        Some((version, name)) => (version, edition(name)?),
        None => (name, ServerPlatform::Sugarcane),
    };
    let sha256 = asset.digest.as_deref()?.strip_prefix("sha256:")?;
    (is_version(version) && is_sha256(sha256)).then_some(SugarcaneBuild {
        platform,
        version: version.into(),
        build: build.parse().ok()?,
        java: MIN_JAVA,
        sha256: sha256.to_owned(),
        url: asset.browser_download_url,
    })
}

fn parse_releases(releases: Vec<Release>) -> Vec<SugarcaneBuild> {
    newest(
        releases
            .into_iter()
            .filter(|release| !release.draft && !release.prerelease)
            .flat_map(|release| release.assets)
            .filter_map(parse_asset),
    )
}

/// The highest build of every version and edition.
fn newest(builds: impl Iterator<Item = SugarcaneBuild>) -> Vec<SugarcaneBuild> {
    let mut newest: Vec<SugarcaneBuild> = Vec::new();
    for build in builds {
        match newest
            .iter_mut()
            .find(|other| (other.version, other.platform) == (build.version, build.platform))
        {
            Some(other) if other.build < build.build => *other = build,
            Some(_) => {},
            None => newest.push(build),
        }
    }
    newest
}

fn jar_name(platform: ServerPlatform, version: &str, build: impl std::fmt::Display) -> String {
    match platform {
        ServerPlatform::SugarcaneCanvas => format!("sugarcane-{version}-canvas-{build}.jar"),
        _ => format!("sugarcane-{version}-{build}.jar"),
    }
}

impl BackendState {
    async fn sugarcane_builds(&self) -> Result<Vec<SugarcaneBuild>, ProvisionError> {
        let mut cache = self.servers.sugarcane_builds.lock().await;
        if let Some((fetched, builds)) = &*cache
            && fetched.elapsed() < CACHE_LIFETIME
        {
            return Ok(builds.clone());
        }

        let builds = match self.sugarcane_list().await {
            Ok(Some(builds)) => builds,
            Ok(None) => self.sugarcane_releases().await?,
            Err(err) => {
                log::warn!("Unable to read Sugarcane's PANDORA_LIST.txt: {err}");
                self.sugarcane_releases().await?
            },
        };
        *cache = Some((Instant::now(), builds.clone()));
        Ok(builds)
    }

    /// What `PANDORA_LIST.txt` has, or `None` if the latest release comes without a usable one.
    async fn sugarcane_list(&self) -> Result<Option<Vec<SugarcaneBuild>>, String> {
        let response = self
            .http_client_provider
            .redirecting()
            .get(format!("{REPO}/releases/latest/download/PANDORA_LIST.txt"))
            .send()
            .await
            .map_err(|err| err.to_string())?;
        if response.status() == reqwest::StatusCode::NOT_FOUND {
            return Ok(None);
        }
        let list = response.error_for_status().map_err(|err| err.to_string())?.text().await;
        let builds = parse_list(&list.map_err(|err| err.to_string())?);
        Ok((!builds.is_empty()).then_some(builds))
    }

    async fn sugarcane_releases(&self) -> Result<Vec<SugarcaneBuild>, ProvisionError> {
        let releases: Vec<Release> = self
            .http_client_provider
            .client()
            .get(RELEASES)
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
            .map_err(|err| format!("Unable to list Sugarcane's releases: {err}"))?
            .json()
            .await
            .map_err(|err| format!("Unable to read Sugarcane's releases: {err}"))?;
        Ok(parse_releases(releases))
    }

    /// The Minecraft versions there are builds of an edition for.
    pub(super) async fn sugarcane_versions(&self, platform: ServerPlatform) -> Result<Vec<Ustr>, ProvisionError> {
        let builds = self.sugarcane_builds().await?;
        Ok(builds
            .into_iter()
            .filter(|build| build.platform == platform)
            .map(|build| build.version)
            .collect())
    }

    /// The Java an edition needs for `version`, as far as the builds that were looked up tell.
    pub(super) async fn sugarcane_java(&self, platform: ServerPlatform, version: Ustr) -> u32 {
        let cache = self.servers.sugarcane_builds.lock().await;
        cache
            .iter()
            .flat_map(|(_, builds)| builds)
            .find(|build| build.platform == platform && build.version == version)
            .map_or(MIN_JAVA, |build| build.java)
    }

    /// Installs the latest build, or carries on with the installed one when that can't be had.
    pub(super) async fn provision_sugarcane(
        self: &Arc<Self>,
        platform: ServerPlatform,
        server_dir: &Path,
        version: Ustr,
        installed: Option<Ustr>,
        tracker: &ProgressTracker,
    ) -> Result<ProvisionedServer, ProvisionError> {
        let build = match self.install_latest_sugarcane(platform, server_dir, version, tracker).await {
            Ok(build) => build,
            Err(err) => {
                match installed.filter(|build| server_dir.join(jar_name(platform, &version, build)).is_file()) {
                    Some(build) => {
                        log::warn!("Starting the installed {} build {build}: {err}", platform.pretty_name());
                        build
                    },
                    None => return Err(err),
                }
            },
        };

        Ok(ProvisionedServer {
            target: ServerLaunchTarget::Java {
                jar: jar_name(platform, &version, build).into(),
                extra_args: Vec::new(),
            },
            build: Some(build),
        })
    }

    async fn install_latest_sugarcane(
        self: &Arc<Self>,
        platform: ServerPlatform,
        server_dir: &Path,
        version: Ustr,
        tracker: &ProgressTracker,
    ) -> Result<Ustr, ProvisionError> {
        let build = self
            .sugarcane_builds()
            .await?
            .into_iter()
            .find(|build| build.platform == platform && build.version == version)
            .ok_or_else(|| format!("{} does not have a build for Minecraft {version}", platform.pretty_name()))?;
        let jar = server_dir.join(jar_name(platform, &version, build.build));
        self.download_server_file(&build.url, &jar, Some(&build.sha256), tracker).await?;
        Ok(build.build.to_string().into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SUM: &str = "3f3f2569cf230305bb83d0e16628119231c6503f224c43f722138f63717ef976";

    fn versions(builds: &[SugarcaneBuild], platform: ServerPlatform) -> Vec<(&str, u32)> {
        builds
            .iter()
            .filter(|build| build.platform == platform)
            .map(|build| (build.version.as_str(), build.build))
            .collect()
    }

    #[test]
    fn the_list_in_the_docs_works() {
        let docs = include_str!("../../../../docs/sugarcane/PANDORA_LIST.md");
        let example = docs.split("```text\n").nth(1).unwrap().split("```").next().unwrap();
        let builds = parse_list(example);
        assert_eq!(
            versions(&builds, ServerPlatform::Sugarcane),
            [("26.4.1", 16), ("26.3", 16), ("1.21.11", 14)]
        );
        assert_eq!(versions(&builds, ServerPlatform::SugarcaneCanvas), [("26.4.1", 16)]);
        assert_eq!(builds.len(), 4);
        assert!(builds.iter().all(|build| build.java == 25));
        assert_eq!(
            builds[0].url,
            "https://github.com/castledking/Sugarcane/releases/download/build-16/sugarcane-26.4.1-16.jar"
        );
        assert_eq!(
            builds[3].url,
            "https://github.com/castledking/Sugarcane-paper/releases/download/build-14/sugarcane-1.21.11-14.jar"
        );
    }

    #[test]
    fn a_line_that_makes_no_sense_leaves_the_others_alone() {
        let list = format!(
            "\u{feff}# comment\r\n\r\n\
             26.4.1 paper 9 25 {SUM} a.jar\r\n\
             26.4.1 PAPER 10 26 {SUM} b.jar stable\r\n\
             26.4.1 leaf 11 25 {SUM} c.jar\r\n\
             26.4.1 paper 12 25 nope d.jar\r\n\
             26.4.1 paper 13 25 {SUM} ../e.jar\r\n\
             26.4.1 paper 14 25 {SUM} http://example.com/f.jar\r\n\
             ../.. paper 15 25 {SUM} g.jar\r\n\
             26.4.1 paper\r\n"
        );
        let builds = parse_list(&list);
        assert_eq!(builds.len(), 1);
        assert_eq!((builds[0].build, builds[0].java), (10, 26), "the highest build, whatever the order");
        assert!(builds[0].url.ends_with("/build-10/b.jar"));
        assert!(parse_list("<html>Not found</html>").is_empty());
    }

    #[test]
    fn reads_the_jars_of_the_releases_when_there_is_no_list() {
        let asset = |name: &str| Asset {
            name: name.into(),
            browser_download_url: format!("https://example.com/{name}"),
            digest: Some(format!("sha256:{SUM}")),
        };
        let release = |prerelease, names: &[&str]| Release {
            draft: false,
            prerelease,
            assets: names.iter().map(|name| asset(name)).collect(),
        };
        let mut releases = vec![
            release(true, &["sugarcane-26.4.1-18.jar"]),
            release(
                false,
                &[
                    "sugarcane-26.4.1-17.jar",
                    "sugarcane-26.4.1-sources-17.jar",
                    "notes.txt",
                ],
            ),
            release(
                false,
                &[
                    "sugarcane-1.21.11-16.jar",
                    "sugarcane-26.4.1-16.jar",
                    "sugarcane-26.4.1-canvas-16.jar",
                ],
            ),
        ];
        releases[2].assets.push(Asset {
            digest: None,
            ..asset("sugarcane-26.3-16.jar")
        });
        let builds = parse_releases(releases);
        assert_eq!(versions(&builds, ServerPlatform::Sugarcane), [("26.4.1", 17), ("1.21.11", 16)]);
        assert_eq!(versions(&builds, ServerPlatform::SugarcaneCanvas), [("26.4.1", 16)]);
        assert_eq!(builds.len(), 3);

        for build in &builds {
            let name = jar_name(build.platform, &build.version, build.build);
            assert_eq!(build.url, format!("https://example.com/{name}"), "installed under the same name");
        }
    }
}
