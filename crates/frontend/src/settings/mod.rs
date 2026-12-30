use std::{path::Path, rc::Rc, sync::Arc};

use bridge::{handle::BackendHandle, message::MessageToBackend};
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme, Root, Sizable, StyledExt, WindowExt,
    button::{Button, ButtonVariants},
    h_flex,
    input::{Input, InputEvent, InputState},
    notification::{Notification, NotificationType},
    separator::Separator,
    spinner::Spinner,
    switch::Switch,
    v_flex,
};
use schema::{
    backend_config::{BackendConfig, LaunchHooks, ProxyConfig, ResourceLimits, ServerDefaults},
    instance::{
        InstanceJavaRuntimeConfiguration, InstanceJvmBinaryConfiguration, InstanceJvmFlagsConfiguration,
        InstanceMemoryConfiguration,
    },
};

use crate::{
    component::{
        generic_title_bar::TitleBar,
        glass::WindowLook,
        resize_panel::{ResizePanel, ResizePanelState},
        setting_component::SettingComponent,
    },
    entity::DataEntities,
    icon::PandoraIcon,
    interface_config::InterfaceConfig,
    ui::PageType,
};

mod appearance;
mod content_labels;
mod files;
mod games;
mod general;
mod hooks;
mod java;
mod network;
mod redesign;
mod resources;
mod sections;
mod servers;
mod troubleshooting;

pub struct SettingsRoot {
    settings: Settings,
    data: DataEntities,
    search_state: Entity<InputState>,
    group_list_state: ListState,
    descriptions_visible: bool,
    use_custom_titlebar: bool,
    embedded: bool,
    /// That of the window the settings are in, unless it's the launcher's.
    window_look: WindowLook,
    /// Whether `settings` has the pages of the new layout or those of the old one.
    redesigned: bool,
    sidebar_state: ResizePanelState,
    redesign_sidebar_state: ResizePanelState,
    backend_handle: BackendHandle,
    get_configuration_task: Option<Task<()>>,
    actual_backend_config: Option<BackendConfig>,
    temp_backend_config: Option<BackendConfig>,
    on_receive_backend_config: OnReceiveBackendConfig,
    _select_file_task: Task<()>,
    _java_runtimes_task: Task<()>,
}

