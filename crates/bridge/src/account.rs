use schema::{minecraft_profile::SkinVariant, unique_bytes::UniqueBytes};
use std::sync::Arc;
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct Account {
    pub uuid: Uuid,
    pub username: Arc<str>,
    pub offline: bool,
    pub head: Option<UniqueBytes>,
    pub offline_skin: Option<OfflineSkin>,
}

/// A snapshot, so renaming or removing the library file doesn't change the player.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct OfflineSkin {
    pub png: UniqueBytes,
    pub variant: SkinVariant,
}
