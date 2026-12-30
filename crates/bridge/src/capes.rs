//! The capes players have published for everyone using Pandora.

use std::sync::{Arc, LazyLock};

use schema::unique_bytes::UniqueBytes;
use uuid::Uuid;

/// Where the service that has them is. It isn't hosted anywhere yet, so there's only a community
/// when `PANDORA_CAPES_URL` is set, and nothing in the launcher mentions it otherwise.
pub fn community_url() -> Option<&'static str> {
    static URL: LazyLock<Option<String>> = LazyLock::new(|| std::env::var("PANDORA_CAPES_URL").ok());
    URL.as_deref()
}

#[derive(Clone, Debug, PartialEq)]
pub struct CommunityCape {
    pub id: Arc<str>,
    pub name: Arc<str>,
    /// Where its picture is.
    pub url: Arc<str>,
    pub author: Uuid,
    pub author_name: Arc<str>,
}

/// Some of the community's capes, the newest first.
#[derive(Clone, Debug, Default)]
pub struct CommunityCapes {
    pub capes: Vec<CommunityCape>,
    /// What to ask for to get those that follow, if there are more.
    pub next: Option<Arc<str>>,
}

#[derive(Clone, Debug, Default)]
pub struct CapeSearch {
    /// Finds capes by their name or that of their author. Every cape is found by nothing.
    pub text: Arc<str>,
    /// Finds only the capes of one player.
    pub author: Option<Uuid>,
    /// The `next` of the capes found before.
    pub after: Option<Arc<str>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReportReason {
    Offensive,
    Stolen,
    Other,
}

impl ReportReason {
    pub const ALL: [Self; 3] = [Self::Offensive, Self::Stolen, Self::Other];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Offensive => "offensive",
            Self::Stolen => "stolen",
            Self::Other => "other",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum CapesError {
    /// There was no answer that makes sense.
    Unreachable,
    /// The account can't prove who it is without logging in again.
    NeedsLogin,
    /// It was turned down, for this reason.
    Refused(Arc<str>),
}

pub type CapesResult<T> = tokio::sync::oneshot::Sender<Result<T, CapesError>>;

/// A change to the selected player's MinecraftCapes profile. No account tokens cross the bridge.
pub enum MinecraftCapesChange {
    Cape(UniqueBytes),
    AnimatedCape(UniqueBytes),
    Ears(UniqueBytes),
    RemoveCape,
    RemoveEars,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MinecraftCapesError {
    NeedsLogin,
    Verification,
    Refused,
    RateLimited,
    Unreachable,
}

/// Something on the web that a cape can be imported from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CapeSource {
    /// A cape on SkinMC, by its number.
    SkinMc(u64),
    /// What a player wears on MinecraftCapes, by their name or UUID.
    MinecraftCapes(Arc<str>),
    /// The ears a player wears there, by their name or UUID as well.
    MinecraftCapesEars(Arc<str>),
    /// Any picture, by its address.
    Picture(Arc<str>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoCapeSource {
    /// MinecraftCapes keeps its gallery to its own website.
    Gallery,
    Unknown,
}

impl CapeSource {
    /// Where to get ears instead of a cape, if someone wears both.
    pub fn ears(self) -> Self {
        match self {
            Self::MinecraftCapes(player) => Self::MinecraftCapesEars(player),
            other => other,
        }
    }

    /// Makes out what someone has pasted or typed.
    pub fn parse(text: &str) -> Result<Self, NoCapeSource> {
        let text = text.trim();
        if let Some(player) = player(text) {
            return Ok(player);
        }
        let without_scheme = text.strip_prefix("https://").or_else(|| text.strip_prefix("http://")).unwrap_or(text);
        let (host, path) = without_scheme.split_once('/').unwrap_or((without_scheme, ""));
        let host = host.strip_prefix("www.").unwrap_or(host).to_ascii_lowercase();
        let path = path.split(['?', '#']).next().unwrap_or_default();
        let after = |names: &[&str]| {
            let mut parts = path.split('/').skip_while(|part| !names.contains(part));
            parts.nth(1).filter(|part| !part.is_empty())
        };
        match &*host {
            "skinmc.net" => {
                let number = after(&["cape", "capes"]).and_then(|cape| cape.parse().ok());
                number.map(Self::SkinMc).ok_or(NoCapeSource::Unknown)
            },
            "minecraftcapes.net" | "api.minecraftcapes.net" => match after(&["profile"]).and_then(player) {
                Some(player) => Ok(player),
                None if path.starts_with("gallery") => Err(NoCapeSource::Gallery),
                None => Err(NoCapeSource::Unknown),
            },
            _ if text.starts_with("https://") && !host.is_empty() => Ok(Self::Picture(text.into())),
            _ => Err(NoCapeSource::Unknown),
        }
    }
}

fn player(text: &str) -> Option<CapeSource> {
    let is_name =
        (1..=16).contains(&text.len()) && text.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_');
    let id = match Uuid::try_parse(text) {
        Ok(uuid) => uuid.simple().to_string().into(),
        Err(_) if is_name => text.into(),
        Err(_) => return None,
    };
    Some(CapeSource::MinecraftCapes(id))
}

/// A file from the web, which may be a cape, ears, or something to make a cape of.
#[derive(Clone, Debug)]
pub struct CapeFile {
    /// What to call it, if that's known.
    pub name: Option<Arc<str>>,
    pub contents: UniqueBytes,
}

/// Both textures from the same MinecraftCapes profile.
#[derive(Debug, Default)]
pub struct MinecraftCapesOutfit {
    pub cape: Option<UniqueBytes>,
    pub ears: Option<UniqueBytes>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CapeFileError {
    NotFound,
    Unreachable,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn makes_out_where_a_cape_is() {
        let skinmc = Ok(CapeSource::SkinMc(163201));
        for link in [
            "https://skinmc.net/cape/163201",
            " skinmc.net/cape/163201/ ",
            "https://www.skinmc.net/en/cape/163201?ref=1#top",
            "https://skinmc.net/capes/163201/download",
        ] {
            assert_eq!(CapeSource::parse(link), skinmc, "{link}");
        }

        let player = |name: &str| Ok(CapeSource::MinecraftCapes(name.into()));
        assert_eq!(CapeSource::parse("jeb_"), player("jeb_"));
        let uuid = "069a79f444e94726a5befca90e38aaf5";
        assert_eq!(CapeSource::parse("069a79f4-44e9-4726-a5be-fca90e38aaf5"), player(uuid));
        assert_eq!(
            CapeSource::parse(&format!("https://minecraftcapes.net/profile/{uuid}/cape")),
            player(uuid)
        );

        let gallery = CapeSource::parse("https://minecraftcapes.net/gallery/b370de03");
        assert_eq!(gallery, Err(NoCapeSource::Gallery));
        let picture = "https://textures.minecraftcapes.net/capes/5595882f";
        assert_eq!(CapeSource::parse(picture), Ok(CapeSource::Picture(picture.into())));

        for unknown in [
            "",
            "two words",
            "https://skinmc.net/capes/custom",
            "https://minecraftcapes.net",
            "http://example.com/cape.png",
            "ftp://example.com/cape.png",
            "https://",
        ] {
            assert_eq!(CapeSource::parse(unknown), Err(NoCapeSource::Unknown), "{unknown}");
        }
    }
}