/// The width of the sidebar in one of the layouts, which stays as the user leaves it.
fn sidebar_state(default: f32, range: std::ops::RangeInclusive<f32>, cx: &App) -> ResizePanelState {
    let width = InterfaceConfig::get(cx)
        .settings_sidebar_width
        .filter(|width| width.is_finite())
        .unwrap_or(default)
        .clamp(*range.start(), *range.end());
    ResizePanelState::new(px(width), px(*range.start()), px(*range.end()))
        .fixed_width()
        .on_resize(|width, _, cx| {
            InterfaceConfig::get_mut(cx).settings_sidebar_width = Some(width.as_f32());
        })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum OnReceiveBackendConfig {
    DoNothing,
    ClearTemp,
    RequestAgainThenClearTemp,
}

impl SettingsRoot {
    pub(crate) fn new_embedded(
        data: &DataEntities,
        window: &mut Window,
        cx: &mut Context<crate::ui::LauncherUI>,
    ) -> Entity<Self> {
        cx.new(|cx| Self::new(data, true, window, cx))
    }

    fn new(data: &DataEntities, embedded: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search_state = cx.new(|cx| InputState::new(window, cx).placeholder(t::common::search()));
        cx.subscribe(&search_state, Self::on_search).detach();

        let mut root = Self {
            settings: create_settings(data, window, cx),
            data: data.clone(),
            search_state,
            use_custom_titlebar: crate::root::should_render_custom_titlebar(),
            embedded,
            window_look: WindowLook::default(),
            redesigned: !InterfaceConfig::get(cx).workspace.classic_look,
            sidebar_state: sidebar_state(175.0, 150.0..=225.0, cx),
            redesign_sidebar_state: sidebar_state(210.0, 180.0..=280.0, cx),
            group_list_state: ListState::new(0, ListAlignment::Top, px(100.)),
            descriptions_visible: InterfaceConfig::get(cx).show_settings_descriptions,
            backend_handle: data.backend_handle.clone(),
            get_configuration_task: None,
            actual_backend_config: None,
            temp_backend_config: None,
            on_receive_backend_config: OnReceiveBackendConfig::DoNothing,
            _select_file_task: Task::ready(()),
            _java_runtimes_task: Task::ready(()),
        };
        root.update_backend_configuration(cx);
        root
    }

    /// Moves to the layout of the look the user picked, staying on the same page if it has that one too.
    fn follow_layout_choice(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let redesigned = !InterfaceConfig::get(cx).workspace.classic_look;
        if self.redesigned == redesigned {
            return;
        }
        self.redesigned = redesigned;

        let title = self.settings.selected_page.map(|page| (self.settings.pages[page].title)());
        let data = self.data.clone();
        self.settings = create_settings(&data, window, cx);
        // Appearance has the setting for it in the old layout
        let page = |title| self.settings.pages.iter().position(|page| (page.title)() == title);
        self.settings.selected_page = title.and_then(page).or_else(|| page(t::settings::appearance())).or(Some(0));
        self.search_state.update(cx, |search, cx| search.set_value("", window, cx));
    }

    fn backend_config(&self) -> Option<&BackendConfig> {
        self.temp_backend_config.as_ref().or(self.actual_backend_config.as_ref())
    }

    /// Has the backend change its config, and shows the change without waiting for it to answer.
    fn edit_backend_config(
        &mut self,
        message: MessageToBackend,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut BackendConfig),
    ) {
        if let Some(mut pending) = self.backend_config().cloned() {
            edit(&mut pending);
            self.on_receive_backend_config = if self.temp_backend_config.is_some() {
                OnReceiveBackendConfig::RequestAgainThenClearTemp
            } else {
                OnReceiveBackendConfig::ClearTemp
            };
            self.temp_backend_config = Some(pending);
        }

        self.backend_handle.send(message);
        self.update_backend_configuration(cx);
        cx.notify();
    }

    pub fn set_proxy_settings(&mut self, proxy: ProxyConfig, cx: &mut Context<Self>) {
        let message = MessageToBackend::SetProxyConfiguration { config: proxy.clone() };
        self.edit_backend_config(message, cx, |config| config.proxy = proxy);
    }

    pub fn set_launch_defaults(
        &mut self,
        memory: Option<InstanceMemoryConfiguration>,
        jvm_flags: Option<InstanceJvmFlagsConfiguration>,
        jvm_binary: Option<InstanceJvmBinaryConfiguration>,
        java_runtime: Option<InstanceJavaRuntimeConfiguration>,
        cx: &mut Context<Self>,
    ) {
        let message = MessageToBackend::SetLaunchDefaults {
            memory: memory.clone(),
            jvm_flags: jvm_flags.clone(),
            jvm_binary: jvm_binary.clone(),
            java_runtime: java_runtime.clone(),
        };
        self.edit_backend_config(message, cx, |config| {
            config.memory = memory;
            config.jvm_flags = jvm_flags;
            config.jvm_binary = jvm_binary;
            config.java_runtime = java_runtime;
        });
    }

    /// Changes the players and settings new servers start with, and saves them.
    pub fn update_server_defaults(&mut self, cx: &mut Context<Self>, edit: impl FnOnce(&mut ServerDefaults)) {
        let Some(config) = self.backend_config() else {
            return;
        };
        let mut defaults = config.server_defaults.clone();
        edit(&mut defaults);
        if defaults == config.server_defaults {
            return;
        }
        let message = MessageToBackend::SetServerDefaults {
            defaults: defaults.clone(),
        };
        self.edit_backend_config(message, cx, |config| config.server_defaults = defaults);
    }

    /// Changes whether mods may be modified while an instance is running, and saves it.
    pub fn update_allow_modify_while_running(&mut self, cx: &mut Context<Self>, value: bool) {
        if self.backend_config().is_some_and(|config| config.allow_modify_while_running != value) {
            let message = MessageToBackend::SetAllowModifyWhileRunning { value };
            self.edit_backend_config(message, cx, |config| config.allow_modify_while_running = value);
        }
    }

    /// Changes whether new instances start with the sandbox enabled, and saves it.
    pub fn update_sandbox_by_default(&mut self, cx: &mut Context<Self>, value: bool) {
        if self.backend_config().is_some_and(|config| config.sandbox_by_default != value) {
            let message = MessageToBackend::SetSandboxByDefault { value };
            self.edit_backend_config(message, cx, |config| config.sandbox_by_default = value);
        }
    }

    /// Changes the commands run around every instance that has none of its own, and saves them.
    pub fn update_launch_hooks(&mut self, cx: &mut Context<Self>, edit: impl FnOnce(&mut LaunchHooks)) {
        let Some(config) = self.backend_config() else {
            return;
        };
        let mut hooks = config.launch_hooks.clone();
        edit(&mut hooks);
        if hooks == config.launch_hooks {
            return;
        }
        let message = MessageToBackend::SetLaunchHooks { hooks: hooks.clone() };
        self.edit_backend_config(message, cx, |config| config.launch_hooks = hooks);
    }

    /// Changes how much the launcher downloads, writes and keeps, and saves it.
    pub fn update_resource_limits(&mut self, cx: &mut Context<Self>, edit: impl FnOnce(&mut ResourceLimits)) {
        let Some(config) = self.backend_config() else {
            return;
        };
        let mut limits = config.resources;
        edit(&mut limits);
        if limits == config.resources {
            return;
        }
        let message = MessageToBackend::SetResourceLimits { limits };
        self.edit_backend_config(message, cx, |config| config.resources = limits);
    }

    pub fn select_path(
        &mut self,
        options: PathPromptOptions,
        handle: impl FnOnce(&mut Self, Option<Arc<Path>>, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let receiver = cx.prompt_for_paths(options);

        let this_entity = cx.entity();
        self._select_file_task = window.spawn(cx, async move |cx| {
            let Ok(result) = receiver.await else {
                return;
            };
            _ = cx.update_window_entity(&this_entity, move |this, window, cx| match result {
                Ok(Some(paths)) => {
                    (handle)(this, paths.first().map(|v| v.as_path().into()), cx);
                    cx.notify();
                },
                Ok(None) => {},
                Err(error) => {
                    let error = format!("{}", error);
                    let notification =
                        Notification::new().autohide(false).with_type(NotificationType::Error).title(error);
                    window.push_notification(notification, cx);
                },
            });
        });
    }

    pub fn update_backend_configuration(&mut self, cx: &mut Context<Self>) {
        if self.get_configuration_task.is_some() {
            return;
        }

        let (send, recv) = tokio::sync::oneshot::channel();
        self.get_configuration_task = Some(cx.spawn(async move |page, cx| {
            let config: BackendConfig = recv.await.unwrap_or_default();
            _ = page.update(cx, move |settings, cx| {
                settings.actual_backend_config = Some(config);
                settings.get_configuration_task = None;

                match settings.on_receive_backend_config {
                    OnReceiveBackendConfig::DoNothing => {},
                    OnReceiveBackendConfig::ClearTemp => {
                        settings.temp_backend_config = None;
                        settings.on_receive_backend_config = OnReceiveBackendConfig::DoNothing;
                    },
                    OnReceiveBackendConfig::RequestAgainThenClearTemp => {
                        settings.update_backend_configuration(cx);
                        settings.on_receive_backend_config = OnReceiveBackendConfig::ClearTemp;
                    },
                }

                cx.notify();
            });
        }));

        self.backend_handle.send(MessageToBackend::GetBackendConfiguration { channel: send });
    }
}

impl Render for SettingsRoot {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.follow_layout_choice(window, cx);
        let content = if self.redesigned {
            self.render_redesign(window, cx)
        } else {
            self.render_classic(cx)
        };

        let mut layers = Vec::new();
        if !self.embedded {
            // The main window draws these over whatever page it's on, settings included
            layers.extend(Root::render_dialog_layer(window, cx).map(IntoElement::into_any_element));
            layers.extend(Root::render_notification_layer(window, cx).map(IntoElement::into_any_element));
        }
        div()
            .size_full()
            .when(!self.embedded, |this| {
                self.window_look.follow_settings(window, cx);
                this.bg(cx.theme().background.opacity(InterfaceConfig::get(cx).background_solidity()))
            })
            .child(content)
            .children(layers)
    }
}

