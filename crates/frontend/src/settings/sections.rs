//! Which settings go where in the new layout, by what they're for rather than where they're stored.

use std::rc::Rc;

use gpui::{prelude::*, *};
use gpui_component::button::Button;

use crate::{
    entity::DataEntities,
    icon::PandoraIcon,
    interface_config::LiveGameOutputDisplay,
    settings::{
        SettingGroup, SettingItem, SettingItemWidget, SettingPage, appearance, content_labels, games, general, hooks,
        java, network, resources, servers, troubleshooting,
    },
    ui::PageType,
};

pub(super) fn create_pages(data: &DataEntities, window: &mut Window, cx: &mut App) -> Vec<SettingPage> {
    use t::settings::{pages, sections};

    let [
        theme,
        theme_folder,
        image,
        random_image,
        image_folder,
        image_opacity,
        font,
        font_size,
    ] = appearance::theme_items(window, cx);
    let [translucency, blur, launcher_opacity, panels, frosted_panels] = appearance::transparency_items(cx);
    let [
        descriptions,
        separate_window,
        os_titlebar,
        classic_look,
        hide_main_window,
        quit_with_main_window,
        game_output,
        reuse_game_output,
        show_quickplay,
        show_instance_quickplay,
    ] = appearance::window_items(window, cx);
    let [
        animated,
        show_skin,
        skin_animation,
        snow,
        quality,
        effect,
        effect_color,
        quickplay_image,
        match_launcher,
    ] = appearance::background_items(cx);
    let [recent_instances, sidebar_icons, settings_sidebar_icons] = appearance::sidebar_items();
    let [
        language,
        delete_mods,
        delete_instances,
        delete_button,
        delete_skins,
        modify_while_running,
        sandbox,
    ] = general::general_items(window, cx);

    let has_image = |_: &_, interface: &crate::interface_config::InterfaceConfig| interface.background_image.is_some();

    vec![
        SettingPage::new(
            t::settings::appearance,
            vec![
                SettingGroup::new(Some(t::settings::appearance::theme), [theme, theme_folder, font, font_size]),
                SettingGroup::new(
                    Some(t::settings::appearance::background),
                    [image, image_opacity.shown_if(has_image), random_image, image_folder],
                ),
                SettingGroup::new(
                    Some(t::settings::appearance::transparency),
                    [
                        panels.shown_if(has_image),
                        frosted_panels.shown_if(has_image),
                        translucency,
                        blur.shown_if(|_, interface| interface.launcher_translucency > 0),
                        launcher_opacity,
                    ],
                ),
            ],
        )
        .look(sections::display, PandoraIcon::Palette, pages::appearance_desc),
        SettingPage::new(t::settings::games, vec![SettingGroup::new(None, games::items())]).look(
            sections::display,
            PandoraIcon::Gamepad2,
            pages::games_desc,
        ),
        SettingPage::new(
            t::quickplay::title,
            vec![
                SettingGroup::new(
                    None,
                    [
                        show_quickplay,
                        show_instance_quickplay,
                        show_skin,
                        skin_animation.shown_if(|_, interface| interface.show_quickplay_skin),
                    ],
                ),
                SettingGroup::new(
                    Some(t::settings::appearance::background),
                    [
                        match_launcher,
                        quickplay_image.shown_if(|_, interface| interface.quickplay_launcher_background().is_none()),
                        effect,
                        effect_color,
                        animated,
                        snow,
                        quality,
                    ],
                ),
            ],
        )
        .look(sections::display, PandoraIcon::Play, pages::quickplay_desc),
        SettingPage::new(
            pages::layout,
            vec![
                SettingGroup::new(
                    Some(t::settings::appearance::sidebar),
                    [sidebar_icons, settings_sidebar_icons, recent_instances],
                ),
                SettingGroup::new(
                    Some(t::settings::appearance::window),
                    [classic_look, os_titlebar, quit_with_main_window, separate_window]
                        .into_iter()
                        .chain(appearance::hyprland_popout_item())
                        .chain([descriptions])
                        .collect::<Vec<_>>(),
                ),
            ],
        )
        .look(sections::display, PandoraIcon::PanelsTopLeft, pages::layout_desc),
        SettingPage::new(
            t::settings::general,
            vec![
                SettingGroup::new(None, [language]),
                SettingGroup::new(
                    Some(pages::while_playing),
                    [
                        hide_main_window,
                        game_output,
                        reuse_game_output.shown_if(|_, interface| {
                            interface.live_game_output_display == LiveGameOutputDisplay::SeparateWindow
                        }),
                    ],
                ),
                SettingGroup::new(Some(pages::deleting), [delete_mods, delete_instances, delete_button, delete_skins]),
            ],
        )
        .look(sections::launcher, PandoraIcon::SlidersVertical, pages::general_desc),
        SettingPage::new(t::settings::general::privacy, vec![SettingGroup::new(None, general::privacy_items())]).look(
            sections::launcher,
            PandoraIcon::EyeOff,
            pages::privacy_desc,
        ),
        SettingPage::new(
            t::settings::content_labels,
            vec![SettingGroup::new(None, content_labels::items(data, window, cx))],
        )
        .look(sections::launcher, PandoraIcon::Tags, pages::content_labels_desc),
        SettingPage::new(
            pages::instances,
            vec![SettingGroup::new(None, [sandbox, modify_while_running, syncing_item()])],
        )
        .look(sections::instances, PandoraIcon::Box, pages::instances_desc),
        SettingPage::new(pages::java, java_groups()).look(sections::instances, PandoraIcon::Cpu, pages::java_desc),
        SettingPage::new(pages::hooks, hooks::groups()).look(
            sections::instances,
            PandoraIcon::SquareTerminal,
            pages::hooks_desc,
        ),
        SettingPage::new(t::settings::servers, vec![SettingGroup::new(None, servers::items(data))]).look(
            sections::instances,
            PandoraIcon::Server,
            pages::servers_desc,
        ),
        SettingPage::new(pages::resources, resources::groups(data, cx)).look(
            sections::system,
            PandoraIcon::HardDrive,
            pages::resources_desc,
        ),
        SettingPage::new(t::settings::network, vec![network_group()]).look(
            sections::system,
            PandoraIcon::Network,
            pages::network_desc,
        ),
        SettingPage::new(pages::troubleshooting, troubleshooting::groups()).look(
            sections::system,
            PandoraIcon::Bug,
            pages::troubleshooting_desc,
        ),
    ]
}

