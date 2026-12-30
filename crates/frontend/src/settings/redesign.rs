//! The new layout: pages in sections, and cards with a line between their settings.

use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme, Icon, Sizable, StyledExt,
    button::{Button, ButtonVariants},
    h_flex,
    input::Input,
    scroll::ScrollableElement,
    spinner::Spinner,
    v_flex,
};

use crate::{
    component::{
        generic_title_bar::TitleBar,
        glass::{glass, glass_pane, has_background},
        resize_panel::ResizePanel,
        setting_component::SettingComponent,
    },
    icon::PandoraIcon,
    interface_config::InterfaceConfig,
    settings::{RenderedWidget, SettingPage, SettingsRoot},
    ui::PageType,
};

/// Past this, a switch ends up too far from its title to tell which one it belongs to.
const MAX_CONTENT_WIDTH: Pixels = px(820.0);

/// Between the edges of the glass that's under the settings and what's on it.
const GLASS_PADDING: Pixels = px(20.0);

/// Keeps state that goes by an item's number apart from that of the old layout.
const ITEM_IDS: usize = 1_000_000;

impl SettingsRoot {
    pub(super) fn render_redesign(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let searching = self.settings.searched_pages.is_some();
        let title = if searching {
            t::settings::search_results()
        } else {
            self.settings
                .selected_page
                .map(|page| (self.settings.pages[page].title)())
                .unwrap_or_default()
        };

        let sidebar = self.render_sections(searching, cx);
        let content = if searching {
            self.render_results(window, cx)
        } else {
            self.render_selected_page(window, cx)
        };

        let content = v_flex().w_full().gap_5().children(content);
        // Over a picture, the settings are only easy to read with something in between
        let content = v_flex().w_full().mx_auto().map(|this| {
            if self.on_glass(cx) {
                this.max_w(MAX_CONTENT_WIDTH + GLASS_PADDING * 2.0)
                    .p_4()
                    .child(div().relative().w_full().child(glass_pane(cx)).child(content.p(GLASS_PADDING)))
            } else {
                this.max_w(MAX_CONTENT_WIDTH).p_5().child(content)
            }
        });

        let content = v_flex()
            .size_full()
            .child(TitleBar {
                left_content: vec![div().flex_1().min_w_0().truncate().child(title).into_any_element()],
                right_content: vec![],
                content_only: !self.use_custom_titlebar,
            })
            .child(
                div()
                    // Each page keeps its own place, and results start at the top
                    .id((
                        "settings-page",
                        if searching {
                            usize::MAX
                        } else {
                            self.settings.selected_page.unwrap_or(0)
                        },
                    ))
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(v_flex().size_full().overflow_y_scrollbar().child(content)),
            );

        ResizePanel::new(&self.redesign_sidebar_state, sidebar, content).into_any_element()
    }

    /// Whether the settings are drawn over the launcher's background, which a window of their own
    /// doesn't have.
    fn on_glass(&self, cx: &App) -> bool {
        self.embedded && has_background(cx)
    }

