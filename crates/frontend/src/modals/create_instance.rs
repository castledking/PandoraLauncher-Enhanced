use std::sync::Arc;

use bridge::{
    handle::BackendHandle,
    install::{ContentDownload, ContentInstall, ContentInstallFile, ContentInstallPath, InstallTarget},
    message::{EmbeddedOrRaw, MessageToBackend},
};
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme, Icon, Selectable, Sizable, WindowExt,
    alert::Alert,
    button::{Button, ButtonGroup, ButtonVariants},
    checkbox::Checkbox,
    dialog::Dialog,
    h_flex,
    input::{Input, InputEvent, InputState},
    menu::{DropdownMenu, PopupMenuItem},
    scroll::ScrollableElement,
    select::{SearchableVec, Select, SelectState},
    skeleton::Skeleton,
    tab::{Tab, TabBar},
    v_flex,
};
use schema::{
    content::{ContentInstallReason, ContentSource},
    fabric_loader_manifest::FabricLoaderManifest,
    fabric_meta::RecommendedMod,
    loader::Loader,
    version_manifest::{MinecraftVersionManifest, MinecraftVersionType},
};

use crate::{
    entity::{
        instance::InstanceEntries,
        metadata::{
            AsMetadataResult, FrontendMetadata, FrontendMetadataResult, FrontendMetadataState, legacy_loader_versions,
            loaders_for_version,
        },
    },
    icon::PandoraIcon,
    interface_config::InterfaceConfig,
    pages::instances_page::VersionList,
    png_render_cache,
};

struct CreateInstanceModalState {
    metadata: Entity<FrontendMetadata>,
    versions: Entity<FrontendMetadataState>,
    backend_handle: BackendHandle,
    minecraft_version_dropdown: Entity<SelectState<VersionList>>,
    name_input_state: Entity<InputState>,
    selected_loader: Loader,
    loader_version: Option<Entity<SelectState<SearchableVec<&'static str>>>>,
    loader_manifest: Option<Subscription>,
    /// The loaders the selected version has.
    loaders: Vec<Loader>,
    /// Whether to also install the mod most others for the loader build on.
    with_loader_api: bool,
    loaded_versions: bool,
    error_loading_versions: Option<SharedString>,
    name_invalid: bool,
    instance_names: Arc<[SharedString]>,
    instances: Entity<InstanceEntries>,
    original_fallback_name: SharedString,
    unique_fallback_name: SharedString,
    icon: Option<EmbeddedOrRaw>,
    group_input_state: Entity<InputState>,
    existing_groups: Vec<SharedString>,
    /// Whether the dialog shows the importer instead of the form for a new instance.
    importing: bool,
    import: Option<Entity<crate::pages::import::ImportPage>>,
    _versions_updated_subscription: Subscription,
    _name_input_subscription: Subscription,
    _version_selected_subscription: Subscription,
    _loader_versions_subscriptions: Vec<Subscription>,
}