/// The defaults of java.rs, each with the switch that has instances use it.
fn java_groups() -> Vec<SettingGroup> {
    use t::settings::pages;

    let [
        enable_memory,
        memory_min,
        memory_max,
        enable_jvm_flags,
        jvm_flags,
        enable_jvm_binary,
        jvm_binary,
        enable_java_runtime,
        java_runtime,
    ] = java::items();

    vec![
        SettingGroup::new(
            Some(pages::memory),
            [
                enable_memory,
                memory_min.shown_if(|backend, _| backend.memory.as_ref().is_some_and(|memory| memory.enabled)),
                memory_max.shown_if(|backend, _| backend.memory.as_ref().is_some_and(|memory| memory.enabled)),
            ],
        ),
        SettingGroup::new(
            Some(t::settings::java),
            [
                enable_java_runtime,
                java_runtime
                    .shown_if(|backend, _| backend.java_runtime.as_ref().is_some_and(|runtime| runtime.enabled)),
                enable_jvm_binary,
                jvm_binary.shown_if(|backend, _| backend.jvm_binary.as_ref().is_some_and(|binary| binary.enabled)),
                enable_jvm_flags,
                jvm_flags.shown_if(|backend, _| backend.jvm_flags.as_ref().is_some_and(|flags| flags.enabled)),
            ],
        ),
    ]
}

fn network_group() -> SettingGroup {
    let [enable, protocol, host, port, use_auth, username, password] = network::items();
    SettingGroup::new(
        None,
        [
            enable,
            protocol.shown_if(|backend, _| backend.proxy.enabled),
            host.shown_if(|backend, _| backend.proxy.enabled),
            port.shown_if(|backend, _| backend.proxy.enabled),
            use_auth.shown_if(|backend, _| backend.proxy.enabled),
            username.shown_if(|backend, _| backend.proxy.enabled && backend.proxy.auth_enabled),
            password.shown_if(|backend, _| backend.proxy.enabled && backend.proxy.auth_enabled),
        ],
    )
}

/// The way to file syncing, which has a page of its own in the main window.
fn syncing_item() -> SettingItem {
    SettingItem {
        title: t::instance::sync::label,
        description: t::settings::pages::syncing_desc,
        widget: SettingItemWidget::Any(Rc::new(|_, _| {
            Button::new("open-syncing")
                .icon(PandoraIcon::RefreshCcw)
                .label(t::settings::pages::open_syncing())
                .on_click(|_, window, cx| crate::root::open_page(PageType::Syncing, &[], window, cx))
                .into_any_element()
        })),
        ..Default::default()
    }
}