    fn render_sections(&mut self, searching: bool, cx: &mut Context<Self>) -> AnyElement {
        let embedded = self.embedded;
        let pages = self
            .settings
            .searched_pages
            .clone()
            .unwrap_or_else(|| (0..self.settings.pages.len()).collect());

        let show_icons = InterfaceConfig::get(cx).show_settings_sidebar_icons;
        let mut rows = Vec::with_capacity(pages.len() + 4);
        let mut section = None;
        for page_ix in pages {
            let page = &self.settings.pages[page_ix];
            let page_section = (page.look.section)();
            if section != Some(page_section) {
                rows.push(
                    div()
                        .px_2()
                        .pb_1()
                        .when(section.is_some(), |this| this.pt_3())
                        .text_xs()
                        .font_semibold()
                        .text_color(cx.theme().muted_foreground)
                        .child(page_section.to_uppercase())
                        .into_any_element(),
                );
                section = Some(page_section);
            }

            let selected = !searching && self.settings.selected_page == Some(page_ix);
            let (background, foreground) = (cx.theme().sidebar_accent, cx.theme().sidebar_accent_foreground);
            rows.push(
                h_flex()
                    .id(("settings-section-page", page_ix))
                    .w_full()
                    .flex_shrink_0()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .rounded(cx.theme().radius)
                    .text_sm()
                    .cursor_pointer()
                    .map(|this| {
                        if selected {
                            this.font_medium().bg(background).text_color(foreground)
                        } else {
                            this.hover(|this| this.bg(background.opacity(0.8)).text_color(foreground))
                        }
                    })
                    .when(show_icons, |this| this.child(Icon::new(page.look.icon.clone()).small().flex_shrink_0()))
                    .child(div().flex_1().min_w_0().truncate().child((page.title)()))
                    .on_click(cx.listener(move |root, _, window, cx| root.open_settings_page(page_ix, window, cx)))
                    .into_any_element(),
            );
        }

        let version = option_env!("PANDORA_RELEASE_VERSION").unwrap_or("Dev");
        let version_icon = if version == "Dev" {
            PandoraIcon::GitBranch
        } else {
            PandoraIcon::Rocket
        };

        v_flex()
            .relative()
            .size_full()
            .pt_3()
            .when(cfg!(target_os = "macos"), |this| this.pt_8())
            .child(glass(cx.theme().background))
            .child(
                v_flex()
                    .px_3()
                    .pb_3()
                    .gap_2()
                    .child(
                        h_flex().child(
                            Button::new("settings-back")
                                .small()
                                .ghost()
                                .icon(PandoraIcon::ArrowLeft)
                                .label(t::settings::back())
                                .tooltip(if embedded {
                                    t::settings::back_desc()
                                } else {
                                    t::settings::close_window()
                                })
                                .on_click(move |_, window, cx| Self::close(embedded, window, cx)),
                        ),
                    )
                    .child(Input::new(&self.search_state).prefix(PandoraIcon::Search).cleanable(true).w_full()),
            )
            .child(
                div().flex_1().min_h_0().w_full().child(
                    v_flex()
                        .size_full()
                        .overflow_y_scrollbar()
                        .child(v_flex().w_full().px_3().pb_3().children(rows)),
                ),
            )
            .child(
                h_flex()
                    .px_5()
                    .py_3()
                    .gap_2()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .overflow_x_hidden()
                    .whitespace_nowrap()
                    .child(Icon::new(version_icon).small())
                    .child(
                        div()
                            .id("version-changelog")
                            .underline()
                            .cursor_pointer()
                            .hover(|this| this.text_color(cx.theme().foreground))
                            .child(version)
                            .on_click(|_, window, cx| crate::root::open_page(PageType::Changelog, &[], window, cx)),
                    )
                    .child(div().flex_1())
                    .child(system_name()),
            )
            .into_any_element()
    }

    fn open_settings_page(&mut self, page_ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.settings.search("");
        self.search_state.update(cx, |search, cx| search.set_value("", window, cx));
        self.settings.selected_page = Some(page_ix);
        cx.notify();
    }

    fn render_selected_page(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let page_ix = self.settings.selected_page.unwrap_or(0);
        let page = self.settings.pages[page_ix].clone();

        let mut content = Vec::new();
        if InterfaceConfig::get(cx).show_settings_descriptions {
            let description = (page.look.description)();
            let muted = cx.theme().muted_foreground;
            content.push(div().text_sm().text_color(muted).child(description).into_any_element());
        }
        content.extend(self.render_groups(page_ix, &page, false, window, cx));
        content
    }

