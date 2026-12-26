use std::{path::Path, sync::Arc};

use bridge::{handle::BackendHandle, instance::InstanceID, message::MessageToBackend, modal_action::ModalAction};
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme, Disableable, Icon, Sizable, StyledExt, WindowExt,
    alert::Alert,
    button::{Button, ButtonVariants},
    checkbox::Checkbox,
    dialog::Dialog,
    h_flex,
    input::{Input, InputEvent, InputState},
    menu::{DropdownMenu, PopupMenuItem},
    select::{Select, SelectState},
    skeleton::Skeleton,
    v_flex,
};
use schema::{
    loader::Loader,
    server::{ServerPlatform, client_can_log_in},
    version_manifest::MinecraftVersionManifest,
};

use crate::{
    component::named_dropdown::{DropdownName, NamedDropdown, NamedDropdownItem},
    entity::{
        instance::InstanceEntries,
        metadata::{AsMetadataResult, FrontendMetadata, FrontendMetadataResult, FrontendMetadataState},
    },
    icon::PandoraIcon,
    interface_config::InterfaceConfig,
    pages::{instances_page::VersionList, servers_page::platform_icon},
};

pub const EULA_URL: &str = "https://aka.ms/MinecraftEULA";

const JAVA_PLATFORM_ROWS: [[ServerPlatform; 3]; 2] = [
    [ServerPlatform::Vanilla, ServerPlatform::Paper, ServerPlatform::Purpur],
    [ServerPlatform::Fabric, ServerPlatform::Forge, ServerPlatform::NeoForge],
];

/// The ones that go below the usual choices: a version of the game most people aren't after, and a
/// server that isn't Minecraft's own underneath.
const OTHER_PLATFORMS: [ServerPlatform; 3] = [
    ServerPlatform::Poseidon,
    ServerPlatform::Babric,
    ServerPlatform::Pumpkin,
];
const BETA_BUKKIT: [ServerPlatform; 2] = [ServerPlatform::PoseidonV2, ServerPlatform::UberBukkit];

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
        let is_selected = platform == selected;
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
        .children(JAVA_PLATFORM_ROWS.map(|row| h_flex().gap_2().children(row.map(|platform| tile(platform).flex_1()))))
        .child(h_flex().gap_2().children(OTHER_PLATFORMS.map(|platform| tile(platform).flex_1())))
        .child(h_flex().gap_2().children(BETA_BUKKIT.map(|platform| tile(platform).flex_1())))
        .child(div().text_xs().text_color(theme.muted_foreground).child(platform_blurb(selected)))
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

