//! Parts of the launcher that are still being worked on, for whoever wants to try them already.

use crate::settings::{SettingGroup, SettingItem, SettingItemWidget, SettingPage};

pub(super) fn create_page() -> SettingPage {
    SettingPage::new(t::settings::previews, vec![SettingGroup::new(None, items())])
}

pub(super) fn items() -> [SettingItem; 3] {
    [
        SettingItem {
            title: t::settings::previews::new_settings,
            description: t::settings::previews::new_settings_desc,
            widget: SettingItemWidget::Switch(|cfg| cfg.new_settings, |cfg, val| cfg.new_settings = val),
            ..Default::default()
        },
        SettingItem {
            title: t::settings::appearance::sidebar::multi_game,
            description: t::settings::appearance::sidebar::multi_game_desc,
            widget: SettingItemWidget::Switch(
                |cfg| cfg.workspace.multi_game,
                |cfg, val| cfg.workspace.multi_game = val,
            ),
            ..Default::default()
        },
        SettingItem {
            title: t::settings::appearance::sidebar::show_hytale,
            description: t::settings::appearance::sidebar::show_hytale_desc,
            widget: SettingItemWidget::Switch(
                |cfg| cfg.workspace.show_hytale,
                |cfg, val| cfg.workspace.show_hytale = val,
            ),
            shown: Some(|_, cfg| cfg.workspace.multi_game),
            ..Default::default()
        },
    ]
}
