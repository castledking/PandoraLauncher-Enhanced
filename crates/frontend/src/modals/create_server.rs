use std::{path::Path, sync::Arc};

use bridge::{handle::BackendHandle, instance::InstanceID, message::MessageToBackend, modal_action::ModalAction};
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme, Disableable, Icon, Sizable, StyledExt, WindowExt,
    button::{Button, ButtonVariants},
    checkbox::Checkbox,
    dialog::Dialog,
    h_flex,
    input::{Input, InputEvent, InputState},
    menu::{DropdownMenu, PopupMenuItem},
    select::{Select, SelectEvent, SelectState},
    skeleton::Skeleton,
    v_flex,
};
use rustc_hash::FxHashMap;
use schema::{
    loader::Loader,
    server::{ServerPlatform, client_can_log_in},
};
use ustr::Ustr;

use crate::{
    component::named_dropdown::{DropdownName, NamedDropdown, NamedDropdownItem},
    entity::instance::InstanceEntries,
    icon::PandoraIcon,
    pages::{instances_page::VersionList, servers_page::platform_icon},
};

pub const EULA_URL: &str = "https://aka.ms/MinecraftEULA";

/// Servers for plugins, then for mods, then a server that isn't Minecraft's own underneath and those
/// for a version most people aren't after.
const PLATFORM_ROWS: [[ServerPlatform; 4]; 3] = [
    [
        ServerPlatform::Vanilla,
        ServerPlatform::Paper,
        ServerPlatform::Purpur,
        ServerPlatform::Sugarcane,
    ],
    [
        ServerPlatform::Fabric,
        ServerPlatform::Forge,
        ServerPlatform::NeoForge,
        ServerPlatform::Babric,
    ],
    [
        ServerPlatform::Pumpkin,
        ServerPlatform::Poseidon,
        ServerPlatform::PoseidonV2,
        ServerPlatform::UberBukkit,
    ],
];

/// One line under the platform picker saying what the platform is for, so someone who has never
/// run a server can still pick sensibly.
fn platform_blurb(platform: ServerPlatform) -> &'static str {
    match platform {
        ServerPlatform::Vanilla => t::server::platform::vanilla_desc(),
        ServerPlatform::Pumpkin => t::server::platform::pumpkin_desc(),
        ServerPlatform::Poseidon => t::server::platform::poseidon_desc(),
        ServerPlatform::PoseidonV2 => "Experimental Poseidon 2.0 release candidate for Beta 1.7.3. Requires Java 25.",
        ServerPlatform::UberBukkit => "A CraftBukkit 1060 fork for Beta 1.7.3. Uses Bukkit plugins.",
        ServerPlatform::Babric => t::server::platform::babric_desc(),
        ServerPlatform::Paper => t::server::platform::paper_desc(),
        ServerPlatform::Purpur => t::server::platform::purpur_desc(),
        ServerPlatform::Sugarcane | ServerPlatform::SugarcaneCanvas => t::server::platform::sugarcane_desc(),
        ServerPlatform::Fabric => t::server::platform::fabric_desc(),
        ServerPlatform::Forge => t::server::platform::forge_desc(),
        ServerPlatform::NeoForge => t::server::platform::neoforge_desc(),
    }
}