impl SettingsRoot {
    fn close(embedded: bool, window: &mut Window, cx: &mut App) {
        if embedded {
            // Settings is a page in the main window's history, so this returns to whatever was open
            // before it. Deferred for the same reason as `open_page`.
            window.defer(cx, |window, cx| crate::root::go_back(window, cx));
        } else {
            // A separate settings window has nowhere to go back to, and the page that opened it is
            // still open behind it
            window.remove_window();
        }
    }

    fn render_classic(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let version = option_env!("PANDORA_RELEASE_VERSION").unwrap_or("Dev");
        let version_icon = if version == "Dev" {
            PandoraIcon::GitBranch
        } else {
            PandoraIcon::Rocket
        };

        let sidebar = v_flex()
            .size_full()
            .p_3()
            .when(cfg!(target_os = "macos"), |this| this.pt_8())
            .gap_3()
            .child(Input::new(&self.search_state).prefix(PandoraIcon::Search).w_full())
            .children(self.render_sidebar_items(cx))
            .child(div().flex_1())
            .child(
                h_flex()
                    .text_sm()
                    .gap_2()
                    .overflow_x_hidden()
                    .whitespace_nowrap()
                    .child(version_icon.clone())
                    .child(
                        div()
                            .id("version-changelog")
                            .text_color(white())
                            .underline()
                            .cursor_pointer()
                            .child(version)
                            .on_click(|_, window, cx| crate::root::open_page(PageType::Changelog, &[], window, cx)),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new("settings-back")
                            .small()
                            .ghost()
                            .icon(PandoraIcon::ArrowLeft)
                            .label(t::settings::back())
                            .tooltip(if self.embedded {
                                t::settings::back_desc()
                            } else {
                                t::settings::close_window()
                            })
                            .on_click({
                                let embedded = self.embedded;
                                move |_, window, cx| Self::close(embedded, window, cx)
                            }),
                    ),
            );

        let left_content = if let Some(selected_page) = self.settings.selected_page {
            vec![
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child((self.settings.pages[selected_page].title)())
                    .into_any_element(),
            ]
        } else {
            vec![]
        };

        let content = v_flex()
            .size_full()
            .child(TitleBar {
                left_content,
                right_content: vec![],
                content_only: !self.use_custom_titlebar,
            })
            .child(self.render_page(cx));

        ResizePanel::new(&self.sidebar_state, sidebar, content).into_any_element()
    }

