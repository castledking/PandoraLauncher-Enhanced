use std::sync::Arc;

use bridge::{
    account::Account,
    message::{AccountCapesResult, AccountSkinResult},
};
use gpui::{App, Entity, SharedString};
use uuid::Uuid;

/// Last confirmed appearance, shared by Skins, Capes and the editor. Only the current
/// online account may populate it, even if an earlier request finishes late.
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
            let online = entries.selected_account.as_ref().filter(|a| !a.offline).map(|a| a.uuid);
            cx.default_global::<AccountPreview>().select(online);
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
