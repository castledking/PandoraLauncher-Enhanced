//! Gets capes from the websites that have them.

use bridge::capes::{CapeFile, CapeFileError, CapeSource};
use reqwest::{Client, Url, header::CONTENT_TYPE};
use schema::unique_bytes::UniqueBytes;
use serde::Deserialize;

/// Larger files can't be capes, and are too large for most animations to make one of.
const MAX_FILE_SIZE: usize = 64 << 20;

/// What MinecraftCapes knows about a player, which is what its mod asks for.
#[derive(Deserialize)]
struct Profile {
    cape_url: Option<String>,
}

pub async fn fetch(client: &Client, source: CapeSource) -> Result<CapeFile, CapeFileError> {
    let (name, url) = match source {
        CapeSource::SkinMc(number) => {
            (format!("SkinMC {number}"), format!("https://skinmc.net/capes/{number}/download"))
        },
        CapeSource::MinecraftCapes(player) => {
            let url = format!("https://api.minecraftcapes.net/profile/{player}");
            let profile = download(client, &url).await?;
            let profile: Profile = serde_json::from_slice(&profile).map_err(|error| {
                log::warn!("MinecraftCapes gave an unexpected answer: {error}");
                CapeFileError::Unreachable
            })?;
            let is_uuid = player.len() == 32;
            let name = if is_uuid {
                "MinecraftCapes".into()
            } else {
                player.to_string()
            };
            (name, profile.cape_url.ok_or(CapeFileError::NotFound)?)
        },
        CapeSource::Picture(url) => (name_in(&url), url.to_string()),
    };
    Ok(CapeFile {
        name: name.into(),
        contents: UniqueBytes::new(&download(client, &url).await?),
    })
}

async fn download(client: &Client, url: &str) -> Result<Vec<u8>, CapeFileError> {
    let unreachable = |error: reqwest::Error| {
        log::warn!("Couldn't get a cape: {error:?}");
        CapeFileError::Unreachable
    };
    let mut response = client.get(url).send().await.map_err(unreachable)?;
    let status = response.status();
    let is_page = response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|kind| kind.to_str().ok())
        .is_some_and(|kind| kind.starts_with("text/html"));
    if matches!(status.as_u16(), 400 | 404 | 410) || status.is_success() && is_page {
        return Err(CapeFileError::NotFound);
    }
    if !status.is_success() {
        log::warn!("Couldn't get a cape: {url} answered with {status}");
        return Err(CapeFileError::Unreachable);
    }
    let mut contents = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(unreachable)? {
        if contents.len() + chunk.len() > MAX_FILE_SIZE {
            return Err(CapeFileError::NotFound);
        }
        contents.extend_from_slice(&chunk);
    }
    Ok(contents)
}

/// What the picture at an address is called.
fn name_in(url: &str) -> String {
    let url = Url::parse(url).ok();
    let file = url.as_ref().and_then(|url| url.path_segments()?.next_back()).unwrap_or_default();
    let name = file.rsplit_once('.').map_or(file, |(name, _)| name);
    let name = name.replace("%20", " ");
    // Many are only called by a hash
    if name.is_empty() || name.len() > 40 {
        "Cape".into()
    } else {
        name
    }
}

#[cfg(test)]
mod tests {
    use super::name_in;

    #[test]
    fn pictures_are_named_after_their_file() {
        assert_eq!(name_in("https://example.com/capes/my%20cape.v2.png?size=1"), "my cape.v2");
        assert_eq!(name_in("https://example.com/"), "Cape");
        let hash = "5595882fff618381dc5f9e002617aab00f9bd1227ade5b787083663034f05961";
        assert_eq!(name_in(&format!("https://example.com/{hash}")), "Cape");
    }
}