impl CreateInstanceModalState {
    pub fn new(
        metadata: Entity<FrontendMetadata>,
        instances: Entity<InstanceEntries>,
        backend_handle: BackendHandle,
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
                entry.configuration.server.is_none().then(|| entry.name.clone())
            })
            .collect();

        let existing_groups = {
            let mut seen = rustc_hash::FxHashSet::default();
            let mut groups = Vec::new();
            for (_, entry) in instances.read(cx).entries.iter() {
                if let Some(group) = entry.read(cx).configuration.group.clone()
                    && seen.insert(group.clone())
                {
                    groups.push(SharedString::from(group));
                }
            }
            let ordering = &InterfaceConfig::get(cx).instance_group_order;
            groups.sort_by_cached_key(|group| {
                ordering.iter().position(|name| &**name == group.as_str()).map(|v| v + 1).unwrap_or(0)
            });
            groups
        };

        let group_input_state = cx.new(|cx| {
            let mut state = InputState::new(window, cx).placeholder(t::server::create::group_placeholder());
            if let Some(preselected_group) = &preselected_group {
                state.set_value(preselected_group.clone(), window, cx);
            }
            state
        });

        let minecraft_version_dropdown =
            cx.new(|cx| SelectState::new(VersionList::default(), None, window, cx).searchable(true));

        let _version_selected_subscription =
            cx.observe_in(&minecraft_version_dropdown, window, |this, _, window, cx| {
                this.update_fallback_name(window, cx);
                this.update_loaders(cx);
            });
        let _loader_versions_subscriptions = legacy_loader_versions(&metadata, cx)
            .iter()
            .map(|versions| cx.observe(versions, |this, _, cx| this.update_loaders(cx)))
            .collect();

        let name_input_state = cx.new(|cx| InputState::new(window, cx).placeholder(t::instance::unnamed()));

        let _name_input_subscription = {
            let instance_names = Arc::clone(&instance_names);
            cx.subscribe_in(&name_input_state, window, move |this, input_state, _: &InputEvent, _, cx| {
                let text = input_state.read(cx).value();

                if !text.as_str().is_empty() {
                    if !crate::is_valid_instance_name(text.as_str()) {
                        this.name_invalid = true;
                        return;
                    }
                }

                this.name_invalid = instance_names.contains(&text);
            })
        };

        let versions =
            FrontendMetadata::request(&metadata, bridge::meta::MetadataRequest::MinecraftVersionManifest, cx);

        let _versions_updated_subscription = cx.observe_in(&versions, window, move |this, _, window, cx| {
            this.reload_version_dropdown(window, cx);
        });

        let mut this = Self {
            metadata,
            versions,
            backend_handle,
            minecraft_version_dropdown,
            name_input_state,
            selected_loader: Loader::Vanilla,
            loader_version: None,
            loader_manifest: None,
            loaders: vec![Loader::Vanilla],
            with_loader_api: false,
            loaded_versions: false,
            error_loading_versions: None,
            name_invalid: false,
            instance_names,
            instances: instances.clone(),
            original_fallback_name: Default::default(),
            unique_fallback_name: Default::default(),
            icon: None,
            group_input_state,
            existing_groups,
            importing: false,
            import: None,
            _versions_updated_subscription,
            _name_input_subscription,
            _version_selected_subscription,
            _loader_versions_subscriptions,
        };

        this.reload_version_dropdown(window, cx);

        this
    }

    fn update_loaders(&mut self, cx: &mut Context<Self>) {
        let Some(version) = self.minecraft_version_dropdown.read(cx).selected_value().cloned() else {
            return;
        };
        let loaders = loaders_for_version(&self.metadata, &version, cx);
        if loaders != self.loaders {
            self.loaders = loaders;
            if !self.loaders.contains(&self.selected_loader) {
                self.selected_loader = Loader::Vanilla;
                self.loader_manifest = None;
                self.loader_version = None;
            }
            cx.notify();
        }
    }

    fn select_loader(&mut self, loader: Loader, window: &mut Window, cx: &mut Context<Self>) {
        if loader == self.selected_loader {
            return;
        }
        self.selected_loader = loader;
        self.loader_version = None;
        self.loader_manifest = None;
        if loader.is_legacy_fabric_family() {
            let manifest = FrontendMetadata::request(
                &self.metadata,
                bridge::meta::MetadataRequest::FabricLoaderManifest(loader),
                cx,
            );
            self.loader_manifest = Some(cx.observe_in(&manifest, window, |this, manifest, window, cx| {
                this.populate_versions(&manifest, window, cx);
            }));
            self.populate_versions(&manifest, window, cx);
        }
        cx.notify();
    }

    fn populate_versions(
        &mut self,
        request: &Entity<FrontendMetadataState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let result: FrontendMetadataResult<FabricLoaderManifest> = request.read(cx).result();
        if let FrontendMetadataResult::Loaded(manifest) = result {
            let latest = t::common::latest();
            let versions: Vec<_> =
                std::iter::once(latest).chain(manifest.0.iter().map(|v| v.version.as_str())).collect();
            self.loader_version = Some(cx.new(|cx| {
                let mut select = SelectState::new(SearchableVec::new(versions), None, window, cx).searchable(true);
                select.set_selected_value(&latest, window, cx);
                select
            }));
            cx.notify();
        }
    }

    /// The mod to offer along with the selected loader.
    fn loader_api(&self) -> Option<RecommendedMod> {
        self.selected_loader.fabric_meta().and_then(|meta| meta.api)
    }

    pub fn update_fallback_name(&mut self, window: &mut Window, cx: &mut App) {
        let selected = self
            .minecraft_version_dropdown
            .read(cx)
            .selected_value()
            .cloned()
            .unwrap_or(t::instance::unnamed().into());

        if self.original_fallback_name != selected {
            self.original_fallback_name = selected.clone();

            if self.instance_names.contains(&selected) {
                for i in 1..10 {
                    let new_name = SharedString::from(format!("{}-{}", selected, i));
                    if !self.instance_names.contains(&new_name) {
                        self.unique_fallback_name = new_name.clone();
                        cx.update_entity(&self.name_input_state, |input_state, cx| {
                            input_state.set_placeholder(new_name, window, cx);
                        });
                        return;
                    }
                }
            }

            self.unique_fallback_name = selected.clone();
            cx.update_entity(&self.name_input_state, |input_state, cx| {
                input_state.set_placeholder(selected, window, cx);
            });
        }
    }

    pub fn reload_version_dropdown(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.update_entity(&self.minecraft_version_dropdown, |dropdown, cx| {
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

                    let show_snapshots = InterfaceConfig::get(cx).show_snapshots_in_create_instance;
                    let versions: Vec<SharedString> = if show_snapshots {
                        manifest.versions.iter().map(|v| SharedString::from(v.id.as_str())).collect()
                    } else {
                        manifest
                            .versions
                            .iter()
                            .filter(|v| !matches!(v.r#type, MinecraftVersionType::Snapshot))
                            .map(|v| SharedString::from(v.id.as_str()))
                            .collect()
                    };

                    (versions, Some(SharedString::from(manifest.latest.release.as_str())))
                },
            };

            let mut to_select = None;

            if let Some(last_selected) = dropdown.selected_value().cloned()
                && versions.contains(&last_selected)
            {
                to_select = Some(last_selected);
            }

            if to_select.is_none()
                && let Some(latest) = latest
                && versions.contains(&latest)
            {
                to_select = Some(latest);
            }

            if to_select.is_none() {
                to_select = versions.first().cloned();
            }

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

            cx.notify();
        });

        if self.loaded_versions {
            self.update_fallback_name(window, cx);
            self.update_loaders(cx);
        }
    }

    /// New or Import, at the top of the dialog. Importing used to be a separate page in the sidebar,
    /// which was the last place anyone looked for it.
    fn render_mode_tabs(&self, cx: &mut Context<Self>) -> impl IntoElement {
        TabBar::new("create-instance-mode")
            .underline()
            .selected_index(usize::from(self.importing))
            .on_click(cx.listener(|this, selected: &usize, _, cx| {
                this.importing = *selected == 1;
                cx.notify();
            }))
            .child(Tab::new().label(t::instance::create::new()))
            .child(Tab::new().label(t::import::label()))
    }

    fn render_import(&mut self, modal: Dialog, cx: &mut Context<Self>) -> Dialog {
        let backend_handle = self.backend_handle.clone();
        let instances = self.instances.clone();
        let import = self
            .import
            .get_or_insert_with(|| cx.new(|_| crate::pages::import::ImportPage::in_dialog(backend_handle, instances)))
            .clone();

        modal
            .overlay_closable(false)
            .title(t::instance::create())
            .width(px(640.0))
            .child(
                v_flex()
                    .gap_2()
                    .child(self.render_mode_tabs(cx))
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(t::instance::create::import_hint()),
                    )
                    .child(div().max_h(px(460.0)).overflow_y_scrollbar().child(import)),
            )
            .footer(
                h_flex().w_full().child(
                    Button::new("cancel")
                        .flex_1()
                        .label(t::common::cancel())
                        .on_click(|_, window, cx| window.close_dialog(cx)),
                ),
            )
    }

    pub fn render(&mut self, modal: Dialog, _window: &mut Window, cx: &mut Context<Self>) -> Dialog {
        if self.importing {
            return self.render_import(modal, cx);
        }

        if let Some(error) = self.error_loading_versions.clone() {
            let error_widget = Alert::new("error", format!("{}", error))
                .icon(PandoraIcon::CircleX)
                .title(t::instance::versions_loading::error());

            let metadata = self.metadata.clone();
            let reload_button = Button::new("reload-versions")
                .primary()
                .label(t::instance::versions_loading::reload())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.error_loading_versions = None;
                    FrontendMetadata::force_reload(
                        &metadata,
                        bridge::meta::MetadataRequest::MinecraftVersionManifest,
                        cx,
                    );
                }));

            return modal
                .title(t::instance::create())
                .child(v_flex().gap_3().child(error_widget).child(reload_button))
                .footer(Button::new("ok").label(t::common::ok()).on_click(|_, window, cx| window.close_dialog(cx)));
        }

        let version_dropdown;
        let show_snapshots_button;
        let loader_button_group;

        if !self.loaded_versions {
            version_dropdown = Select::new(&self.minecraft_version_dropdown)
                .w_full()
                .disabled(true)
                .placeholder(t::instance::versions_loading::game_versions())
                .search_placeholder(t::common::search());
            show_snapshots_button = Skeleton::new().w_full().min_h_4().max_h_4().rounded_md().into_any_element();
            loader_button_group = Skeleton::new().w_full().min_h_8().max_h_8().rounded_md().into_any_element();
        } else {
            version_dropdown = Select::new(&self.minecraft_version_dropdown)
                .title_prefix(format!("{}: ", t::instance::mc_version()))
                .search_placeholder(t::common::search());
            show_snapshots_button = Checkbox::new("show_snapshots")
                .checked(InterfaceConfig::get(cx).show_snapshots_in_create_instance)
                .label(t::instance::show_snapshots())
                .on_click(cx.listener(move |this, show, window, cx| {
                    InterfaceConfig::get_mut(cx).show_snapshots_in_create_instance = *show;
                    this.reload_version_dropdown(window, cx);
                }))
                .into_any_element();
            let loaders = self.loaders.clone();
            loader_button_group = self
                .loaders
                .iter()
                .enumerate()
                .fold(ButtonGroup::new("loader").outline().h_full(), |group, (index, loader)| {
                    group.child(
                        Button::new(("loader", index))
                            .label(loader.pretty_name())
                            .selected(self.selected_loader == *loader),
                    )
                })
                .on_click(cx.listener(move |this, selected: &Vec<usize>, window, cx| {
                    if let Some(loader) = selected.first().and_then(|index| loaders.get(*index)) {
                        this.select_loader(*loader, window, cx);
                    }
                }))
                .into_any_element();
        };

        let content = v_flex()
            .gap_3()
            .child(self.render_mode_tabs(cx))
            .child(crate::labelled(
                t::instance::name(),
                Input::new(&self.name_input_state).when(self.name_invalid, |this| this.border_color(cx.theme().danger)),
            ))
            .child(crate::labelled(
                t::instance::version(),
                v_flex().gap_2().child(version_dropdown).child(show_snapshots_button),
            ))
            .child(crate::labelled(
                t::instance::modloader(),
                v_flex()
                    .gap_2()
                    .child(loader_button_group)
                    .when_some(self.loader_version.as_ref(), |this, version| {
                        this.child(Select::new(version).w_full().title_prefix(format!(
                            "{}: ",
                            t::instance::loader_version(self.selected_loader.pretty_name())
                        )))
                    })
                    .when_some(self.loader_api(), |this, api| {
                        this.child(
                            Checkbox::new("loader_api")
                                .checked(self.with_loader_api)
                                .label(t::instance::create::loader_api(api.name))
                                .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                    this.with_loader_api = *checked;
                                    cx.notify();
                                })),
                        )
                    }),
            ))
            .child(
                h_flex()
                    .gap_2()
                    .child(Button::new("icon").icon(PandoraIcon::Plus).label(t::instance::select_icon()).on_click({
                        let entity = cx.entity();
                        move |_, window, cx| {
                            let entity = entity.clone();
                            crate::modals::select_icon::open_select_icon(
                                Box::new(move |icon, cx| {
                                    cx.update_entity(&entity, |this, _| {
                                        this.icon = Some(icon);
                                    });
                                }),
                                window,
                                cx,
                            );
                        }
                    }))
                    .when_some(self.icon.clone(), |this, icon| {
                        let icon = match icon {
                            EmbeddedOrRaw::Embedded(path) => {
                                Icon::default().path(path).size_8().min_w_8().min_h_8().into_any_element()
                            },
                            EmbeddedOrRaw::Raw(data) => {
                                let transform = png_render_cache::ImageTransformation::Resize { width: 32, height: 32 };
                                png_render_cache::render_with_transform(data, transform, cx)
                                    .rounded(cx.theme().radius)
                                    .size_8()
                                    .min_w_8()
                                    .min_h_8()
                                    .into_any_element()
                            },
                        };

                        this.child(icon)
                    }),
            )
            .child(h_flex().gap_2().child(Input::new(&self.group_input_state).flex_1()).when(
                !self.existing_groups.is_empty(),
                |this| {
                    this.child(Button::new("pick_group").icon(PandoraIcon::ChevronDown).small().dropdown_menu({
                        let groups = self.existing_groups.clone();
                        let group_input_state = self.group_input_state.clone();
                        move |mut menu, _window, _cx| {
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
            ));

        let name_is_invalid = self.name_invalid;
        modal
            .overlay_closable(false)
            .title(t::instance::create())
            .child(content)
            .when(name_is_invalid, |modal| {
                modal.footer(
                    h_flex()
                        .gap_2()
                        .w_full()
                        .child(
                            Button::new("cancel")
                                .flex_1()
                                .label(t::common::cancel())
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(Button::new("ok").flex_1().opacity(0.5).label(t::common::ok())),
                )
            })
            .when(!name_is_invalid, |modal| {
                modal.footer(
                    h_flex()
                        .gap_2()
                        .w_full()
                        .child(
                            Button::new("cancel")
                                .flex_1()
                                .label(t::common::cancel())
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(Button::new("ok").flex_1().label(t::common::ok()).on_click(cx.listener(
                            move |this, _, window, cx| {
                                if name_is_invalid {
                                    return;
                                }
                                let Some(selected_version) =
                                    this.minecraft_version_dropdown.read(cx).selected_value().cloned()
                                else {
                                    return;
                                };

                                let mut name = this.name_input_state.read(cx).value().clone();
                                if name.is_empty() {
                                    name = this.unique_fallback_name.clone();
                                }

                                let group = this.group_input_state.read(cx).value().clone();
                                let group = group.trim_ascii();
                                let group = (!group.is_empty()).then(|| Arc::<str>::from(group));

                                let loader_version = this
                                    .loader_version
                                    .as_ref()
                                    .and_then(|state| state.read(cx).selected_value().copied())
                                    .filter(|version| *version != t::common::latest())
                                    .map(Into::into);
                                let api = this.loader_api().filter(|_| this.with_loader_api);
                                if api.is_some() || loader_version.is_some() {
                                    let install = ContentInstall {
                                        target: InstallTarget::NewInstance {
                                            loader_version,
                                            name: Some(name.as_str().into()),
                                            icon: this.icon.clone(),
                                            group,
                                        },
                                        loader: this.selected_loader,
                                        minecraft_version: selected_version.as_str().into(),
                                        files: api
                                            .into_iter()
                                            .map(|api| {
                                                let project_id: Arc<str> = api.modrinth_project_id.into();
                                                ContentInstallFile {
                                                    replace_old: None,
                                                    path: ContentInstallPath::automatic(),
                                                    download: ContentDownload::Modrinth {
                                                        project_id: project_id.clone(),
                                                        version_id: None,
                                                        install_dependencies: true,
                                                        only_loaders: None,
                                                    },
                                                    content_source: ContentSource::ModrinthProject { project_id },
                                                    reason: ContentInstallReason::Standalone,
                                                }
                                            })
                                            .collect(),
                                    };
                                    window.close_dialog(cx);
                                    crate::root::start_install(install, &this.backend_handle, window, cx);
                                    return;
                                }

                                this.backend_handle.send(MessageToBackend::CreateInstance {
                                    name: name.as_str().into(),
                                    version: selected_version.as_str().into(),
                                    loader: this.selected_loader,
                                    icon: this.icon.clone(),
                                    group,
                                });
                                window.close_dialog(cx);
                            },
                        ))),
                )
            })
    }
}

pub fn open_create_instance(
    metadata: Entity<FrontendMetadata>,
    instances: Entity<InstanceEntries>,
    backend_handle: BackendHandle,
    preselected_group: Option<SharedString>,
    window: &mut Window,
    cx: &mut App,
) {
    let state =
        cx.new(|cx| CreateInstanceModalState::new(metadata, instances, backend_handle, preselected_group, window, cx));

    window.open_dialog(cx, move |modal, window, cx| {
        cx.update_entity(&state, |state, cx| state.render(modal, window, cx))
    });
}
