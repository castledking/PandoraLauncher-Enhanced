use std::sync::Arc;

use bridge::{
    account::Account,
    message::{AccountCapesResult, AccountSkinResult},
};
use gpui::{App, Entity, SharedString};
use uuid::Uuid;

/// Last confirmed appearance, shared by Skins, Capes and the editor. Only the current
/// online account may populate it asynchronously. Local skins arrive with the account itself.
#[derive(Default, Clone)]
pub struct AccountPreview {
    account: Option<Uuid>,
    pub skin: Option<AccountSkinResult>,
    pub capes: Option<AccountCapesResult>,
}

impl gpui::Global for AccountPreview {}

impl AccountPreview {
    fn select(&mut self, account: Option<Uuid>) {
        if self.account != account {
            *self = Self {
                account,
                ..Self::default()
            };
        }
    }

    fn select_account(&mut self, account: Option<&Account>) {
        if let Some(local) = account.filter(|a| a.offline) {
            // No online request (even one with the same UUID) can replace this preview.
            *self = Self {
                skin: Some(AccountSkinResult::Success {
                    skin: local.offline_skin.as_ref().map(|s| s.png.clone()),
                    variant: local
                        .offline_skin
                        .as_ref()
                        .map_or(schema::minecraft_profile::SkinVariant::Classic, |s| s.variant),
                }),
                ..Self::default()
            };
        } else if account.is_none() {
            *self = Self::default();
        } else {
            self.select(account.map(|a| a.uuid));
        }
    }

    pub fn remember(&mut self, uuid: Uuid, skin: &AccountSkinResult, capes: Option<&AccountCapesResult>) {
        if self.account != Some(uuid) {
            return;
        }
        if let AccountSkinResult::Success { .. } = skin {
            self.skin = Some(skin.clone());
        }
        if let Some(result @ AccountCapesResult::Success { .. }) = capes {
            self.capes = Some(result.clone());
        }
    }

    pub fn invalidate(&mut self) {
        self.skin = None;
        self.capes = None;
    }
}

#[derive(Default)]
pub struct AccountEntries {
    pub accounts: Arc<[Account]>,
    pub selected_account_uuid: Option<Uuid>,
    pub selected_account: Option<Account>,
}

impl AccountEntries {
    pub fn set(entity: &Entity<Self>, accounts: Arc<[Account]>, selected_account: Option<Uuid>, cx: &mut App) {
        entity.update(cx, |entries, cx| {
            entries.selected_account =
                selected_account.and_then(|uuid| accounts.iter().find(|acc| acc.uuid == uuid).cloned());
            cx.default_global::<AccountPreview>().select_account(entries.selected_account.as_ref());
            entries.accounts = accounts;
            entries.selected_account_uuid = selected_account;
            cx.notify();
        });
    }
}

pub trait AccountExt {
    fn username(&self, redact: bool) -> SharedString;
}

static REDACTED: &'static str = "********************************";

impl AccountExt for Account {
    fn username(&self, redacted: bool) -> SharedString {
        redact_username(&self.username, redacted)
    }
}

/// `username`, or stars as long as it when usernames are hidden.
pub fn redact_username(username: &str, redacted: bool) -> SharedString {
    if redacted {
        SharedString::new_static(&REDACTED[..username.len().min(REDACTED.len())])
    } else {
        SharedString::from(username.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use schema::{minecraft_profile::SkinVariant, unique_bytes::UniqueBytes};

    #[test]
    fn offline_preview_is_local_even_if_an_old_online_request_finishes() {
        let uuid = Uuid::from_u128(2);
        let local = Account {
            uuid,
            username: "Local".into(),
            offline: true,
            head: None,
            offline_skin: Some(bridge::account::OfflineSkin {
                png: UniqueBytes::new(b"local"),
                variant: SkinVariant::Slim,
            }),
        };
        let mut preview = AccountPreview::default();
        preview.select(Some(uuid));
        let online = AccountSkinResult::Success {
            skin: None,
            variant: SkinVariant::Classic,
        };
        let capes = AccountCapesResult::Success { capes: Vec::new() };
        preview.remember(uuid, &online, Some(&capes));
        preview.select_account(Some(&local));
        preview.remember(uuid, &online, Some(&capes));
        assert!(matches!(&preview.skin, Some(AccountSkinResult::Success {
            skin: Some(skin), variant: SkinVariant::Slim,
        }) if &**skin == b"local"));
        assert!(preview.capes.is_none());
        preview.select_account(None);
        assert!(preview.skin.is_none());
    }

    #[test]
    fn preview_survives_navigation_but_never_crosses_accounts() {
        let first = Uuid::from_u128(1);
        let second = Uuid::from_u128(2);
        let skin = AccountSkinResult::Success {
            skin: Some(UniqueBytes::new(b"first")),
            variant: SkinVariant::Slim,
        };
        let capes = AccountCapesResult::Success { capes: Vec::new() };
        let mut preview = AccountPreview::default();
        preview.select(Some(first));
        preview.remember(first, &skin, Some(&capes));
        preview.select(Some(first));
        preview.remember(first, &AccountSkinResult::UnableToLoadSkin, None);
        assert!(matches!(
            preview.skin,
            Some(AccountSkinResult::Success {
                variant: SkinVariant::Slim,
                ..
            })
        ));
        assert!(preview.capes.is_some());

        preview.select(Some(second));
        preview.remember(first, &skin, Some(&capes));
        assert!(preview.skin.is_none() && preview.capes.is_none());
        preview.remember(second, &skin, Some(&capes));
        preview.invalidate();
        assert!(preview.skin.is_none() && preview.capes.is_none());
        preview.remember(second, &skin, Some(&capes));
        preview.select(None);
        assert!(preview.skin.is_none() && preview.capes.is_none());
    }
}