    pub fn render_sidebar_items(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let (pages, mut page_elements) = if let Some(searched) = &self.settings.searched_pages {
            (itertools::Either::Left(searched.iter().copied()), Vec::with_capacity(searched.len()))
        } else {
            (
                itertools::Either::Right(0..self.settings.pages.len()),
                Vec::with_capacity(self.settings.pages.len()),
            )
        };

        for page_ix in pages {
            let page = &self.settings.pages[page_ix];

            let mut page_element = h_flex()
                .id(("page_item", page_ix))
                .px_2()
                .py_px()
                .w_full()
                .justify_between()
                .rounded(cx.theme().radius)
                .text_sm()
                .overflow_x_hidden()
                .whitespace_nowrap()
                .child((page.title)())
                .on_click(cx.listener(move |root, _, _, cx| {
                    root.settings.selected_page = Some(page_ix);
                    root.settings.selected_group = None;
                    root.settings.deferred_scroll_to_group = false;
                    cx.notify();
                }));

            if self.settings.selected_page == Some(page_ix) {
                page_element = page_element
                    .font_medium()
                    .bg(cx.theme().sidebar_accent)
                    .text_color(cx.theme().sidebar_accent_foreground);
            } else {
                page_element = page_element.hover(|this| {
                    this.bg(cx.theme().sidebar_accent.opacity(0.8))
                        .text_color(cx.theme().sidebar_accent_foreground)
                })
            }

            if page.groups.len() > 1 {
                let (groups, mut group_elements) = if let Some(searched) = &page.searched_groups {
                    (itertools::Either::Left(searched.iter().copied()), Vec::with_capacity(searched.len()))
                } else {
                    (itertools::Either::Right(0..page.groups.len()), Vec::with_capacity(page.groups.len()))
                };

                for group_ix in groups {
                    let group = &page.groups[group_ix];

                    let Some(title) = group.title else {
                        continue;
                    };

                    let mut group_element = div()
                        .id(("group_item", page_ix * 100 + group_ix))
                        .px_2()
                        .py_px()
                        .w_full()
                        .rounded(cx.theme().radius)
                        .text_sm()
                        .overflow_x_hidden()
                        .whitespace_nowrap()
                        .hover(|this| {
                            this.bg(cx.theme().sidebar_accent.opacity(0.8))
                                .text_color(cx.theme().sidebar_accent_foreground)
                        })
                        .child((title)())
                        .on_mouse_down_out(cx.listener(|root, _, _, cx| {
                            root.settings.selected_group = None;
                            root.settings.deferred_scroll_to_group = false;
                            cx.notify();
                        }))
                        .on_click(cx.listener(move |root, _, _, cx| {
                            root.settings.selected_page = Some(page_ix);
                            root.settings.selected_group = Some(group_ix);
                            root.settings.deferred_scroll_to_group = true;
                            cx.notify();
                        }));

                    if self.settings.selected_page == Some(page_ix) && self.settings.selected_group == Some(group_ix) {
                        group_element = group_element.underline();
                    }

                    group_elements.push(group_element.into_any());
                }

                let combined = v_flex().w_full().child(page_element).child(
                    h_flex()
                        .w_full()
                        .child(Separator::vertical().mx_2())
                        .child(v_flex().w_full().children(group_elements)),
                );

                page_elements.push(combined.into_any());
            } else {
                page_elements.push(page_element.into_any());
            }
        }

        page_elements
    }

