//! Which games are in the sidebar.

use std::rc::Rc;

use gpui::prelude::*;
use gpui_component::button::Button;
use schema::game::GameId;

use crate::{
    interface_config::InterfaceConfig,
    settings::{SettingGroup, SettingItem, SettingItemWidget, SettingPage},
};

pub(super) fn create_page() -> SettingPage {
    // The old layout shows every item, so the ones that do nothing are left out here instead
    let [.., classic] = items();
    SettingPage::new(t::settings::games, vec![SettingGroup::new(None, [classic])])
}

pub(super) fn items() -> [SettingItem; 3] {
    [
        SettingItem {
            title: || GameId::Hytale.name(),
            description: t::settings::games::hytale_desc,
            widget: SettingItemWidget::Switch(
                |cfg| cfg.workspace.show_hytale,
                |cfg, val| cfg.workspace.show_hytale = val,
            ),
            shown: Some(|_, cfg| !cfg.workspace.classic_look),
            ..Default::default()
        },
        SettingItem {
            title: || GameId::Horizon.name(),
            description: t::settings::games::horizon_desc,
            widget: SettingItemWidget::Switch(
                |cfg| cfg.workspace.show_horizon,
                |cfg, val| cfg.workspace.show_horizon = val,
            ),
            shown: Some(|_, cfg| !cfg.workspace.classic_look),
            ..Default::default()
        },
        SettingItem {
            title: t::settings::games::classic,
            description: t::settings::games::classic_desc,
            widget: SettingItemWidget::Any(Rc::new(|_, _| {
                Button::new("use-new-look")
                    .label(t::settings::games::use_new_look())
                    .on_click(|_, _, cx| {
                        InterfaceConfig::get_mut(cx).workspace.classic_look = false;
                        cx.refresh_windows();
                    })
                    .into_any_element()
            })),
            shown: Some(|_, cfg| cfg.workspace.classic_look),
            ..Default::default()
        },
    ]
}