struct CreateServerModalState {
    metadata: Entity<FrontendMetadata>,
    versions: Entity<FrontendMetadataState>,
    backend_handle: BackendHandle,
    version_dropdown: Entity<SelectState<VersionList>>,
    name_input_state: Entity<InputState>,
    source_dropdown: Entity<SelectState<NamedDropdown<ClientSource>>>,
    group_input_state: Entity<InputState>,
    existing_groups: Vec<SharedString>,
    platform: ServerPlatform,
    /// The version that was picked before a Beta-only platform, to go back to.
    version_before_beta: Option<SharedString>,
    custom_jar_enabled: bool,
    custom_jar: Option<Arc<Path>>,
    eula_accepted: bool,
    loaded_versions: bool,
    error_loading_versions: Option<SharedString>,
    name_invalid: bool,
    instance_names: Arc<[SharedString]>,
    _pick_jar_task: Task<()>,
    _native_versions_task: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl CreateServerModalState {
    fn new(
        metadata: Entity<FrontendMetadata>,
        instances: Entity<InstanceEntries>,
        backend_handle: BackendHandle,
        generate_from: Option<InstanceID>,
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
        let group_input_state =
            cx.new(|cx| InputState::new(window, cx).placeholder(t::server::create::group_placeholder()));

        let existing_groups = instances
            .read(cx)
            .entries
            .values()
            .filter_map(|entry| entry.read(cx).configuration.group.clone())
            .collect::<rustc_hash::FxHashSet<_>>();
        let mut existing_groups = existing_groups.into_iter().map(SharedString::from).collect::<Vec<_>>();
        let server_ordering = &InterfaceConfig::get(cx).server_group_order;
        let instance_ordering = &InterfaceConfig::get(cx).instance_group_order;
        existing_groups.sort_by_cached_key(|group_name| {
            server_ordering
                .iter()
                .position(|ordering_name| &**ordering_name == group_name.as_str())
                .or_else(|| instance_ordering.iter().position(|ordering_name| &**ordering_name == group_name.as_str()))
                .map(|v| v + 1)
                .unwrap_or(0)
        });

        let versions =
            FrontendMetadata::request(&metadata, bridge::meta::MetadataRequest::MinecraftVersionManifest, cx);

        let mut subscriptions = Vec::new();
        subscriptions.push(cx.observe_in(&versions, window, |this, _, window, cx| {
            this.reload_version_dropdown(window, cx);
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
            |this, _, event: &gpui_component::select::SelectEvent<NamedDropdown<ClientSource>>, window, cx| {
                if let gpui_component::select::SelectEvent::Confirm(Some(source)) = event {
                    this.apply_source(source.clone(), window, cx);
                }
            },
        ));

        let mut this = Self {
            metadata,
            versions,
            backend_handle,
            version_dropdown,
            name_input_state,
            source_dropdown,
            group_input_state,
            existing_groups,
            platform: ServerPlatform::Paper,
            version_before_beta: None,
            custom_jar_enabled: false,
            custom_jar: None,
            eula_accepted: false,
            loaded_versions: false,
            error_loading_versions: None,
            name_invalid: false,
            instance_names,
            _pick_jar_task: Task::ready(()),
            _native_versions_task: Task::ready(()),
            _subscriptions: subscriptions,
        };

        this.reload_version_dropdown(window, cx);
        if let Some(source) = this.source_dropdown.read(cx).selected_value().cloned() {
            this.apply_source(source, window, cx);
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
            self.select_platform(platform, window, cx);
        }
        if let Some(version) = source.version {
            self.version_dropdown.update(cx, |dropdown, cx| {
                dropdown.set_selected_value(&version, window, cx);
            });
        }
        cx.notify();
    }

    fn generate_from(&self, cx: &App) -> Option<InstanceID> {
        self.source_dropdown.read(cx).selected_value().and_then(|source| source.id)
    }

    fn reload_version_dropdown(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.platform.uses_java() {
            return;
        }
        let result: FrontendMetadataResult<MinecraftVersionManifest> = self.versions.read(cx).result();
        let (versions, latest) = match result {
            FrontendMetadataResult::Loading => {
                self.loaded_versions = false;
                self.error_loading_versions = None;
                (Vec::new(), None)
            },
            FrontendMetadataResult::Error(error, _) => {
                self.loaded_versions = false;
                self.error_loading_versions = Some(error);
                (Vec::new(), None)
            },
            FrontendMetadataResult::Loaded(manifest) => {
                self.loaded_versions = true;
                self.error_loading_versions = None;
                // Snapshots rarely have server builds outside vanilla, so they stay out of the list
                let platform = self.platform;
                let versions: Vec<SharedString> = manifest
                    .versions
                    .iter()
                    .filter(|version| platform.offers_version(&version.id, version.r#type))
                    .map(|version| SharedString::from(version.id.as_str()))
                    .collect();
                (versions, Some(SharedString::from(manifest.latest.release.as_str())))
            },
        };

        // A server generated from an instance has to match its version, which wins over whatever
        // was picked before, even if the source was chosen before this list finished loading
        let source_version = self.source_dropdown.read(cx).selected_value().and_then(|source| source.version.clone());
        let version_before_beta = if self.platform.beta_only() || versions.is_empty() {
            None
        } else {
            self.version_before_beta.take()
        };

        self.version_dropdown.update(cx, |dropdown, cx| {
            let previous = version_before_beta.or(dropdown.selected_value().cloned());
            let to_select = source_version
                .filter(|version| versions.contains(version))
                .or(previous.filter(|previous| versions.contains(previous)))
                .or_else(|| latest.filter(|latest| versions.contains(latest)))
                .or_else(|| versions.first().cloned());

            dropdown.set_items(
                VersionList {
                    versions: versions.clone(),
                    matched_versions: versions,
                },
                window,
                cx,
            );
            if let Some(to_select) = to_select {
                dropdown.set_selected_value(&to_select, window, cx);
            }
        });
        cx.notify();
    }

    fn select_platform(&mut self, platform: ServerPlatform, window: &mut Window, cx: &mut Context<Self>) {
        let changed = self.platform != platform;
        if changed && platform.beta_only() && !self.platform.beta_only() {
            self.version_before_beta = self.version_dropdown.read(cx).selected_value().cloned();
        } else if changed && self.platform.beta_only() {
            self.version_dropdown
                .update(cx, |dropdown, cx| dropdown.set_selected_index(None, window, cx));
        }
        self.platform = platform;
        if !platform.uses_java() {
            self.load_pumpkin_versions(window, cx);
        } else if changed {
            self._native_versions_task = Task::ready(());
            self.reload_version_dropdown(window, cx);
        }
        cx.notify();
    }

    fn load_pumpkin_versions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.loaded_versions = false;
        self.error_loading_versions = None;
        let (send, recv) = tokio::sync::oneshot::channel();
        self.backend_handle.send(MessageToBackend::GetServerPlatformVersions {
            platform: ServerPlatform::Pumpkin,
            channel: send,
        });
        self._native_versions_task = cx.spawn_in(window, async move |this, cx| {
            let versions = recv.await.ok().flatten();
            _ = this.update_in(cx, |this, window, cx| {
                if this.platform != ServerPlatform::Pumpkin {
                    return;
                }
                if let Some(versions) = versions {
                    let versions: Vec<SharedString> = versions.iter().map(|version| version.as_str().into()).collect();
                    let first = versions.first().cloned();
                    this.version_dropdown.update(cx, |select, cx| {
                        select.set_items(
                            VersionList {
                                versions: versions.clone(),
                                matched_versions: versions,
                            },
                            window,
                            cx,
                        );
                        if let Some(first) = first {
                            select.set_selected_value(&first, window, cx);
                        } else {
                            select.set_selected_index(None, window, cx);
                        }
                    });
                    this.loaded_versions = true;
                } else {
                    this.error_loading_versions = Some(t::server::platform::pumpkin_versions_error().into());
                }
                cx.notify();
            });
        });
    }

    fn render_platform_picker(&self, locked: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity().downgrade();
        platform_picker(self.platform, locked, cx, move |platform, window, cx| {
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
                .child(div().text_xs().text_color(theme.muted_foreground).child(t::server::jar::custom_desc()))
            })
    }

    fn render(&mut self, dialog: Dialog, window: &mut Window, cx: &mut Context<Self>) -> Dialog {
        let uses_java = self.platform.uses_java();
        if uses_java && let Some(error) = self.error_loading_versions.clone() {
            let metadata = self.metadata.clone();
            return dialog
                .title(t::server::create::title())
                .child(
                    v_flex()
                        .gap_3()
                        .child(
                            Alert::new("error", error)
                                .icon(PandoraIcon::CircleX)
                                .title(t::instance::versions_loading::error()),
                        )
                        .child(
                            Button::new("reload-versions")
                                .primary()
                                .label(t::instance::versions_loading::reload())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.error_loading_versions = None;
                                    FrontendMetadata::force_reload(
                                        &metadata,
                                        bridge::meta::MetadataRequest::MinecraftVersionManifest,
                                        cx,
                                    );
                                })),
                        ),
                )
                .footer(Button::new("ok").label(t::common::ok()).on_click(|_, window, cx| window.close_dialog(cx)));
        }

        let generating = self.generate_from(cx).is_some();
        let theme = cx.theme();

        let version_select = if !uses_java && let Some(error) = self.error_loading_versions.clone() {
            h_flex()
                .gap_2()
                .child(div().flex_1().text_xs().child(error))
                .child(
                    Button::new("retry-pumpkin-versions")
                        .small()
                        .label(t::instance::versions_loading::reload())
                        .on_click(cx.listener(|this, _, window, cx| this.load_pumpkin_versions(window, cx))),
                )
                .into_any_element()
        } else if !uses_java && self.loaded_versions && self.version_dropdown.read(cx).selected_value().is_none() {
            div().text_xs().child(t::server::platform::pumpkin_unavailable()).into_any_element()
        } else if self.loaded_versions {
            Select::new(&self.version_dropdown)
                .w_full()
                .search_placeholder(t::common::search())
                .disabled(generating)
                .into_any_element()
        } else {
            Skeleton::new().w_full().min_h_8().max_h_8().rounded_md().into_any_element()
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
                v_flex().gap_1().child(Select::new(&self.source_dropdown).w_full()).child(
                    div().text_xs().text_color(theme.muted_foreground).child(if generating {
                        t::server::create::source_selected_desc()
                    } else {
                        t::server::create::source_desc()
                    }),
                ),
            ))
            .child(crate::labelled(t::server::platform::title(), self.render_platform_picker(generating, cx)))
            .when(uses_java, |this| {
                this.child(crate::labelled(t::server::jar::title(), self.render_custom_jar(cx)))
            })
            .child(crate::labelled(
                t::instance::mc_version(),
                v_flex().gap_1().child(version_select).children(
                    login_note(self.platform, self.version_dropdown.read(cx).selected_value())
                        .map(|note| div().text_xs().text_color(muted).child(note)),
                ),
            ))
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
            && self.loaded_versions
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
        if (uses_java && !self.eula_accepted) || self.name_invalid || !self.loaded_versions {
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
    metadata: Entity<FrontendMetadata>,
    instances: Entity<InstanceEntries>,
    backend_handle: BackendHandle,
    generate_from: Option<InstanceID>,
    window: &mut Window,
    cx: &mut App,
) {
    let state =
        cx.new(|cx| CreateServerModalState::new(metadata, instances, backend_handle, generate_from, window, cx));

    window.open_dialog(cx, move |dialog, window, cx| {
        cx.update_entity(&state, |state, cx| state.render(dialog, window, cx))
    });
}
