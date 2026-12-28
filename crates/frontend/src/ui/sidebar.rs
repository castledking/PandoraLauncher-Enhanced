use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme, Icon, Selectable, Sizable,
    button::{Button, ButtonVariants},
    h_flex,
    menu::{DropdownMenu, PopupMenuItem},
    scroll::ScrollableElement,
    tooltip::Tooltip,
    v_flex,
};
use schema::game::GameId;

use super::{LauncherUI, PageType};
use crate::{
    component::menu::MenuGroupItem,
    icon::PandoraIcon,
    interface_config::InterfaceConfig,
    png_render_cache,
    workspace::{SidebarLayout, WorkspaceNavigation, WorkspacePage},
};

pub(super) fn game_icon(game: GameId) -> AnyElement {
    game_icon_at(game, px(20.0))
}

pub(crate) fn game_icon_at(game: GameId, size: Pixels) -> AnyElement {
    match game {
        GameId::Minecraft => png_render_cache::embedded_image("images/grass-block-icon.png")
            .size(size)
            .flex_shrink_0()
            .into_any_element(),
        GameId::Hytale => png_render_cache::embedded_image("images/hytale-icon.png")
            .size(size)
            .flex_shrink_0()
            .into_any_element(),
        GameId::Horizon => png_render_cache::embedded_image("images/horizon-icon.png")
            .size(size)
            .flex_shrink_0()
            .into_any_element(),
        GameId::Unsupported => Icon::new(PandoraIcon::Box).size(size).flex_shrink_0().into_any_element(),
    }
}

fn icon_item(title: impl Into<SharedString>, icon: impl IntoElement, active: bool, cx: &App) -> Stateful<Div> {
    let title = title.into();
    let accent = cx.theme().sidebar_accent;
    let foreground = cx.theme().sidebar_accent_foreground;
    div()
        .id(title.clone())
        .p_2()
        .rounded(cx.theme().radius)
        .when(active, |this| this.bg(accent).text_color(foreground))
        .hover(move |this| this.bg(accent).text_color(foreground))
        .cursor_pointer()
        .child(icon)
        .tooltip(move |window, cx| Tooltip::new(title.clone()).build(window, cx))
}

