//! The sidebar as it was before the multi-game layout, for when that's turned off.
use gpui::{prelude::*, *};
use gpui_component::{ActiveTheme as _, Icon, scroll::ScrollableElement, tooltip::Tooltip, v_flex};

use super::{LauncherUI, PageType};
use crate::{
    component::menu::{MenuGroup, MenuGroupItem},
    icon::PandoraIcon,
    interface_config::InterfaceConfig,
    png_render_cache,
};

impl LauncherUI {
    /// Minecraft's pages, the content sites, files and recent instances, in labelled groups, or as
    /// a rail of icons when the sidebar is `iconized`.
    pub(super) fn classic_sidebar_navigation(
        &self,
        iconized_sidebar: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (page_type, show_skins, show_sidebar_icons, show_quickplay_page, show_recent_instances) = {
            let config = InterfaceConfig::get(cx);
            (
                config.main_page.clone(),
                !config.hide_skins,
                config.show_sidebar_icons,
                config.show_quickplay_page,
                config.show_recent_instances,
            )
        };

        let page_groups: &[(&'static str, &[(bool, &'static str, PandoraIcon, PageType)])] = &[
            (
                "Minecraft",
                &[
                    (show_quickplay_page, t::quickplay::title(), PandoraIcon::Rocket, PageType::Quickplay),
                    (true, t::instance::title(), PandoraIcon::Box, PageType::Instances),
                    (true, t::server::title(), PandoraIcon::Server, PageType::Servers),
                    (show_skins, t::skins::title(), PandoraIcon::FaceSlightlySmiling, PageType::Skins),
                    (show_skins, t::capes::title(), PandoraIcon::Cape, PageType::Capes),
                ],
            ),
            (
                t::instance::content::title(),
                &[
                    (
                        true,
                        t::modrinth::name(),
                        PandoraIcon::CircleCheck,
                        PageType::Modrinth { installing_for: None },
                    ),
                    (
                        true,
                        t::curseforge::name(),
                        PandoraIcon::Anvil,
                        PageType::Curseforge { installing_for: None },
                    ),
                ],
            ),
            (
                t::instance::sync::files(),
                &[
                    (true, t::import::label(), PandoraIcon::Download, PageType::Import),
                    (true, t::instance::sync::label(), PandoraIcon::RefreshCcw, PageType::Syncing),
                ],
            ),
        ];

        if !iconized_sidebar {
            let mut groups: heapless::Vec<MenuGroup, 4> = heapless::Vec::new();

            for (group_name, group_entries) in page_groups {
                let mut group = MenuGroup::new(*group_name);
                for (show, title, icon, page) in *group_entries {
                    if !*show {
                        continue;
                    }
                    let page = page.clone();
                    group = group.child(
                        MenuGroupItem::new(*title)
                            .when(show_sidebar_icons, |this| this.icon(icon.clone()))
                            .active(
                                page_type == page
                                    || (page == PageType::Servers && matches!(page_type, PageType::ServerPage { .. })),
                            )
                            .on_click(cx.listener(move |launcher, _, window, cx| {
                                launcher.switch_page(page.clone(), &[], window, cx);
                            })),
                    );
                }
                let _ = groups.push(group);
            }

            if show_recent_instances && !self.recent_instances.is_empty() {
                let mut recent_instances_group = MenuGroup::new(t::instance::recent());

                for instance in &self.recent_instances {
                    let name = instance.name.clone();
                    let active = page_type == PageType::InstancePage { name: name.clone() };
                    let item = MenuGroupItem::new(name.clone())
                        .when(show_sidebar_icons, |this| {
                            let size = (window.rem_size().as_f32() * 0.875).round() as u32;
                            let size_px = px(size as f32);
                            let icon = if let Some(icon) = instance.icon.clone() {
                                let transform = png_render_cache::ImageTransformation::Resize {
                                    width: size,
                                    height: size,
                                };
                                png_render_cache::render_with_transform(icon, transform, cx)
                                    .rounded(cx.theme().radius)
                                    .size(size_px)
                                    .min_w(size_px)
                                    .min_h(size_px)
                                    .into_any_element()
                            } else {
                                let icon_path = instance
                                    .configuration
                                    .instance_fallback_icon
                                    .map(|s| s.as_str())
                                    .unwrap_or("icons/box.svg");
                                Icon::default()
                                    .path(icon_path)
                                    .size(size_px)
                                    .min_w(size_px)
                                    .min_h(size_px)
                                    .into_any_element()
                            };
                            this.icon(icon)
                        })
                        .active(active)
                        .on_click(cx.listener(move |launcher, _, window, cx| {
                            launcher.switch_page(
                                PageType::InstancePage { name: name.clone() },
                                &[PageType::Instances],
                                window,
                                cx,
                            );
                        }));
                    recent_instances_group = recent_instances_group.child(item);
                }

                let _ = groups.push(recent_instances_group);
            }

            v_flex()
                .flex_1()
                .min_h_0()
                .px_3()
                .gap_y_3()
                .children(groups)
                .overflow_y_scrollbar()
                .into_any_element()
        } else {
            let mut groups = Vec::new();

            for (_group_name, group_entries) in page_groups {
                let mut group = v_flex().items_center().min_w_full().max_w_full().w_full().min_h_0().gap_y_0p5();
                for (show, title, icon, page) in *group_entries {
                    if !*show {
                        continue;
                    }
                    let title = *title;
                    let page = page.clone();
                    group = group.child(
                        div()
                            .id(title)
                            .p_2()
                            .rounded(cx.theme().radius)
                            .when_else(
                                page_type == page,
                                |this| {
                                    this.bg(cx.theme().sidebar_accent).text_color(cx.theme().sidebar_accent_foreground)
                                },
                                |this| {
                                    this.hover(|this| {
                                        this.bg(cx.theme().sidebar_accent)
                                            .text_color(cx.theme().sidebar_accent_foreground)
                                    })
                                },
                            )
                            .child(icon.clone())
                            .tooltip(move |window, cx| Tooltip::new(title).build(window, cx))
                            .on_click(cx.listener(move |launcher, _, window, cx| {
                                launcher.switch_page(page.clone(), &[], window, cx);
                            })),
                    );
                }
                groups.push(group.into_any_element());
            }

            if show_recent_instances && !self.recent_instances.is_empty() {
                let mut group = v_flex().items_center().min_w_full().max_w_full().w_full().min_h_0().gap_y_0p5();

                for instance in &self.recent_instances {
                    let name = instance.name.clone();
                    let active = page_type == PageType::InstancePage { name: name.clone() };

                    let size = window.rem_size().as_f32().round() as u32;
                    let size_px = px(size as f32);
                    let icon = if let Some(icon) = instance.icon.clone() {
                        let transform = png_render_cache::ImageTransformation::Resize {
                            width: size,
                            height: size,
                        };
                        png_render_cache::render_with_transform(icon, transform, cx)
                            .rounded(cx.theme().radius)
                            .size(size_px)
                            .min_w(size_px)
                            .min_h(size_px)
                            .into_any_element()
                    } else {
                        let icon_path = instance
                            .configuration
                            .instance_fallback_icon
                            .map(|s| s.as_str())
                            .unwrap_or("icons/box.svg");
                        Icon::default()
                            .path(icon_path)
                            .size(size_px)
                            .min_w(size_px)
                            .min_h(size_px)
                            .into_any_element()
                    };

                    group = group.child(
                        div()
                            .id(name.clone())
                            .p_2()
                            .rounded(cx.theme().radius)
                            .when_else(
                                active,
                                |this| {
                                    this.bg(cx.theme().sidebar_accent).text_color(cx.theme().sidebar_accent_foreground)
                                },
                                |this| {
                                    this.hover(|this| {
                                        this.bg(cx.theme().sidebar_accent)
                                            .text_color(cx.theme().sidebar_accent_foreground)
                                    })
                                },
                            )
                            .child(icon)
                            .tooltip({
                                let name = name.clone();
                                move |window, cx| Tooltip::new(name.clone()).build(window, cx)
                            })
                            .on_click(cx.listener(move |launcher, _, window, cx| {
                                launcher.switch_page(
                                    PageType::InstancePage { name: name.clone() },
                                    &[PageType::Instances],
                                    window,
                                    cx,
                                );
                            })),
                    );
                }
                groups.push(group.into_any_element());
            }

            v_flex()
                .items_center()
                .min_w_full()
                .max_w_full()
                .w_full()
                .min_h_0()
                .pt_1()
                .px_2()
                .gap_y_3()
                .children(groups)
                .overflow_y_scrollbar()
                .into_any_element()
        }
    }
}