    /// Everything that was found, under the pages it's on.
    fn render_results(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let pages = self.settings.searched_pages.clone().unwrap_or_default();
        if pages.is_empty() {
            return vec![
                div()
                    .text_color(cx.theme().muted_foreground)
                    .child(t::common::no_results())
                    .into_any_element(),
            ];
        }

        let mut content = Vec::with_capacity(pages.len());
        for page_ix in pages {
            let page = self.settings.pages[page_ix].clone();
            let heading = h_flex()
                .id(("settings-result-page", page_ix))
                .gap_2()
                .font_semibold()
                .cursor_pointer()
                .hover(|this| this.underline())
                .child(Icon::new(page.look.icon.clone()))
                .child((page.title)())
                .on_click(cx.listener(move |root, _, window, cx| root.open_settings_page(page_ix, window, cx)));
            content.push(
                v_flex()
                    .w_full()
                    .gap_3()
                    .child(h_flex().child(heading))
                    .children(self.render_groups(page_ix, &page, true, window, cx))
                    .into_any_element(),
            );
        }
        content
    }

    fn render_groups(
        &mut self,
        page_ix: usize,
        page: &SettingPage,
        searching: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let show_descriptions = InterfaceConfig::get(cx).show_settings_descriptions;
        let (mut border, muted) = (cx.theme().border, cx.theme().muted_foreground);
        let glass = self.on_glass(cx);
        if glass {
            border = cx.theme().foreground.opacity(0.1);
        }
        let groups = page.searched_groups.as_deref().map(<[_]>::to_vec);

        let mut content = Vec::new();
        for group_ix in groups.unwrap_or_else(|| (0..page.groups.len()).collect()) {
            let group = &page.groups[group_ix];
            let items = group.searched_items.as_deref().map(<[_]>::to_vec);

            let mut rows = Vec::new();
            let mut waiting = false;
            for item_ix in items.unwrap_or_else(|| (0..group.items.len()).collect()) {
                let item = &group.items[item_ix];
                if !searching
                    && let Some(shown) = item.shown
                    && !self.backend_config().is_some_and(|backend| shown(backend, InterfaceConfig::get(cx)))
                {
                    continue;
                }

                let id = ITEM_IDS + page_ix * 10000 + group_ix * 100 + item_ix;
                let Some(widget) = self.render_widget(item, id, window, cx) else {
                    waiting = true;
                    continue;
                };
                let title = (item.title)();
                let description = item.shown_description(show_descriptions);
                rows.push(match widget {
                    RenderedWidget::Beside(widget) => {
                        SettingComponent::new(title.into(), description.map(SharedString::from), widget)
                            .heading()
                            .into_any_element()
                    },
                    RenderedWidget::Below(widget) => v_flex()
                        .w_full()
                        .gap_2()
                        .child(
                            v_flex()
                                .text_sm()
                                .child(div().font_medium().child(title))
                                .children(description.map(|text| div().text_color(muted).child(text))),
                        )
                        .child(widget)
                        .into_any_element(),
                });
            }
            if waiting {
                rows.push(
                    h_flex()
                        .gap_2()
                        .text_sm()
                        .text_color(muted)
                        .child(Spinner::new())
                        .child(t::settings::loading())
                        .into_any_element(),
                );
            }
            if rows.is_empty() {
                continue;
            }

            let card = v_flex()
                .w_full()
                .border_1()
                .border_color(border)
                .rounded(cx.theme().radius_lg)
                .when(glass, |this| this.bg(cx.theme().foreground.opacity(0.03)))
                .line_height(rems(1.1))
                .children(rows.into_iter().enumerate().map(|(index, row)| {
                    div()
                        .w_full()
                        .px_4()
                        .py_3()
                        .when(index > 0, |this| this.border_t_1().border_color(border))
                        .child(row)
                }));

            // The page's title already says it for a group that has none, and over results it only
            // comes between them
            let title = group.title.filter(|_| !searching);
            content.push(
                v_flex()
                    .w_full()
                    .gap_2()
                    .children(title.map(|title| div().font_semibold().child(title())))
                    .child(card)
                    .into_any_element(),
            );
        }
        content
    }
}

fn system_name() -> &'static str {
    match std::env::consts::OS {
        "linux" => "Linux",
        "macos" => "macOS",
        "windows" => "Windows",
        other => other,
    }
}