    pub fn render_page(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let Some(page_ix) = self.settings.selected_page else {
            return div().size_full().p_3().text_lg().child(t::common::no_results()).into_any();
        };

        let page = self.settings.pages[page_ix].clone();

        let group_count = page.searched_groups.as_ref().map(|g| g.len()).unwrap_or(page.groups.len());
        if self.group_list_state.item_count() != group_count {
            self.group_list_state.reset(group_count);
        }
        if self.settings.deferred_scroll_to_group {
            self.settings.deferred_scroll_to_group = false;
            if let Some(group) = self.settings.selected_group
                && group < group_count
            {
                self.group_list_state.scroll_to_reveal_item(group);
            }
        }
        let selected_group = self.settings.selected_group;
        let show_descriptions = InterfaceConfig::get(cx).show_settings_descriptions;
        if self.descriptions_visible != show_descriptions {
            self.descriptions_visible = show_descriptions;
            self.group_list_state.remeasure();
        }

        let entity = cx.entity();
        list(self.group_list_state.clone(), move |mut group_ix, window, cx| {
            cx.update_entity(&entity, |root, cx| {
                if let Some(searched) = &page.searched_groups {
                    group_ix = searched[group_ix];
                }
                let group = &page.groups[group_ix];

                let (items, mut item_elements) = if let Some(searched) = &group.searched_items {
                    (itertools::Either::Left(searched.iter().copied()), Vec::with_capacity(searched.len()))
                } else {
                    (itertools::Either::Right(0..group.items.len()), Vec::with_capacity(group.items.len()))
                };

                let mut has_backend_missing = false;

                for item_ix in items {
                    let item = &group.items[item_ix];
                    let description = item.shown_description(show_descriptions);

                    let widget = match root.render_widget(item, page_ix * 10000 + group_ix * 100 + item_ix, window, cx)
                    {
                        None => {
                            has_backend_missing = true;
                            continue;
                        },
                        Some(RenderedWidget::Beside(widget)) => widget,
                        Some(RenderedWidget::Below(widget)) => {
                            item_elements.push(
                                v_flex()
                                    .w_full()
                                    .gap_2()
                                    .child(v_flex().text_sm().child((item.title)()).children(description.map(|text| {
                                        div().text_color(cx.theme().muted_foreground).child(text)
                                    })))
                                    .child(widget),
                            );
                            continue;
                        },
                    };

                    let item_element = h_flex()
                        .justify_between()
                        .items_center()
                        .min_w_full()
                        .max_w_full()
                        .w_full()
                        .child(SettingComponent::new(
                            (item.title)().into(),
                            description.map(SharedString::from),
                            widget
                        ));

                    item_elements.push(item_element);
                }

                let items = v_flex()
                    .w_full()
                    .p_3()
                    .gap_3()
                    .border_1()
                    .border_color(cx.theme().border)
                    .rounded(cx.theme().radius_lg)
                    .line_height(rems(1.0))
                    .when(has_backend_missing, |this| {
                        this.child(h_flex().gap_1().child(t::settings::loading()).child(Spinner::new()))
                    })
                    .children(item_elements);

                if let Some(title) = group.title {
                    v_flex()
                        .size_full()
                        .px_3()
                        .py_1p5()
                        .child(
                            div()
                                .text_color(cx.theme().muted_foreground)
                                .when(selected_group == Some(group_ix), Styled::underline)
                                .child((title)()),
                        )
                        .child(items)
                        .into_any_element()
                } else {
                    v_flex().size_full().p_3().pb_1p5().child(items).into_any_element()
                }
            })
        })
        .size_full()
        .into_any_element()
    }

    /// The widget that shows and changes an item, or `None` until the backend has sent its config.
    /// `id` tells the item apart from every other one.
    fn render_widget(
        &mut self,
        item: &SettingItem,
        id: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<RenderedWidget> {
        let widget = match &item.widget {
            SettingItemWidget::None => Empty.into_any_element(),
            SettingItemWidget::Switch(get, set) => {
                let value = (get)(InterfaceConfig::get(cx));
                let set = *set;
                Switch::new(("switch-element", id))
                    .checked(value)
                    .on_click(move |value, _, cx| {
                        (set)(InterfaceConfig::get_mut(cx), *value);
                        cx.refresh_windows();
                    })
                    .into_any_element()
            },
            SettingItemWidget::Integer { get, set, min, max } => {
                let mut initialized = false;
                let state = window.use_keyed_state(("integer-element", id), cx, |window, cx| {
                    initialized = true;
                    let mut state = InputState::new(window, cx);
                    if let Some(min) = min {
                        state = state.min(*min as f64);
                    }
                    if let Some(max) = max {
                        state = state.max(*max as f64);
                    }
                    let value = (get)(cx);
                    state.set_value(format!("{}", value), window, cx);
                    state
                });
                if initialized {
                    let get = *get;
                    let set = *set;
                    let min = *min;
                    let max = *max;
                    cx.subscribe_in(&state, window, move |_, entity, event: &InputEvent, window, cx| {
                        if !matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                            return;
                        }

                        let value = entity.read(cx).value();

                        if let Ok(val) = value.parse::<f64>() {
                            let mut val = val.round() as i32;
                            if let Some(min) = min {
                                val = val.max(min);
                            }
                            if let Some(max) = max {
                                val = val.min(max);
                            }
                            (set)(val, cx);
                        }

                        let new_value = format!("{}", (get)(cx));
                        if new_value != value {
                            entity.update(cx, |input, cx| {
                                input.set_value(new_value, window, cx);
                            });
                        }
                    })
                    .detach();
                }
                gpui_component::input::NumberInput::new(&state).w(px(200.0)).into_any_element()
            },
            SettingItemWidget::Backend(func) => (func)(self.backend_config()?, window, cx),
            SettingItemWidget::Any(func) => (func)(window, cx),
            SettingItemWidget::FullWidth(func) => return Some(RenderedWidget::Below((func)(window, cx))),
            SettingItemWidget::BackendFullWidth(func) => {
                return Some(RenderedWidget::Below((func)(self.backend_config()?, window, cx)));
            },
        };
        Some(RenderedWidget::Beside(widget))
    }

