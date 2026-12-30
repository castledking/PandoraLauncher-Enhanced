use std::sync::Arc;

use auth::models::MinecraftAccessToken;
use bridge::{
    account::{Account, OfflineSkin},
    message::MessageToFrontend,
};
use indexmap::IndexMap;
use schema::{minecraft_profile::MinecraftProfileResponse, unique_bytes::UniqueBytes};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub struct MinecraftLoginInfo {
    pub uuid: Uuid,
    pub username: Arc<str>,
    pub access_token: Option<MinecraftAccessToken>,
    pub offline_skin: Option<OfflineSkin>,
}

#[derive(Default, Debug, Serialize, Deserialize)]
pub struct BackendAccountInfo {
    pub accounts: IndexMap<Uuid, BackendAccount>,
    pub selected_account: Option<Uuid>,
}

impl BackendAccountInfo {
    pub fn add_offline(&mut self, name: Arc<str>, uuid: Uuid) -> Result<(), &'static str> {
        // Mirror the sidebar's first-login rule, even if the last account was just deleted.
        if self.accounts.is_empty() {
            return Err("Sign in with Microsoft before adding an offline account.");
        }
        if self.accounts.contains_key(&uuid) {
            return Err("An account with this UUID already exists.");
        }
        self.accounts.insert(
            uuid,
            BackendAccount {
                username: name,
                offline: true,
                head: None,
                offline_skin: None,
            },
        );
        self.selected_account = Some(uuid);
        Ok(())
    }

    pub fn set_offline_skin(&mut self, id: Uuid, skin: Option<OfflineSkin>) -> Result<(), &'static str> {
        let Some(account) = self.accounts.get_mut(&id).filter(|a| a.offline && self.selected_account == Some(id))
        else {
            return Err("Select the offline account again to change its skin.");
        };
        let head = skin.as_ref().map(crate::skin_manager::offline_head).transpose()?;
        account.offline_skin = skin;
        account.head = head;
        Ok(())
    }

    pub fn create_update_message(&self) -> MessageToFrontend {
        let mut accounts = Vec::with_capacity(self.accounts.len());
        for uuid in self.accounts.keys().copied() {
            let Some(account) = self.accounts.get(&uuid) else {
                continue;
            };
            accounts.push(Account {
                uuid,
                username: account.username.clone(),
                offline: account.offline,
                head: account.head.clone(),
                offline_skin: account.offline_skin.clone().filter(|_| account.offline),
            });
        }
        MessageToFrontend::AccountsUpdated {
            accounts: accounts.into(),
            selected_account: self.selected_account,
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct BackendAccount {
    pub username: Arc<str>,
    #[serde(default)]
    pub offline: bool,
    pub head: Option<UniqueBytes>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offline_skin: Option<OfflineSkin>,
}

impl BackendAccount {
    pub fn new_from_profile(profile: &MinecraftProfileResponse) -> Self {
        Self {
            username: profile.name.clone(),
            offline: false,
            head: None,
            offline_skin: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{BackendAccountInfo, OfflineSkin, Uuid};
    use schema::minecraft_profile::SkinVariant;

    fn accounts() -> BackendAccountInfo {
        // The existing file format, before local skins.
        serde_json::from_str(
            r#"{"accounts":{"00000000-0000-0000-0000-000000000001":{"username":"Online","head":null}}}"#,
        )
        .unwrap()
    }

    fn skin() -> OfflineSkin {
        OfflineSkin {
            png: include_bytes!("../../../assets/images/default_skin.png").as_slice().into(),
            variant: SkinVariant::Slim,
        }
    }

    #[test]
    fn first_account_must_sign_in_and_an_offline_uuid_cannot_replace_an_account() {
        let mut empty = BackendAccountInfo::default();
        let id = Uuid::from_u128(1);
        assert!(empty.add_offline("New".into(), id).is_err());
        assert!(empty.accounts.is_empty());
        let mut info = accounts();
        assert!(info.add_offline("New".into(), id).is_err());
        info.selected_account = Some(id);
        assert!(info.set_offline_skin(id, Some(skin())).is_err());
        assert!(!info.accounts[&id].offline);
        assert!(info.accounts[&id].head.is_none());
    }

    #[test]
    fn local_skin_and_head_round_trip_by_uuid_and_can_be_cleared() {
        let mut info = accounts();
        let id = Uuid::from_u128(2);
        let other = Uuid::from_u128(3);
        info.add_offline("Player".into(), id).unwrap();
        info.set_offline_skin(id, Some(skin())).unwrap();
        let mut saved: BackendAccountInfo = serde_json::from_slice(&serde_json::to_vec(&info).unwrap()).unwrap();
        assert_eq!(saved.accounts[&id].offline_skin, Some(skin()));
        let head = image::load_from_memory(saved.accounts[&id].head.as_ref().unwrap()).unwrap();
        assert_eq!((head.width(), head.height()), (8, 8));
        saved.add_offline("Player".into(), other).unwrap();
        assert!(saved.set_offline_skin(id, None).is_err());
        assert!(saved.accounts[&other].offline_skin.is_none());
        saved.selected_account = Some(id);
        let invalid = OfflineSkin {
            png: b"bad".as_slice().into(),
            ..skin()
        };
        assert!(saved.set_offline_skin(id, Some(invalid)).is_err());
        assert_eq!(saved.accounts[&id].offline_skin, Some(skin()));
        saved.set_offline_skin(id, None).unwrap();
        assert!(saved.accounts[&id].offline_skin.is_none());
        assert!(saved.accounts[&id].head.is_none());
    }
}