impl LauncherUI {
    pub(super) fn sidebar_navigation(
        &self,
        layout: SidebarLayout,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let config = InterfaceConfig::get(cx);
        let route = config.main_page.clone();
        let navigation = config.workspace.clone();
        let active_game = navigation.active_game(&route);
        let show_icons = config.show_sidebar_icons;
        let show_recent = config.show_recent_instances;
        let show_quickplay = config.show_quickplay_page;
        let show_skins = !config.hide_skins;
        let expanded = layout == SidebarLayout::Expanded;
        let border = cx.theme().border;
        let sidebar = v_flex()
            .w_full()
            .flex_1()
            .min_h_0()
            .px_2()
            .gap_3()
            .when(!expanded, |this| this.items_center());

        // One Quickplay for every game, above them; it switches between them itself
        let on_quickplay = route.workspace().is_some_and(|(_, page)| page == WorkspacePage::Quickplay);
        let quickplay = show_quickplay.then(|| {
            let target = navigation.quickplay_target(show_skins);
            let click = cx.listener(move |this, _, window, cx| this.switch_page(target.clone(), &[], window, cx));
            let title = WorkspacePage::Quickplay.title();
            let icon = WorkspacePage::Quickplay.icon();
            if expanded {
                div()
                    .w_full()
                    .child(MenuGroupItem::new(title).icon(icon).active(on_quickplay).on_click(click))
                    .into_any_element()
            } else {
                icon_item(title, Icon::new(icon).size_5(), on_quickplay, cx)
                    .on_click(click)
                    .into_any_element()
            }
        });

        let games = navigation
            .games()
            .map(|game| {
                let active = game == active_game && !on_quickplay;
                let open = navigation.expanded(game);
                let target = navigation.target(game, None, show_quickplay, show_skins);
                let activate = cx.listener(move |this, _, window, cx| {
                    if expanded {
                        InterfaceConfig::get_mut(cx).workspace.set_expanded(game, true);
                    }
                    this.switch_page(target.clone(), &[], window, cx);
                    cx.notify();
                });

                let heading = if expanded {
                    h_flex()
                        .w_full()
                        .gap_1()
                        .child(div().flex_1().min_w_0().child(
                            MenuGroupItem::new(game.name()).icon(game_icon(game)).active(active).on_click(activate),
                        ))
                        .child(
                            icon_item(
                                if open {
                                    t::workspace::collapse_section()
                                } else {
                                    t::workspace::expand_section()
                                },
                                if open {
                                    PandoraIcon::ChevronDown
                                } else {
                                    PandoraIcon::ChevronRight
                                },
                                false,
                                cx,
                            )
                            .on_click(cx.listener(move |_, _, _, cx| {
                                InterfaceConfig::get_mut(cx).workspace.set_expanded(game, !open);
                                cx.notify();
                            })),
                        )
                        .into_any_element()
                } else {
                    icon_item(game.name(), game_icon(game), active, cx).on_click(activate).into_any_element()
                };

                let links = (expanded && open).then(|| {
                    navigation
                        .pages(game, show_quickplay, show_skins)
                        .filter(|&page| page != WorkspacePage::Quickplay)
                        .map(|page| {
                            let target = navigation.target(game, Some(page), show_quickplay, show_skins);
                            let selected = route.workspace() == Some((game, page));
                            let click = cx
                                .listener(move |this, _, window, cx| this.switch_page(target.clone(), &[], window, cx));
                            MenuGroupItem::new(page.title())
                                .when(show_icons, |this| this.icon(page.icon()))
                                .active(selected)
                                .on_click(click)
                        })
                        .collect::<Vec<_>>()
                });
                v_flex()
                    .id(game.name())
                    .gap_1()
                    .when_else(expanded, |this| this.w_full(), |this| this.items_center())
                    .child(heading)
                    .when_some(links, |this, links| this.child(v_flex().gap_1().pl_3().children(links)))
            })
            .collect::<Vec<_>>();

        let files = [
            (PageType::Import, t::import::label(), PandoraIcon::Download),
            (PageType::Syncing, t::instance::sync::label(), PandoraIcon::RefreshCcw),
        ]
        .into_iter()
        .map(|(page, title, icon)| {
            let selected = page == route;
            let click = cx.listener(move |this, _, window, cx| this.switch_page(page.clone(), &[], window, cx));
            if expanded {
                MenuGroupItem::new(title)
                    .when(show_icons, |this| this.icon(icon))
                    .active(selected)
                    .on_click(click)
                    .into_any_element()
            } else {
                icon_item(title, icon, selected, cx).on_click(click).into_any_element()
            }
        })
        .collect::<Vec<_>>();

        let recent = if !show_recent {
            None
        } else if expanded {
            let items = self
                .recent_instances
                .iter()
                .map(|instance| {
                    let name = instance.name.clone();
                    let target = PageType::InstancePage { name };
                    let size = window.rem_size().as_f32().round() as u32;
                    let icon = if let Some(image) = &instance.icon {
                        png_render_cache::render_with_transform(
                            image.clone(),
                            png_render_cache::ImageTransformation::Resize {
                                width: size,
                                height: size,
                            },
                            cx,
                        )
                        .size(px(size as f32))
                        .flex_shrink_0()
                        .rounded(cx.theme().radius)
                        .into_any_element()
                    } else {
                        Icon::default()
                            .path(
                                instance
                                    .configuration
                                    .instance_fallback_icon
                                    .map_or("icons/box.svg", |icon| icon.as_str()),
                            )
                            .size_4()
                            .flex_shrink_0()
                            .into_any_element()
                    };
                    MenuGroupItem::new(instance.display_name())
                        .when(show_icons, |this| {
                            this.icon(
                                h_flex().gap_1().child(icon).child(game_icon_at(instance.configuration.game, px(12.0))),
                            )
                        })
                        .active(route == target)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.switch_page(target.clone(), &[PageType::Instances], window, cx);
                        }))
                })
                .collect::<Vec<_>>();
            (!items.is_empty()).then(|| {
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .px_2()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(t::instance::recent()),
                    )
                    .children(items)
                    .into_any_element()
            })
        } else {
            let entries = self.recent_instances.clone();
            Some(
                Button::new("recent-instances")
                    .ghost()
                    .small()
                    .icon(PandoraIcon::Scroll)
                    .tooltip(t::instance::recent())
                    .dropdown_menu(move |mut menu, _, _| {
                        if entries.is_empty() {
                            return menu.item(PopupMenuItem::new(t::workspace::no_recent()).disabled(true));
                        }
                        for instance in &entries {
                            let name = instance.name.clone();
                            menu = menu.item(
                                PopupMenuItem::new(format!(
                                    "{} · {}",
                                    instance.display_name(),
                                    instance.configuration.game.name()
                                ))
                                .on_click(move |_, window, cx| {
                                    crate::root::switch_page(
                                        PageType::InstancePage { name: name.clone() },
                                        &[PageType::Instances],
                                        window,
                                        cx,
                                    );
                                }),
                            );
                        }
                        menu
                    })
                    .into_any_element(),
            )
        };

        sidebar
            .children(quickplay)
            .children(games)
            .child(
                v_flex()
                    .gap_1()
                    .pt_2()
                    .border_t_1()
                    .border_color(border)
                    .when_else(expanded, |this| this.w_full(), |this| this.items_center())
                    .when(expanded, |this| {
                        this.child(
                            div()
                                .px_2()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(t::instance::sync::files()),
                        )
                    })
                    .children(files),
            )
            .when_some(recent, ParentElement::child)
            .overflow_y_scrollbar()
            .into_any_element()
    }
}