/// Software tiles and a short description of the current selection.
/// Shared by the create dialog and a server's settings, so both pick a platform the same way.
pub fn platform_picker(
    selected: ServerPlatform,
    locked: bool,
    cx: &App,
    on_select: impl Fn(ServerPlatform, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let theme = cx.theme();
    let on_select = std::rc::Rc::new(on_select);

    let tile = |platform: ServerPlatform| {
        let is_selected = platform == selected || selected.editions().iter().any(|(edition, _)| *edition == platform);
        let icon_color = if is_selected {
            theme.primary
        } else {
            theme.muted_foreground
        };

        div()
            .id(platform.pretty_name())
            .min_w_20()
            .p_2()
            .gap_1()
            .flex()
            .flex_col()
            .items_center()
            .rounded(theme.radius)
            .border_1()
            .border_color(if is_selected { theme.primary } else { theme.border })
            .when(is_selected, |this| this.bg(theme.primary.opacity(0.12)))
            .when(!locked, |this| {
                let on_select = on_select.clone();
                // Clicking software again doesn't take the picked edition back
                let platform = if is_selected { selected } else { platform };
                this.cursor_pointer()
                    .hover(|this| this.bg(theme.secondary_hover))
                    .on_click(move |_, window, cx| on_select(platform, window, cx))
            })
            .when(locked && !is_selected, |this| this.opacity(0.4))
            .child(Icon::new(platform_icon(platform)).size_5().text_color(icon_color))
            .child(div().text_xs().font_medium().child(platform.pretty_name()))
    };

    v_flex()
        .gap_1p5()
        .children(PLATFORM_ROWS.map(|row| h_flex().gap_2().children(row.map(|platform| tile(platform).flex_1()))))
        .children(crate::explained(
            div().text_xs().text_color(theme.muted_foreground).child(platform_blurb(selected)),
            cx,
        ))
}

/// The editions of software that comes in more than one, to pick from before the version, as each has
/// its own. Shared like [`platform_picker`].
pub fn edition_picker(
    selected: ServerPlatform,
    locked: bool,
    cx: &App,
    on_select: impl Fn(ServerPlatform, &mut Window, &mut App) + 'static,
) -> Option<impl IntoElement> {
    let editions = selected.editions();
    if editions.is_empty() {
        return None;
    }
    let theme = cx.theme();
    let on_select = std::rc::Rc::new(on_select);

    let cards = editions.iter().map(|&(platform, name)| {
        let is_selected = platform == selected;
        let description = match platform {
            ServerPlatform::SugarcaneCanvas => t::server::edition::sugarcane_canvas_desc(),
            _ => t::server::edition::sugarcane_paper_desc(),
        };
        v_flex()
            // Not just the platform's name, which the tile above it already goes by
            .id(SharedString::from(format!("edition-{name}")))
            .flex_1()
            .min_w_0()
            .p_3()
            .gap_1()
            .rounded(theme.radius)
            .border_1()
            .border_color(if is_selected { theme.primary } else { theme.border })
            .when(is_selected, |this| this.bg(theme.primary.opacity(0.12)))
            .when(!locked, |this| {
                let on_select = on_select.clone();
                this.cursor_pointer()
                    .hover(|this| this.bg(theme.secondary_hover))
                    .on_click(move |_, window, cx| on_select(platform, window, cx))
            })
            .when(locked && !is_selected, |this| this.opacity(0.4))
            .child(div().text_sm().font_medium().child(name))
            .children(crate::explained(
                div().text_xs().text_color(theme.muted_foreground).child(description),
                cx,
            ))
    });
    Some(crate::labelled(
        t::server::edition::title(),
        h_flex().gap_2().items_stretch().children(cards),
    ))
}

/// What to know about joining a server for `version`, if it is one of the oldest.
pub fn login_note(platform: ServerPlatform, version: Option<&SharedString>) -> Option<SharedString> {
    let version = version.filter(|version| platform.uses_java() && !client_can_log_in(version))?;
    Some(t::server::platform::old_login_note(version).into())
}

#[derive(Clone, PartialEq)]
struct ClientSource {
    id: Option<InstanceID>,
    version: Option<SharedString>,
    loader: Option<Loader>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum VersionsState {
    Loading,
    Loaded,
    Failed,
}

struct CreateServerModalState {
    backend_handle: BackendHandle,
    version_dropdown: Entity<SelectState<VersionList>>,
    name_input_state: Entity<InputState>,
    source_dropdown: Entity<SelectState<NamedDropdown<ClientSource>>>,
    group_input_state: Entity<InputState>,
    existing_groups: Vec<SharedString>,
    platform: ServerPlatform,
    /// The version last picked by hand, which other software keeps to if it has it too.
    picked_version: Option<SharedString>,
    /// Kept for as long as the dialog is open, so flicking between platforms doesn't refetch.
    platform_versions: FxHashMap<ServerPlatform, Arc<[Ustr]>>,
    custom_jar_enabled: bool,
    custom_jar: Option<Arc<Path>>,
    eula_accepted: bool,
    versions_state: VersionsState,
    name_invalid: bool,
    instance_names: Arc<[SharedString]>,
    _pick_jar_task: Task<()>,
    _platform_versions_task: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl CreateServerModalState {
    fn new(
        instances: Entity<InstanceEntries>,
        backend_handle: BackendHandle,
        generate_from: Option<InstanceID>,
        preselected_group: Option<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let instance_names: Arc<[SharedString]> = instances
            .read(cx)
            .entries
            .values()
            .filter_map(|entry| {
                let entry = entry.read(cx);
                entry.configuration.server.is_some().then(|| entry.name.clone())
            })
            .collect();

        // Only client instances that actually have mods are worth generating a server from
        let mut sources = vec![NamedDropdownItem {
            name: DropdownName::translated(t::server::create::no_source),
            item: ClientSource {
                id: None,
                version: None,
                loader: None,
            },
        }];
        for entry in instances.read(cx).entries.values() {
            let entry = entry.read(cx);
            if entry.configuration.server.is_some()
                || entry.name == schema::quickplay::INSTANCE_NAME
                || matches!(
                    entry.configuration.loader,
                    Loader::Vanilla | Loader::OrnitheFabric | Loader::OrnitheQuilt | Loader::LegacyFabric
                )
            {
                continue;
            }
            sources.push(NamedDropdownItem {
                name: DropdownName::new(format!(
                    "{} ({} {})",
                    entry.name,
                    entry.configuration.loader.pretty_name(),
                    entry.configuration.minecraft_version
                )),
                item: ClientSource {
                    id: Some(entry.id),
                    version: Some(entry.configuration.minecraft_version.as_str().into()),
                    loader: Some(entry.configuration.loader),
                },
            });
        }
        let preselected_row = generate_from
            .and_then(|id| sources.iter().position(|source| source.item.id == Some(id)))
            .unwrap_or(0);

        let source_dropdown = cx.new(|cx| {
            SelectState::new(
                NamedDropdown::new(sources),
                Some(gpui_component::IndexPath::new(preselected_row)),
                window,
                cx,
            )
        });

        let version_dropdown = cx.new(|cx| SelectState::new(VersionList::default(), None, window, cx).searchable(true));

        let name_input_state =
            cx.new(|cx| InputState::new(window, cx).placeholder(t::server::create::name_placeholder()));
        let group_input_state = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(t::server::create::group_placeholder())
                .default_value(preselected_group.unwrap_or_default())
        });

        let existing_groups = instances.read(cx).group_names(schema::game::InstanceKind::DedicatedServer, cx);

        let mut subscriptions = Vec::new();
        subscriptions.push(cx.subscribe(&version_dropdown, |this, _, event: &SelectEvent<VersionList>, cx| {
            let SelectEvent::Confirm(version) = event;
            this.picked_version = version.clone();
            cx.notify();
        }));
        {
            let instance_names = Arc::clone(&instance_names);
            subscriptions.push(cx.subscribe_in(
                &name_input_state,
                window,
                move |this, input_state, _: &InputEvent, _, cx| {
                    let text = input_state.read(cx).value();
                    this.name_invalid = !text.is_empty()
                        && (!crate::is_valid_instance_name(text.as_str()) || instance_names.contains(&text));
                    cx.notify();
                },
            ));
        }
        subscriptions.push(cx.subscribe_in(
            &source_dropdown,
            window,
            |this, _, event: &SelectEvent<NamedDropdown<ClientSource>>, window, cx| {
                if let SelectEvent::Confirm(Some(source)) = event {
                    this.apply_source(source.clone(), window, cx);
                }
            },
        ));

        let mut this = Self {
            backend_handle,
            version_dropdown,
            name_input_state,
            source_dropdown,
            group_input_state,
            existing_groups,
            platform: ServerPlatform::Paper,
            picked_version: None,
            platform_versions: FxHashMap::default(),
            custom_jar_enabled: false,
            custom_jar: None,
            eula_accepted: false,
            versions_state: VersionsState::Loading,
            name_invalid: false,
            instance_names,
            _pick_jar_task: Task::ready(()),
            _platform_versions_task: Task::ready(()),
            _subscriptions: subscriptions,
        };

        match this.source_dropdown.read(cx).selected_value().cloned() {
            Some(source) if source.id.is_some() => this.apply_source(source, window, cx),
            _ => this.load_versions(window, cx),
        }
        this
    }

    /// A server generated from a client instance has to match it, so picking one locks in its
    /// version and loader.
    fn apply_source(&mut self, source: ClientSource, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(loader) = source.loader {
            let platform = match loader {
                Loader::Fabric => ServerPlatform::Fabric,
                Loader::Forge => ServerPlatform::Forge,
                Loader::NeoForge => ServerPlatform::NeoForge,
                Loader::Paper => ServerPlatform::Paper,
                Loader::Babric => ServerPlatform::Babric,
                Loader::Vanilla | Loader::OrnitheFabric | Loader::OrnitheQuilt | Loader::LegacyFabric => {
                    ServerPlatform::Vanilla
                },
            };
            self.platform = platform;
        }
        self.load_versions(window, cx);
    }

    fn generate_from(&self, cx: &App) -> Option<InstanceID> {
        self.source_dropdown.read(cx).selected_value().and_then(|source| source.id)
    }

    fn select_platform(&mut self, platform: ServerPlatform, window: &mut Window, cx: &mut Context<Self>) {
        if self.platform != platform {
            self.platform = platform;
            self.load_versions(window, cx);
        }
    }

    /// Fills the version picker with what the picked platform has servers for, asking the backend
    /// the first time each platform is picked.
    fn load_versions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let platform = self.platform;
        if self.platform_versions.contains_key(&platform) {
            self.versions_state = VersionsState::Loaded;
            self.fill_version_dropdown(window, cx);
            return;
        }

        self.versions_state = VersionsState::Loading;
        let (send, recv) = tokio::sync::oneshot::channel();
        self.backend_handle.send(MessageToBackend::GetServerPlatformVersions {
            platform,
            channel: send,
        });
        // Replacing the task drops the answer for a platform that has since been picked away from
        self._platform_versions_task = cx.spawn_in(window, async move |this, cx| {
            let versions = recv.await.ok().flatten();
            _ = this.update_in(cx, |this, window, cx| match versions {
                Some(versions) => {
                    this.platform_versions.insert(platform, versions);
                    this.versions_state = VersionsState::Loaded;
                    this.fill_version_dropdown(window, cx);
                },
                None => {
                    this.versions_state = VersionsState::Failed;
                    cx.notify();
                },
            });
        });
        cx.notify();
    }

    fn fill_version_dropdown(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let versions: Vec<SharedString> = self
            .platform_versions
            .get(&self.platform)
            .map(|versions| versions.iter().map(|version| SharedString::from(version.as_str())).collect())
            .unwrap_or_default();

        // A server generated from an instance has to match its version, or it can't be made
        let to_select = match self.source_version(cx) {
            Some(version) => Some(version).filter(|version| versions.contains(version)),
            None => self
                .picked_version
                .clone()
                .filter(|version| versions.contains(version))
                .or_else(|| versions.first().cloned()),
        };

        self.version_dropdown.update(cx, |dropdown, cx| {
            dropdown.set_items(
                VersionList {
                    versions: versions.clone(),
                    matched_versions: versions,
                },
                window,
                cx,
            );
            match to_select {
                Some(version) => dropdown.set_selected_value(&version, window, cx),
                None => dropdown.set_selected_index(None, window, cx),
            }
        });
        cx.notify();
    }

    /// The version of the instance the server is generated from.
    fn source_version(&self, cx: &App) -> Option<SharedString> {
        self.source_dropdown.read(cx).selected_value().and_then(|source| source.version.clone())
    }

    fn render_platform_picker(&self, locked: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity().downgrade();
        platform_picker(self.platform, locked, cx, move |platform, window, cx| {
            _ = entity.update(cx, |this, cx| this.select_platform(platform, window, cx));
        })
    }

    fn render_edition_picker(&self, locked: bool, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let entity = cx.entity().downgrade();
        edition_picker(self.platform, locked, cx, move |platform, window, cx| {
            _ = entity.update(cx, |this, cx| this.select_platform(platform, window, cx));
        })
    }

    fn pick_custom_jar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(t::server::jar::pick().into()),
        });
        self._pick_jar_task = cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(mut paths))) = receiver.await else {
                return;
            };
            if paths.is_empty() {
                return;
            }
            let path: Arc<Path> = paths.swap_remove(0).into();
            _ = this.update(cx, |this, cx| {
                this.custom_jar = Some(path);
                this.custom_jar_enabled = true;
                cx.notify();
            });
        });
    }

    fn render_custom_jar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let enabled = self.custom_jar_enabled;
        let label: SharedString = match &self.custom_jar {
            Some(path) => path.to_string_lossy().into_owned().into(),
            None => t::server::jar::none().into(),
        };

        v_flex()
            .gap_1p5()
            .child(
                Checkbox::new("custom-jar")
                    .label(t::server::jar::custom())
                    .checked(enabled)
                    .on_click(cx.listener(|this, value: &bool, window, cx| {
                        // Switching it on with nothing picked yet goes straight to picking one
                        if *value && this.custom_jar.is_none() {
                            this.pick_custom_jar(window, cx);
                        } else {
                            this.custom_jar_enabled = *value;
                        }
                        cx.notify();
                    })),
            )
            .when(enabled, |this| {
                this.child(
                    h_flex()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .px_2()
                                .py_1()
                                .rounded(theme.radius)
                                .bg(theme.secondary)
                                .text_xs()
                                .font_family("Roboto Mono")
                                .truncate()
                                .child(label),
                        )
                        .child(
                            Button::new("pick-jar")
                                .small()
                                .outline()
                                .icon(PandoraIcon::FolderOpen)
                                .label(t::server::jar::browse())
                                .on_click(cx.listener(|this, _, window, cx| this.pick_custom_jar(window, cx))),
                        ),
                )
                .children(crate::explained(
                    div().text_xs().text_color(theme.muted_foreground).child(t::server::jar::custom_desc()),
                    cx,
                ))
            })
    }

    fn render(&mut self, dialog: Dialog, window: &mut Window, cx: &mut Context<Self>) -> Dialog {
        let uses_java = self.platform.uses_java();
        let generating = self.generate_from(cx).is_some();
        let theme = cx.theme();

        let version_select = match self.versions_state {
            VersionsState::Loading => Skeleton::new().w_full().min_h_8().max_h_8().rounded_md().into_any_element(),
            VersionsState::Failed => h_flex()
                .gap_2()
                .child(div().flex_1().text_xs().text_color(theme.danger).child(if uses_java {
                    t::server::software::load_error()
                } else {
                    t::server::platform::pumpkin_versions_error()
                }))
                .child(
                    Button::new("retry-versions")
                        .small()
                        .outline()
                        .label(t::server::software::retry())
                        .on_click(cx.listener(|this, _, window, cx| this.load_versions(window, cx))),
                )
                .into_any_element(),
            VersionsState::Loaded if self.version_dropdown.read(cx).selected_value().is_none() => {
                let platform = self.platform.pretty_name();
                let none: SharedString = match self.source_version(cx) {
                    Some(version) => t::server::software::not_for(platform, &version).into(),
                    None if !uses_java => t::server::platform::pumpkin_unavailable().into(),
                    None => t::server::software::none(platform).into(),
                };
                div().text_xs().text_color(theme.muted_foreground).child(none).into_any_element()
            },
            VersionsState::Loaded => Select::new(&self.version_dropdown)
                .w_full()
                .search_placeholder(t::common::search())
                .disabled(generating)
                .into_any_element(),
        };

        let muted = theme.muted_foreground;
        let eula = h_flex()
            .gap_2()
            .p_3()
            .rounded(theme.radius)
            .border_1()
            .border_color(if self.eula_accepted {
                theme.border
            } else {
                theme.warning.opacity(0.6)
            })
            .bg(if self.eula_accepted {
                theme.transparent
            } else {
                theme.warning.opacity(0.06)
            })
            .child(
                Checkbox::new("eula")
                    .checked(self.eula_accepted)
                    .on_click(cx.listener(|this, value, _, cx| {
                        this.eula_accepted = *value;
                        cx.notify();
                    })),
            )
            .child(
                v_flex().text_sm().child(t::server::eula::agree()).child(
                    div()
                        .id("eula-link")
                        .text_xs()
                        .text_color(theme.link)
                        .cursor_pointer()
                        .hover(|this| this.underline())
                        .child(t::server::eula::read())
                        .on_click(|_, _, cx| cx.open_url(EULA_URL)),
                ),
            );

        let content = v_flex()
            .gap_4()
            .child(crate::labelled(t::instance::name(), Input::new(&self.name_input_state)))
            .child(crate::labelled(
                t::server::create::source(),
                v_flex()
                    .gap_1()
                    .child(Select::new(&self.source_dropdown).w_full())
                    .children(crate::explained(
                        div().text_xs().text_color(theme.muted_foreground).child(if generating {
                            t::server::create::source_selected_desc()
                        } else {
                            t::server::create::source_desc()
                        }),
                        cx,
                    )),
            ))
            .child(crate::labelled(t::server::platform::title(), self.render_platform_picker(generating, cx)))
            .children(self.render_edition_picker(generating, cx))
            .child(crate::labelled(
                t::instance::mc_version(),
                v_flex().gap_1().child(version_select).children(
                    login_note(self.platform, self.version_dropdown.read(cx).selected_value())
                        .map(|note| div().text_xs().text_color(muted).child(note)),
                ),
            ))
            .when(uses_java, |this| {
                this.child(crate::labelled(t::server::jar::title(), self.render_custom_jar(cx)))
            })
            .child(crate::labelled(
                t::server::create::group(),
                h_flex().gap_2().child(Input::new(&self.group_input_state).flex_1()).when(
                    !self.existing_groups.is_empty(),
                    |this| {
                        this.child(Button::new("pick_group").icon(PandoraIcon::ChevronDown).small().dropdown_menu({
                            let groups = self.existing_groups.clone();
                            let group_input_state = self.group_input_state.clone();
                            move |mut menu, _, _cx| {
                                for group in groups.iter() {
                                    menu = menu.item(PopupMenuItem::new(group.clone()).on_click({
                                        let group = group.clone();
                                        let group_input_state = group_input_state.clone();
                                        move |_, window, cx| {
                                            group_input_state.update(cx, |state, cx| {
                                                state.set_value(group.clone(), window, cx);
                                            });
                                        }
                                    }));
                                }
                                menu
                            }
                        }))
                    },
                ),
            ))
            .when(uses_java, |this| this.child(eula));

        let can_create = (!uses_java || self.eula_accepted)
            && !self.name_invalid
            && self.versions_state == VersionsState::Loaded
            && self.version_dropdown.read(cx).selected_value().is_some()
            && (!uses_java || !self.custom_jar_enabled || self.custom_jar.is_some());

        dialog
            .title(t::server::create::title())
            .overlay_closable(false)
            .w(px(520.0))
            // The dialog sits a tenth of the way down and is taller than a short window, so it is
            // capped to let its body scroll instead of pushing the buttons off screen
            .max_h(window.viewport_size().height * 0.85)
            .child(content)
            .footer(
                h_flex()
                    .gap_2()
                    .w_full()
                    .child(
                        Button::new("cancel")
                            .flex_1()
                            .label(t::common::cancel())
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("create")
                            .flex_1()
                            .success()
                            .icon(PandoraIcon::Server)
                            .label(t::server::create::action())
                            .disabled(!can_create)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.submit(window, cx);
                            })),
                    ),
            )
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let uses_java = self.platform.uses_java();
        if (uses_java && !self.eula_accepted) || self.name_invalid || self.versions_state != VersionsState::Loaded {
            return;
        }
        let custom_jar = if uses_java && self.custom_jar_enabled {
            match &self.custom_jar {
                Some(jar) => Some(jar.to_path_buf()),
                None => return,
            }
        } else {
            None
        };
        let Some(version) = self.version_dropdown.read(cx).selected_value().cloned() else {
            return;
        };

        let typed_name = self.name_input_state.read(cx).value().trim().to_string();
        let name = if typed_name.is_empty() {
            unique_name(&format!("{} {} Server", self.platform.pretty_name(), version), &self.instance_names)
        } else {
            typed_name
        };

        let group = self.group_input_state.read(cx).value().clone();
        let group = group.trim();
        let group = (!group.is_empty()).then(|| Arc::<str>::from(group));

        let modal_action = ModalAction::default();
        self.backend_handle.send(MessageToBackend::CreateServerInstance {
            name: name.as_str().into(),
            version: version.as_str().into(),
            platform: self.platform,
            eula_accepted: self.eula_accepted,
            group,
            generate_from: self.generate_from(cx),
            custom_jar,
            modal_action: modal_action.clone(),
        });

        window.close_dialog(cx);
        crate::modals::generic::show_notification(window, cx, t::server::create::error().into(), modal_action);
    }
}

fn unique_name(base: &str, existing: &[SharedString]) -> String {
    let sanitized = sanitize_filename::sanitize_with_options(
        base,
        sanitize_filename::Options {
            windows: true,
            ..Default::default()
        },
    );
    if !existing.iter().any(|name| name.as_str() == sanitized) {
        return sanitized;
    }
    for n in 2.. {
        let candidate = format!("{sanitized} ({n})");
        if !existing.iter().any(|name| name.as_str() == candidate) {
            return candidate;
        }
    }
    unreachable!()
}

pub fn open_create_server(
    instances: Entity<InstanceEntries>,
    backend_handle: BackendHandle,
    generate_from: Option<InstanceID>,
    preselected_group: Option<SharedString>,
    window: &mut Window,
    cx: &mut App,
) {
    let state = cx
        .new(|cx| CreateServerModalState::new(instances, backend_handle, generate_from, preselected_group, window, cx));

    window.open_dialog(cx, move |dialog, window, cx| {
        cx.update_entity(&state, |state, cx| state.render(dialog, window, cx))
    });
}