    pub fn on_search(&mut self, entity: Entity<InputState>, event: &InputEvent, cx: &mut Context<Self>) {
        if let InputEvent::Change = event {
            let page = self.settings.selected_page;
            self.settings.search(&*entity.read(cx).value());
            if self.redesigned {
                // Results from every page show at once there, so the page to return to stays picked
                self.settings.selected_page = page;
            }
            cx.notify();
        }
    }
}

#[derive(Default, Clone)]
enum SettingItemWidget {
    #[default]
    None,
    Switch(fn(&InterfaceConfig) -> bool, fn(&mut InterfaceConfig, bool)),
    Integer {
        get: fn(&App) -> i32,
        set: fn(i32, &mut App),
        min: Option<i32>,
        max: Option<i32>,
    },
    Backend(Rc<dyn Fn(&BackendConfig, &mut Window, &mut Context<SettingsRoot>) -> AnyElement>),
    Any(Rc<dyn Fn(&mut Window, &mut Context<SettingsRoot>) -> AnyElement>),
    /// Laid out under the title and description, across the whole width, for widgets too large
    /// to sit beside them.
    FullWidth(Rc<dyn Fn(&mut Window, &mut Context<SettingsRoot>) -> AnyElement>),
    /// [`SettingItemWidget::FullWidth`], for a widget that shows part of the backend config.
    BackendFullWidth(Rc<dyn Fn(&BackendConfig, &mut Window, &mut Context<SettingsRoot>) -> AnyElement>),
}

/// Where a widget goes in relation to its item's title and description.
enum RenderedWidget {
    Beside(AnyElement),
    Below(AnyElement),
}

struct SettingItem {
    title: fn() -> &'static str,
    description: fn() -> &'static str,
    /// Shows the description even with descriptions off, as it says something to know beforehand.
    always_described: bool,
    widget: SettingItemWidget,
    /// Tells whether the item does anything with the current settings. The new layout leaves it out
    /// otherwise, unless it's searched for.
    shown: Option<fn(&BackendConfig, &InterfaceConfig) -> bool>,
    casefolded_title: Option<String>,
    casefolded_description: Option<String>,
}

impl SettingItem {
    fn shown_description(&self, show_descriptions: bool) -> Option<&'static str> {
        let show = show_descriptions || self.always_described;
        show.then(self.description).filter(|text| !text.is_empty())
    }
}

impl Clone for SettingItem {
    fn clone(&self) -> Self {
        Self {
            title: self.title.clone(),
            description: self.description.clone(),
            widget: self.widget.clone(),
            always_described: self.always_described,
            shown: self.shown,
            casefolded_title: None,
            casefolded_description: None,
        }
    }
}

impl Default for SettingItem {
    fn default() -> Self {
        Self {
            title: || "",
            description: || "",
            always_described: false,
            widget: SettingItemWidget::default(),
            shown: None,
            casefolded_title: None,
            casefolded_description: None,
        }
    }
}

impl SettingItem {
    fn shown_if(mut self, shown: fn(&BackendConfig, &InterfaceConfig) -> bool) -> Self {
        self.shown = Some(shown);
        self
    }

    pub fn matches_search(&self, query: &str) -> bool {
        if let Some(casefolded_title) = &self.casefolded_title
            && casefolded_title.contains(query)
        {
            return true;
        }
        if let Some(casefolded_description) = &self.casefolded_description
            && casefolded_description.contains(query)
        {
            return true;
        }
        false
    }
}