/// The game a page is for, which switches to another, and tabs with that game's pages. They lose their
/// names where they don't fit in `width`, which `Navigation::compact` says. In the smallest of windows
/// that isn't enough, and there's only the one that's open. The sidebar has the others.
pub(super) struct Navigation {
    pub tabs: AnyElement,
    pub compact: bool,
}

impl Navigation {
    pub fn new(route: &PageType, width: Pixels, window: &Window, cx: &App) -> Option<Self> {
        let (game, page) = route.workspace()?;
        let config = InterfaceConfig::get(cx);
        let navigation = config.workspace.clone();
        let (show_quickplay, show_skins) = (config.show_quickplay_page, !config.hide_skins);
        let mut pages: Vec<_> = navigation.pages(game, show_quickplay, show_skins).collect();
        let compact = Self::width_with_names(&pages, window, cx) > width;
        if window.rem_size() * (3.5 + 1.75 * pages.len() as f32) > width {
            pages.retain(|tab| *tab == page);
        }

        let tabs = pages.into_iter().map(|tab| {
            let target = navigation.target(game, Some(tab), show_quickplay, show_skins);
            Button::new(tab.title())
                .small()
                .ghost()
                .icon(tab.icon())
                .map(|button| {
                    if compact {
                        button.tooltip(tab.title())
                    } else {
                        button.label(tab.title())
                    }
                })
                .selected(tab == page)
                .on_click(move |_, window, cx| crate::root::switch_page(target.clone(), &[], window, cx))
        });
        let tabs = h_flex()
            .flex_shrink_0()
            .gap_1()
            .child(game_switcher(game, page, navigation.clone(), show_quickplay, show_skins))
            .children(tabs)
            .into_any_element();
        Some(Self { tabs, compact })
    }

    fn width_with_names(pages: &[WorkspacePage], window: &Window, cx: &App) -> Pixels {
        // As the tabs are drawn: small text next to an icon, between the paddings and gaps
        let rem = window.rem_size();
        let mut style = window.text_style();
        style.font_family = cx.theme().font_family.clone();
        let names = pages.iter().map(|page| {
            let title = SharedString::from(page.title());
            let run = style.to_run(title.len());
            window.text_system().shape_line(title, rem * 0.875, &[run], None).width
        });
        names.fold(rem * 3.5, |width, name| width + name + rem * 2.5)
    }
}

/// The icon of a game, with a menu to go to the same page of another one.
fn game_switcher(
    game: GameId,
    page: WorkspacePage,
    navigation: WorkspaceNavigation,
    show_quickplay: bool,
    show_skins: bool,
) -> AnyElement {
    if navigation.games().count() < 2 {
        return div().px_2().child(game_icon(game)).into_any_element();
    }
    Button::new("switch-game")
        .ghost()
        .small()
        .child(game_icon(game))
        .dropdown_caret(true)
        .tooltip(t::workspace::switch_game())
        .dropdown_menu(move |menu, _, _| {
            navigation.games().fold(menu, |menu, choice| {
                let target = navigation.counterpart(choice, page, show_quickplay, show_skins);
                let title = target.workspace().map_or(page, |(_, page)| page).title();
                let item = PopupMenuItem::element(move |_, _| {
                    let name = format!("{} {title}", choice.name());
                    h_flex().gap_2().child(game_icon(choice)).child(name)
                });
                menu.item(item.checked(choice == game).on_click(move |_, window, cx| {
                    if choice != game {
                        crate::root::switch_page(target.clone(), &[], window, cx);
                    }
                }))
            })
        })
        .into_any_element()
}
