//! Gets capes and ears from the websites that have them.

use bridge::capes::{CapeFile, CapeFileError, CapeSource, MinecraftCapesOutfit};
use reqwest::{Client, Url, header::CONTENT_TYPE};
use schema::unique_bytes::UniqueBytes;
use serde::Deserialize;

/// Larger files can't be capes, and are too large for most animations to make one of.
const MAX_FILE_SIZE: usize = 64 << 20;

/// What MinecraftCapes knows about a player, which is what its mod asks for.
#[derive(Deserialize)]
struct Profile {
    cape_url: Option<String>,
    ear_url: Option<String>,
}

async fn profile(client: &Client, player: &str) -> Result<Profile, CapeFileError> {
    let url = format!("https://api.minecraftcapes.net/profile/{player}");
    let bytes = download(client, &url).await?;
    serde_json::from_slice(&bytes).map_err(|error| {
        log::warn!("MinecraftCapes gave an unexpected answer: {error}");
        CapeFileError::Unreachable
    })
}

pub async fn outfit(client: &Client, account: uuid::Uuid) -> Result<MinecraftCapesOutfit, CapeFileError> {
    let profile = match profile(client, &account.simple().to_string()).await {
        Ok(profile) => profile,
        Err(CapeFileError::NotFound) => return Ok(MinecraftCapesOutfit::default()),
        Err(error) => return Err(error),
    };
    let texture = |url: Option<String>| async move {
        match url {
            Some(url) => download(client, &url).await.map(|bytes| Some(UniqueBytes::new(&bytes))),
            None => Ok(None),
        }
    };
    let (cape, ears) = tokio::try_join!(texture(profile.cape_url), texture(profile.ear_url))?;
    Ok(MinecraftCapesOutfit { cape, ears })
}

pub async fn fetch(client: &Client, source: CapeSource) -> Result<CapeFile, CapeFileError> {
    let (name, url) = match source {
        CapeSource::SkinMc(number) => {
            (Some(format!("SkinMC {number}")), format!("https://skinmc.net/capes/{number}/download"))
        },
        CapeSource::MinecraftCapes(ref player) | CapeSource::MinecraftCapesEars(ref player) => {
            let profile = profile(client, player).await?;
            let is_uuid = player.len() == 32;
            let name = if is_uuid {
                "MinecraftCapes".into()
            } else {
                player.to_string()
            };
            let worn = match source {
                CapeSource::MinecraftCapesEars(_) => profile.ear_url,
                _ => profile.cape_url,
            };
            (Some(name), worn.ok_or(CapeFileError::NotFound)?)
        },
        CapeSource::Picture(url) => (name_in(&url), url.to_string()),
    };
    Ok(CapeFile {
        name: name.map(Into::into),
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

/// What the picture at an address is called, if that says anything.
fn name_in(url: &str) -> Option<String> {
    let url = Url::parse(url).ok();
    let file = url.as_ref().and_then(|url| url.path_segments()?.next_back()).unwrap_or_default();
    let name = file.rsplit_once('.').map_or(file, |(name, _)| name);
    let name = name.replace("%20", " ");
    // Many are only called by a hash
    (!name.is_empty() && name.len() <= 40).then_some(name)
}

#[cfg(test)]
mod tests {
    use super::name_in;

    #[test]
    fn pictures_are_named_after_their_file() {
        let name = |url: &str| name_in(url).unwrap_or_default();
        assert_eq!(name("https://example.com/capes/my%20cape.v2.png?size=1"), "my cape.v2");
        assert_eq!(name("https://example.com/"), "");
        let hash = "5595882fff618381dc5f9e002617aab00f9bd1227ade5b787083663034f05961";
        assert_eq!(name(&format!("https://example.com/{hash}")), "");
    }
}