#[derive(Clone)]
struct SettingGroup {
    title: Option<fn() -> &'static str>,
    items: Rc<[SettingItem]>,
    searched_items: Option<Rc<[usize]>>,
}

impl SettingGroup {
    fn new(title: Option<fn() -> &'static str>, items: impl Into<Rc<[SettingItem]>>) -> Self {
        Self {
            title,
            items: items.into(),
            searched_items: None,
        }
    }

    pub fn reset_search(&mut self) {
        self.searched_items = None;
    }

    pub fn refine_search(&mut self, query: &str) -> bool {
        debug_assert!(!query.is_empty());

        let Some(previous) = &self.searched_items else {
            return self.search(query);
        };

        let mut searched = previous.to_vec();
        searched.retain(|index| self.items[*index].matches_search(query));
        let any_matches = !searched.is_empty();
        self.searched_items = Some(searched.into());
        any_matches
    }

    pub fn search(&mut self, query: &str) -> bool {
        if query.is_empty() {
            self.searched_items = None;
            return true;
        }

        let mut searched = Vec::new();
        for (index, group) in self.items.iter().enumerate() {
            if group.matches_search(query) {
                searched.push(index);
            }
        }
        let any_matches = !searched.is_empty();
        if searched.len() == self.items.len() {
            self.searched_items = None;
        } else {
            self.searched_items = Some(searched.into());
        }
        any_matches
    }
}

#[derive(Clone)]
struct SettingPage {
    title: fn() -> &'static str,
    groups: Rc<[SettingGroup]>,
    searched_groups: Option<Rc<[usize]>>,
    look: PageLook,
}

/// What the new layout shows of a page besides its settings.
#[derive(Clone)]
struct PageLook {
    /// The heading the page is listed under, along with those around it that have the same one.
    section: fn() -> &'static str,
    icon: PandoraIcon,
    description: fn() -> &'static str,
}

impl SettingPage {
    fn new(title: fn() -> &'static str, groups: Vec<SettingGroup>) -> Self {
        Self {
            title,
            groups: groups.into(),
            searched_groups: None,
            look: PageLook {
                section: || "",
                icon: PandoraIcon::Settings,
                description: || "",
            },
        }
    }

    fn look(mut self, section: fn() -> &'static str, icon: PandoraIcon, description: fn() -> &'static str) -> Self {
        self.look = PageLook {
            section,
            icon,
            description,
        };
        self
    }

    pub fn reset_search(&mut self) {
        let groups = Rc::make_mut(&mut self.groups);
        for group in groups {
            group.reset_search();
        }
        self.searched_groups = None;
    }

    pub fn refine_search(&mut self, query: &str) -> bool {
        debug_assert!(!query.is_empty());

        let Some(previous) = &self.searched_groups else {
            return self.search(query);
        };

        let groups = Rc::make_mut(&mut self.groups);

        let mut searched = previous.to_vec();
        searched.retain(|index| groups[*index].refine_search(query));
        let any_matches = !searched.is_empty();
        self.searched_groups = Some(searched.into());
        any_matches
    }

    pub fn search(&mut self, query: &str) -> bool {
        debug_assert!(!query.is_empty());

        let groups = Rc::make_mut(&mut self.groups);

        let mut searched = Vec::new();
        for (index, group) in groups.iter_mut().enumerate() {
            if group.search(query) {
                searched.push(index);
            }
        }
        let any_matches = !searched.is_empty();
        if searched.len() == self.groups.len() {
            self.searched_groups = None;
        } else {
            self.searched_groups = Some(searched.into());
        }
        any_matches
    }
}

struct Settings {
    pages: Box<[SettingPage]>,
    selected_page: Option<usize>,
    selected_group: Option<usize>,
    deferred_scroll_to_group: bool,
    searched_pages: Option<Vec<usize>>,
    last_language_id: Option<u8>,
    last_query: Option<String>,
}

impl Settings {
    pub fn search(&mut self, query: &str) {
        self.selected_group = None;
        self.deferred_scroll_to_group = false;

        if query.is_empty() {
            for page in &mut self.pages {
                page.reset_search();
            }
            self.last_query = None;
            self.searched_pages = None;
            if self.selected_page.is_none() {
                self.selected_page = Some(0);
            }
            return;
        }

        let lang_id = t::get_current_lang_id();

        if self.last_language_id != Some(lang_id) {
            self.last_language_id = Some(lang_id);

            for page in &mut self.pages {
                let groups = Rc::make_mut(&mut page.groups);
                for group in groups {
                    let items = Rc::make_mut(&mut group.items);
                    for item in items {
                        item.casefolded_title = Some(casefold::simple_fold((item.title)().to_string()));
                        item.casefolded_description = Some(casefold::simple_fold((item.description)().to_string()));
                    }
                }
            }
        }

        let query = casefold::simple_fold(query.to_string());

        let searched = if let Some(searched) = &mut self.searched_pages
            && let Some(last_query) = &self.last_query
            && query.contains(last_query)
        {
            searched.retain(|index| self.pages[*index].refine_search(&*query));
            searched
        } else {
            let searched = self.searched_pages.get_or_insert_default();
            searched.clear();

            for (index, page) in self.pages.iter_mut().enumerate() {
                if page.search(&*query) {
                    searched.push(index);
                }
            }
            searched
        };

        // Update selected page
        if searched.is_empty() {
            self.selected_page = None;
        } else if let Some(old_selected) = self.selected_page {
            if !searched.contains(&old_selected) {
                self.selected_page = Some(searched.first().copied().unwrap());
            }
        } else {
            self.selected_page = Some(searched.first().copied().unwrap());
        }

        // Set last query
        self.last_query = Some(query);
    }
}

pub fn open_settings_window(main_window: &Window, data: &DataEntities, cx: &mut App) {
    let separate_window = InterfaceConfig::get(cx).settings_separate_window;
    log::debug!("[settings-open] Settings button activated; separate_window={separate_window}");
    if !separate_window {
        log::debug!("[settings-open] Scheduling embedded Settings page after the current UI event");
        main_window.defer(cx, |window, cx| {
            log::debug!("[settings-open] Deferred embedded Settings page route running");
            crate::root::switch_page(PageType::Settings, &[], window, cx);
            log::debug!("[settings-open] Main window page after switch: {:?}", InterfaceConfig::get(cx).main_page);
        });
        return;
    }
    log::debug!("[settings-open] Looking for an existing separate Settings window");
    let existing = cx.windows().into_iter().find_map(|w| {
        let root = w.downcast::<Root>()?;
        if !root.read(cx).ok()?.view().clone().downcast::<SettingsRoot>().is_ok() {
            return None;
        }
        Some(root)
    });
    if let Some(existing) = existing {
        _ = existing.update(cx, |_, window, _| window.activate_window());
        return;
    }

    let use_custom_titlebar = crate::root::should_render_custom_titlebar();
    let display_id = main_window.display(cx).map(|d| d.id());
    let options = WindowOptions {
        titlebar: Some(TitlebarOptions {
            title: Some(t::settings::title().into()),
            appears_transparent: use_custom_titlebar,
            ..Default::default()
        }),
        app_owns_titlebar_drag: use_custom_titlebar,
        window_decorations: Some(if use_custom_titlebar {
            WindowDecorations::Client
        } else {
            WindowDecorations::Server
        }),
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(display_id, size(px(960.0), px(540.0)), cx))),
        window_min_size: Some(size(px(480.0), px(270.0))),
        kind: if InterfaceConfig::get(cx).settings_hyprland_popout && crate::is_on_hyprland() {
            WindowKind::Floating
        } else {
            WindowKind::Normal
        },
        ..Default::default()
    };
    _ = cx.open_window(options, |window, cx| {
        let settings_root = cx.new(|cx| SettingsRoot::new(data, false, window, cx));
        // They have a background of their own, which can be see-through
        cx.new(|cx| Root::new(settings_root, window, cx).bg(gpui::transparent_black()))
    });
}

fn create_settings(data: &DataEntities, window: &mut Window, cx: &mut App) -> Settings {
    let pages = if !InterfaceConfig::get(cx).workspace.classic_look {
        sections::create_pages(data, window, cx)
    } else {
        vec![
            general::create_page(window, cx),
            files::create_page(window, cx),
            appearance::create_page(window, cx),
            content_labels::create_page(data, window, cx),
            java::create_page(),
            servers::create_page(data),
            network::create_page(),
            games::create_page(),
        ]
    };
    Settings {
        pages: pages.into_boxed_slice(),
        selected_page: Some(0),
        selected_group: None,
        deferred_scroll_to_group: false,
        searched_pages: None,
        last_language_id: None,
        last_query: None,
    }
}

#[cfg(test)]
mod tests {
    use super::SettingItem;

    #[test]
    fn descriptions_switch_hides_hints_but_preserves_warnings_when_cloned() {
        let mut item = SettingItem {
            description: || "Hint",
            ..Default::default()
        };
        assert_eq!(item.shown_description(true), Some("Hint"));
        assert_eq!(item.shown_description(false), None);
        item.always_described = true;
        assert_eq!(item.clone().shown_description(false), Some("Hint"));
        assert_eq!(SettingItem::default().shown_description(true), None);
    }
}
