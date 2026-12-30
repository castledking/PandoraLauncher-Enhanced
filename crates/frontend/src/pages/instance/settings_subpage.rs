use std::{path::Path, sync::Arc};

use bridge::{
    handle::BackendHandle,
    instance::{InstanceID, InstanceStatus},
    message::{EmbeddedOrRaw, MessageToBackend},
    meta::MetadataRequest,
};
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme as _, Disableable, Icon, IndexPath, Sizable, WindowExt,
    button::{Button, ButtonVariants},
    checkbox::Checkbox,
    h_flex,
    input::{Input, InputEvent, InputState, NumberInput, NumberInputEvent, Textarea, TextareaState},
    notification::{Notification, NotificationType},
    scroll::ScrollableElement,
    select::{SearchableVec, Select, SelectEvent, SelectState},
    skeleton::Skeleton,
    v_flex,
};
use schema::{
    fabric_loader_manifest::FabricLoaderManifest,
    forge::{ForgeMavenManifest, NeoforgeMavenManifest},
    instance::{
        AUTO_LIBRARY_PATH_GLFW, AUTO_LIBRARY_PATH_OPENAL, InstanceJavaRuntimeConfiguration,
        InstanceJvmBinaryConfiguration, InstanceJvmFlagsConfiguration, InstanceLinuxWrapperConfiguration,
        InstanceMemoryConfiguration, InstanceSystemLibrariesConfiguration, InstanceWrapperCommandConfiguration,
        LinuxGraphicsBackend, LwjglLibraryPath, UpdateChannel,
    },
    loader::Loader,
    server::finds_skins_by_name,
    version_manifest::MinecraftVersionManifest,
};
use ustr::Ustr;
use uuid::Uuid;

use crate::{
    component::{
        horizontal_sections::HorizontalSections,
        java_runtime_picker::{self, JavaRuntimeSelect},
        named_dropdown::{DropdownName, NamedDropdown, NamedDropdownItem},
        path_label::PathLabel,
    },
    entity::{
        DataEntities,
        account::{AccountEntries, AccountExt},
        instance::InstanceEntry,
        metadata::{
            AsMetadataResult, FrontendMetadata, FrontendMetadataResult, FrontendMetadataState,
            TypelessFrontendMetadataResult, legacy_loader_versions, loaders_for_version,
        },
    },
    icon::PandoraIcon,
    interface_config::InterfaceConfig,
    pages::instances_page::VersionList,
    png_render_cache,
};

#[derive(PartialEq, Eq)]
enum NewNameChangeState {
    NoChange,
    InvalidName,
    Pending,
}

/// A command of the instance's own to run before or after the game.
struct HookInput {
    enabled: bool,
    command: Entity<TextareaState>,
}

impl HookInput {
    fn new(
        saved: InstanceWrapperCommandConfiguration,
        window: &mut Window,
        cx: &mut Context<InstanceSettingsSubpage>,
    ) -> Self {
        let command = cx.new(|cx| TextareaState::new(window, cx).auto_grow(1, 8).default_value(saved.flags));
        cx.subscribe(&command, |page, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                page.send_launch_hooks(cx);
            }
        })
        .detach();
        Self {
            enabled: saved.enabled,
            command,
        }
    }

    fn configuration(&self, cx: &App) -> InstanceWrapperCommandConfiguration {
        InstanceWrapperCommandConfiguration {
            enabled: self.enabled,
            flags: self.command.read(cx).value().into(),
        }
    }
}

pub struct InstanceSettingsSubpage {
    data: DataEntities,
    instance: Entity<InstanceEntry>,
    instance_id: InstanceID,
    new_name_input_state: Entity<InputState>,
    version_state: TypelessFrontendMetadataResult,
    version_select_state: Entity<SelectState<VersionList>>,
    account_items: Entity<SelectState<NamedDropdown<Uuid>>>,
    loader: Loader,
    loader_select_state: Entity<SelectState<Vec<&'static str>>>,
    /// The Minecraft version the loaders to pick from are listed for.
    loaders_for: Ustr,
    loader_versions_state: TypelessFrontendMetadataResult,
    loader_version_select_state: Entity<SelectState<SearchableVec<&'static str>>>,
    loader_version_latest_string: &'static str,
    update_channel_select_state: Entity<SelectState<NamedDropdown<UpdateChannel>>>,
    disable_file_syncing: bool,
    sandbox_available: bool,
    sandbox: bool,
    sandbox_network_access: bool,
    skip_integrity_checks: bool,
    old_skins: bool,
    jar_mods: bool,

    memory_override_enabled: bool,
    memory_min_input_state: Entity<InputState>,
    memory_max_input_state: Entity<InputState>,
    wrapper_command_enabled: bool,
    wrapper_command_input_state: Entity<TextareaState>,
    pre_launch_hook: HookInput,
    post_exit_hook: HookInput,
    jvm_flags_enabled: bool,
    jvm_flags_input_state: Entity<TextareaState>,
    jvm_binary_enabled: bool,
    jvm_binary_path: Option<PathLabel>,
    java_runtime_enabled: bool,
    java_runtime_select: Entity<JavaRuntimeSelect>,
    _java_runtimes_task: Task<()>,

    instance_root_label: PathLabel,

    override_glfw_enabled: bool,
    override_glfw_path: Option<PathLabel>,
    override_openal_enabled: bool,
    override_openal_path: Option<PathLabel>,

    #[cfg(target_os = "linux")]
    graphics_backend: LinuxGraphicsBackend,
    #[cfg(target_os = "linux")]
    graphics_backend_select_state: Entity<SelectState<NamedDropdown<LinuxGraphicsBackend>>>,
    #[cfg(target_os = "linux")]
    use_mangohud: bool,
    #[cfg(target_os = "linux")]
    use_gamemode: bool,
    #[cfg(target_os = "linux")]
    use_discrete_gpu: bool,
    #[cfg(target_os = "linux")]
    disable_gl_threaded_optimizations: bool,
    #[cfg(target_os = "linux")]
    mangohud_available: bool,
    #[cfg(target_os = "linux")]
    gamemode_available: bool,
    new_name_change_state: NewNameChangeState,
    icon: Option<EmbeddedOrRaw>,
    backend_handle: BackendHandle,
    _observe_minecraft_version_subscription: Option<Subscription>,
    _minecraft_version_retry_task: Task<()>,
    _observe_loader_version_subscription: Option<Subscription>,
    _loader_version_retry_task: Task<()>,
    _select_file_task: Task<()>,
}

impl InstanceSettingsSubpage {
    pub fn new(
        instance: &Entity<InstanceEntry>,
        data: &DataEntities,
        backend_handle: BackendHandle,
        window: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> Self {
        let entry = instance.read(cx);
        let instance_id = entry.id;
        let instance_name = entry.name.clone();
        let loader = entry.configuration.loader;
        let loader_version_latest_string = t::common::latest();
        let preferred_loader_version = entry
            .configuration
            .preferred_loader_version
            .map(|s| s.as_str())
            .unwrap_or(loader_version_latest_string);
        let update_channel = entry.configuration.update_channel;
        let account = entry.configuration.preferred_account;
        let disable_file_syncing = entry.configuration.disable_file_syncing;
        let sandbox = entry.configuration.sandbox;
        let sandbox_network_access = entry.configuration.sandbox_network_access;
        let skip_integrity_checks = entry.configuration.skip_integrity_checks;
        let old_skins = entry.configuration.old_skins;
        let jar_mods = entry.configuration.jar_mods;

        let sandbox_available = if cfg!(target_os = "linux") {
            command::linux_sandbox_available()
        } else {
            true
        };

        let memory = entry.configuration.memory.unwrap_or_default();
        let wrapper_command = entry.configuration.wrapper_command.clone().unwrap_or_default();
        let pre_launch_hook = entry.configuration.pre_launch_hook.clone().unwrap_or_default();
        let post_exit_hook = entry.configuration.post_exit_hook.clone().unwrap_or_default();
        let jvm_flags = entry.configuration.jvm_flags.clone().unwrap_or_default();
        let jvm_binary = entry.configuration.jvm_binary.clone().unwrap_or_default();
        let java_runtime = entry.configuration.java_runtime.clone().unwrap_or_default();
        #[cfg(target_os = "linux")]
        let linux_wrapper = entry.configuration.linux_wrapper.unwrap_or_default();
        let system_libraries = entry.configuration.system_libraries.clone().unwrap_or_default();

        let instance_root_label = PathLabel::new(entry.root_path.clone(), true);

        let icon = if let Some(raw) = entry.icon.clone() {
            Some(EmbeddedOrRaw::Raw(raw))
        } else if let Some(embedded) = entry.configuration.instance_fallback_icon {
            Some(EmbeddedOrRaw::Embedded(embedded.as_str().into()))
        } else {
            None
        };

        let glfw_path = system_libraries.glfw.get_or_auto(&*AUTO_LIBRARY_PATH_GLFW);
        let openal_path = system_libraries.openal.get_or_auto(&*AUTO_LIBRARY_PATH_OPENAL);

        let new_name_input_state = cx.new(|cx| InputState::new(window, cx).default_value(instance_name));
        cx.subscribe(&new_name_input_state, Self::on_new_name_input).detach();

        let version_select_state =
            cx.new(|cx| SelectState::new(VersionList::default(), None, window, cx).searchable(true));
        cx.subscribe(&version_select_state, Self::on_minecraft_version_selected).detach();

        let hide_usernames = InterfaceConfig::get(cx).hide_usernames;

        let account_items = cx.new(|cx| {
            let accounts = &data.accounts.read(cx).accounts;
            let mut account_items = Vec::with_capacity(accounts.len());
            let mut selected = None;
            for (index, loop_account) in accounts.iter().enumerate() {
                account_items.push(NamedDropdownItem {
                    name: DropdownName::new(loop_account.username(hide_usernames)),
                    item: loop_account.uuid,
                });
                if let Some(preferred_account) = account
                    && loop_account.uuid == preferred_account
                {
                    selected = Some(IndexPath::new(index));
                }
            }

            SelectState::new(NamedDropdown::new(account_items), selected, window, cx).searchable(true)
        });
        cx.observe_in(&data.accounts, window, |page, accounts, window, cx| {
            page.update_account_list(accounts, window, cx);
        })
        .detach();
        cx.subscribe(&account_items, Self::on_account_selected).detach();

        let loader_select_state = cx.new(|cx| {
            let mut state = SelectState::new(vec![loader.pretty_name()], None, window, cx);
            state.set_selected_value(&loader.pretty_name(), window, cx);
            state
        });
        for versions in legacy_loader_versions(&data.metadata, cx) {
            cx.observe_in(&versions, window, |page, _, window, cx| page.update_loaders(window, cx))
                .detach();
        }
        cx.subscribe_in(&loader_select_state, window, Self::on_loader_selected).detach();

        cx.observe_in(instance, window, |page, instance, window, cx| {
            let entry = instance.read(cx);
            page.instance_root_label = PathLabel::new(entry.root_path.clone(), true);
            page.icon = if let Some(raw) = entry.icon.clone() {
                Some(EmbeddedOrRaw::Raw(raw))
            } else if let Some(embedded) = entry.configuration.instance_fallback_icon {
                Some(EmbeddedOrRaw::Embedded(embedded.as_str().into()))
            } else {
                None
            };
            if page.loader_version_select_state.read(cx).selected_index(cx).is_none() {
                let version = entry
                    .configuration
                    .preferred_loader_version
                    .map(|s| s.as_str())
                    .unwrap_or(loader_version_latest_string);
                page.loader_version_select_state.update(cx, |select_state, cx| {
                    select_state.set_selected_value(&version, window, cx);
                });
            }
            if page.instance.read(cx).configuration.minecraft_version != page.loaders_for {
                page.update_loaders(window, cx);
            }
        })
        .detach();

        let loader_version_select_state = cx.new(|cx| {
            let mut select_state = SelectState::new(SearchableVec::new(vec![]), None, window, cx).searchable(true);
            select_state.set_selected_value(&preferred_loader_version, window, cx);
            select_state
        });
        cx.subscribe(&loader_version_select_state, Self::on_loader_version_selected).detach();

        let update_channel_items = vec![
            NamedDropdownItem {
                name: DropdownName::translated(t::instance::update_channel::release),
                item: UpdateChannel::Release,
            },
            NamedDropdownItem {
                name: DropdownName::translated(t::instance::update_channel::beta),
                item: UpdateChannel::Beta,
            },
            NamedDropdownItem {
                name: DropdownName::translated(t::instance::update_channel::alpha),
                item: UpdateChannel::Alpha,
            },
        ];
        let update_channel_select_state =
            NamedDropdown::create_and_select(update_channel_items, update_channel, window, cx);
        cx.subscribe(&update_channel_select_state, Self::on_update_channel_selected).detach();

        #[cfg(target_os = "linux")]
        let graphics_backend_select_state = {
            let items = vec![
                NamedDropdownItem {
                    name: DropdownName::translated(t::instance::linux::graphics_backend_automatic),
                    item: LinuxGraphicsBackend::Automatic,
                },
                NamedDropdownItem {
                    name: DropdownName::translated(t::instance::linux::graphics_backend_x11),
                    item: LinuxGraphicsBackend::X11,
                },
                NamedDropdownItem {
                    name: DropdownName::translated(t::instance::linux::graphics_backend_native_wayland),
                    item: LinuxGraphicsBackend::NativeWayland,
                },
            ];
            let state = NamedDropdown::create_and_select(items, linux_wrapper.graphics_backend, window, cx);
            cx.subscribe(&state, Self::on_graphics_backend_selected).detach();
            state
        };

        let memory_min_input_state = cx.new(|cx| InputState::new(window, cx).default_value(memory.min.to_string()));
        cx.subscribe_in(&memory_min_input_state, window, Self::on_memory_step).detach();
        cx.subscribe(&memory_min_input_state, Self::on_memory_changed).detach();
        let memory_max_input_state = cx.new(|cx| InputState::new(window, cx).default_value(memory.max.to_string()));
        cx.subscribe_in(&memory_max_input_state, window, Self::on_memory_step).detach();
        cx.subscribe(&memory_max_input_state, Self::on_memory_changed).detach();

        let wrapper_command_input_state =
            cx.new(|cx| TextareaState::new(window, cx).auto_grow(1, 8).default_value(wrapper_command.flags));
        cx.subscribe(&wrapper_command_input_state, Self::on_wrapper_command_changed).detach();

        let pre_launch_hook = HookInput::new(pre_launch_hook, window, cx);
        let post_exit_hook = HookInput::new(post_exit_hook, window, cx);

        let jvm_flags_input_state =
            cx.new(|cx| TextareaState::new(window, cx).auto_grow(1, 8).default_value(jvm_flags.flags));
        cx.subscribe(&jvm_flags_input_state, Self::on_jvm_flags_changed).detach();

        let mut page = Self {
            data: data.clone(),
            instance: instance.clone(),
            instance_id,
            new_name_input_state,
            version_state: TypelessFrontendMetadataResult::Loading,
            version_select_state,
            account_items,
            loader,
            loader_select_state,
            loaders_for: Ustr::default(),
            loader_version_select_state,
            loader_version_latest_string,
            update_channel_select_state,
            disable_file_syncing,
            sandbox_available,
            sandbox,
            sandbox_network_access,
            skip_integrity_checks,
            old_skins,
            jar_mods,
            memory_override_enabled: memory.enabled,
            memory_min_input_state,
            memory_max_input_state,
            wrapper_command_enabled: wrapper_command.enabled,
            wrapper_command_input_state,
            pre_launch_hook,
            post_exit_hook,
            jvm_flags_enabled: jvm_flags.enabled,
            jvm_flags_input_state,
            jvm_binary_enabled: jvm_binary.enabled,
            jvm_binary_path: jvm_binary.path.clone().map(|path| PathLabel::new(path, false)),
            java_runtime_enabled: java_runtime.enabled,
            java_runtime_select: NamedDropdown::create_and_select(
                java_runtime_picker::initial_items(java_runtime.component),
                java_runtime.component,
                window,
                cx,
            ),
            override_glfw_enabled: system_libraries.override_glfw,
            override_glfw_path: glfw_path.map(|path| PathLabel::new(path, false)),
            override_openal_enabled: system_libraries.override_openal,
            override_openal_path: openal_path.map(|path| PathLabel::new(path, false)),
            instance_root_label,
            #[cfg(target_os = "linux")]
            graphics_backend: linux_wrapper.graphics_backend,
            #[cfg(target_os = "linux")]
            graphics_backend_select_state,
            #[cfg(target_os = "linux")]
            use_mangohud: linux_wrapper.use_mangohud,
            #[cfg(target_os = "linux")]
            use_gamemode: linux_wrapper.use_gamemode,
            #[cfg(target_os = "linux")]
            use_discrete_gpu: linux_wrapper.use_discrete_gpu,
            #[cfg(target_os = "linux")]
            disable_gl_threaded_optimizations: linux_wrapper.disable_gl_threaded_optimizations,
            #[cfg(target_os = "linux")]
            mangohud_available: command::is_command_available("mangohud"),
            #[cfg(target_os = "linux")]
            gamemode_available: command::is_command_available("gamemoderun"),
            new_name_change_state: NewNameChangeState::NoChange,
            icon,
            backend_handle,
            loader_versions_state: TypelessFrontendMetadataResult::Loading,
            _observe_minecraft_version_subscription: None,
            _minecraft_version_retry_task: Task::ready(()),
            _observe_loader_version_subscription: None,
            _loader_version_retry_task: Task::ready(()),
            _select_file_task: Task::ready(()),
            _java_runtimes_task: Task::ready(()),
        };
        page.update_minecraft_versions(window, cx);
        page.update_loaders(window, cx);
        page.update_loader_versions(window, cx);
        page.load_java_runtimes(window, cx);
        page
    }
}

impl InstanceSettingsSubpage {
    fn update_minecraft_versions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let minecraft_versions =
            FrontendMetadata::request(&self.data.metadata, MetadataRequest::MinecraftVersionManifest, cx);

        self._observe_minecraft_version_subscription =
            Some(cx.observe_in(&minecraft_versions, window, |page, minecraft_versions, window, cx| {
                page.process_minecraft_version_metadata(minecraft_versions, window, cx);
                cx.notify();
            }));
        self.process_minecraft_version_metadata(minecraft_versions, window, cx);
    }

    fn process_minecraft_version_metadata(
        &mut self,
        minecraft_versions: Entity<FrontendMetadataState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self._minecraft_version_retry_task = Task::ready(());

        let result: FrontendMetadataResult<MinecraftVersionManifest> = minecraft_versions.read(cx).result();
        let versions = match &result {
            FrontendMetadataResult::Loading => Vec::new(),
            FrontendMetadataResult::Error(_, alive) => {
                if let Some(alive) = alive.clone() {
                    self._minecraft_version_retry_task = cx.spawn_in(window, async move |page, cx| {
                        alive.await_notification().await;
                        _ = page.update_in(cx, |page, window, cx| {
                            page.update_minecraft_versions(window, cx);
                            cx.notify();
                        });
                    });
                }
                Vec::new()
            },
            FrontendMetadataResult::Loaded(manifest) => {
                manifest.versions.iter().map(|v| SharedString::from(v.id.as_str())).collect()
            },
        };
        self.version_state = result.as_typeless();

        let current_version = self.instance.read(cx).configuration.minecraft_version;

        self.version_select_state.update(cx, |dropdown, cx| {
            let mut to_select = None;

            if let Some(last_selected) = dropdown.selected_value().cloned()
                && versions.contains(&last_selected)
            {
                to_select = Some(last_selected);
            }

            if to_select.is_none() && versions.contains(&SharedString::new_static(current_version.as_str())) {
                to_select = Some(SharedString::new_static(current_version.as_str()));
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
    }

    /// Offers the loaders the instance's Minecraft version has, and the one it is set to even if that
    /// isn't among them.
    fn update_loaders(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let version = self.instance.read(cx).configuration.minecraft_version;
        let mut loaders = loaders_for_version(&self.data.metadata, &version, cx);
        if !loaders.contains(&self.loader) {
            loaders.push(self.loader);
        }
        let selected = self.loader.pretty_name();
        self.loader_select_state.update(cx, |state, cx| {
            state.set_items(loaders.into_iter().map(Loader::pretty_name).collect(), window, cx);
            state.set_selected_value(&selected, window, cx);
        });
        self.loaders_for = version;
        cx.notify();
    }

    fn update_loader_versions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self._observe_loader_version_subscription = None;
        self.loader_versions_state = TypelessFrontendMetadataResult::Loaded;
        self._loader_version_retry_task = Task::ready(());

        let latest_str = self.loader_version_latest_string;
        let loader_versions = match self.loader {
            Loader::Vanilla | Loader::Paper => {
                vec![""]
            },
            Loader::Fabric | Loader::Babric | Loader::OrnitheFabric | Loader::OrnitheQuilt | Loader::LegacyFabric => {
                self.update_loader_versions_for_loader(
                    MetadataRequest::FabricLoaderManifest(self.loader),
                    move |manifest: &FabricLoaderManifest| {
                        std::iter::once(latest_str).chain(manifest.0.iter().map(|s| s.version.as_str())).collect()
                    },
                    window,
                    cx,
                )
            },
            Loader::Forge => self.update_loader_versions_for_loader(
                MetadataRequest::ForgeMavenManifest,
                move |manifest: &ForgeMavenManifest| {
                    std::iter::once(latest_str).chain(manifest.0.iter().map(|s| s.as_str())).collect()
                },
                window,
                cx,
            ),
            Loader::NeoForge => self.update_loader_versions_for_loader(
                MetadataRequest::NeoforgeMavenManifest,
                move |manifest: &NeoforgeMavenManifest| {
                    std::iter::once(latest_str).chain(manifest.0.iter().map(|s| s.as_str())).collect()
                },
                window,
                cx,
            ),
        };
        let preferred_loader_version = self
            .instance
            .read(cx)
            .configuration
            .preferred_loader_version
            .map(|s| s.as_str())
            .unwrap_or(latest_str);
        self.loader_version_select_state.update(cx, move |select_state, cx| {
            select_state.set_items(SearchableVec::new(loader_versions), window, cx);
            select_state.set_selected_value(&preferred_loader_version, window, cx);
        });
    }

    fn update_loader_versions_for_loader<T>(
        &mut self,
        request: MetadataRequest,
        items_fn: impl Fn(&T) -> Vec<&'static str> + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<&'static str>
    where
        FrontendMetadataState: AsMetadataResult<T>,
    {
        let request = FrontendMetadata::request(&self.data.metadata, request, cx);

        let result: FrontendMetadataResult<T> = request.read(cx).result();
        let items = match &result {
            FrontendMetadataResult::Loading => vec![],
            FrontendMetadataResult::Loaded(manifest) => (items_fn)(&manifest),
            FrontendMetadataResult::Error(_, alive) => {
                if let Some(alive) = alive.clone() {
                    self._loader_version_retry_task = cx.spawn_in(window, async move |page, cx| {
                        alive.await_notification().await;
                        _ = page.update_in(cx, |page, window, cx| {
                            page.update_loader_versions(window, cx);
                            cx.notify();
                        });
                    });
                }
                vec![]
            },
        };
        self.loader_versions_state = result.as_typeless();
        self._observe_loader_version_subscription =
            Some(cx.observe_in(&request, window, move |page, _, window, cx| {
                page.update_loader_versions(window, cx);
            }));
        items
    }

    fn update_account_list(&mut self, accounts: Entity<AccountEntries>, window: &mut Window, cx: &mut Context<Self>) {
        let hide_usernames = InterfaceConfig::get(cx).hide_usernames;

        let list = accounts
            .read(cx)
            .accounts
            .iter()
            .map(|account| NamedDropdownItem {
                name: DropdownName::new(account.username(hide_usernames)),
                item: account.uuid,
            })
            .collect::<Vec<NamedDropdownItem<Uuid>>>();

        self.account_items.update(cx, move |items, cx| {
            items.set_items(NamedDropdown::new(list), window, cx);
        })
    }

    pub fn on_new_name_input(&mut self, state: Entity<InputState>, event: &InputEvent, cx: &mut Context<Self>) {
        if let InputEvent::Change = event {
            let new_name = state.read(cx).value();
            if new_name.is_empty() {
                self.new_name_change_state = NewNameChangeState::NoChange;
                return;
            }

            let instance = self.instance.read(cx);
            if instance.name == new_name {
                self.new_name_change_state = NewNameChangeState::NoChange;
                return;
            }

            if !crate::is_valid_instance_name(new_name.as_str()) {
                self.new_name_change_state = NewNameChangeState::InvalidName;
                return;
            }

            self.new_name_change_state = NewNameChangeState::Pending;
        }
    }

    pub fn on_minecraft_version_selected(
        &mut self,
        _state: Entity<SelectState<VersionList>>,
        event: &SelectEvent<VersionList>,
        _cx: &mut Context<Self>,
    ) {
        let SelectEvent::Confirm(value) = event;

        let Some(value) = value else {
            return;
        };

        self.backend_handle.send(MessageToBackend::SetInstanceMinecraftVersion {
            id: self.instance_id,
            version: value.as_str().into(),
        });
    }

    pub fn on_account_selected(
        &mut self,
        _state: Entity<SelectState<NamedDropdown<Uuid>>>,
        event: &SelectEvent<NamedDropdown<Uuid>>,
        _cx: &mut Context<Self>,
    ) {
        let SelectEvent::Confirm(value) = event;

        self.backend_handle.send(MessageToBackend::SetInstancePreferredAccount {
            id: self.instance_id,
            account: value.clone(),
        });
    }

    pub fn on_update_channel_selected(
        &mut self,
        _state: Entity<SelectState<NamedDropdown<UpdateChannel>>>,
        event: &SelectEvent<NamedDropdown<UpdateChannel>>,
        _cx: &mut Context<Self>,
    ) {
        let SelectEvent::Confirm(value) = event;

        let Some(update_channel) = value else {
            return;
        };

        self.backend_handle.send(MessageToBackend::SetInstanceUpdateChannel {
            id: self.instance_id,
            update_channel: *update_channel,
        });
    }

    #[cfg(target_os = "linux")]
    pub fn on_graphics_backend_selected(
        &mut self,
        _state: Entity<SelectState<NamedDropdown<LinuxGraphicsBackend>>>,
        event: &SelectEvent<NamedDropdown<LinuxGraphicsBackend>>,
        _cx: &mut Context<Self>,
    ) {
        let SelectEvent::Confirm(value) = event;
        let Some(graphics_backend) = value else {
            return;
        };
        if self.graphics_backend == *graphics_backend {
            return;
        }
        self.graphics_backend = *graphics_backend;
        self.backend_handle.send(MessageToBackend::SetInstanceLinuxWrapper {
            id: self.instance_id,
            linux_wrapper: self.get_linux_wrapper_configuration(),
        });
    }

    pub fn on_loader_selected(
        &mut self,
        _state: &Entity<SelectState<Vec<&'static str>>>,
        event: &SelectEvent<Vec<&'static str>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let SelectEvent::Confirm(value) = event;
        let Some(value) = value else {
            return;
        };

        let Some(loader) = Loader::from_name(value) else {
            return;
        };

        if self.loader != loader {
            self.loader = loader;
            self.backend_handle.send(MessageToBackend::SetInstanceLoader {
                id: self.instance_id,
                loader: self.loader,
            });
            self.update_loader_versions(window, cx);
            cx.notify();
        }
    }

    pub fn on_loader_version_selected(
        &mut self,
        _state: Entity<SelectState<SearchableVec<&'static str>>>,
        event: &SelectEvent<SearchableVec<&'static str>>,
        _cx: &mut Context<Self>,
    ) {
        let SelectEvent::Confirm(value) = event;

        let value = if value == &Some(self.loader_version_latest_string) {
            None
        } else {
            value.clone()
        };

        self.backend_handle.send(MessageToBackend::SetInstancePreferredLoaderVersion {
            id: self.instance_id,
            loader_version: value,
        });
    }

    pub fn on_memory_step(
        &mut self,
        state: &Entity<InputState>,
        event: &NumberInputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            NumberInputEvent::Step(step_action) => match step_action {
                gpui_component::input::StepAction::Decrement => {
                    if let Ok(mut value) = state.read(cx).value().parse::<u32>() {
                        value = value.saturating_div(256).saturating_sub(1).saturating_mul(256).max(128);
                        state.update(cx, |input, cx| {
                            input.set_value(value.to_string(), window, cx);
                        })
                    }
                },
                gpui_component::input::StepAction::Increment => {
                    if let Ok(mut value) = state.read(cx).value().parse::<u32>() {
                        value = value.saturating_div(256).saturating_add(1).saturating_mul(256).max(128);
                        state.update(cx, |input, cx| {
                            input.set_value(value.to_string(), window, cx);
                        })
                    }
                },
            },
        }
    }

    pub fn on_memory_changed(&mut self, _: Entity<InputState>, event: &InputEvent, cx: &mut Context<Self>) {
        if let InputEvent::Change = event {
            self.backend_handle.send(MessageToBackend::SetInstanceMemory {
                id: self.instance_id,
                memory: self.get_memory_configuration(cx),
            });
        }
    }

    fn get_memory_configuration(&self, cx: &App) -> InstanceMemoryConfiguration {
        let min = self.memory_min_input_state.read(cx).value().parse::<u32>().unwrap_or(0);
        let max = self.memory_max_input_state.read(cx).value().parse::<u32>().unwrap_or(0);

        InstanceMemoryConfiguration {
            enabled: self.memory_override_enabled,
            min,
            max,
        }
    }

    pub fn on_wrapper_command_changed(&mut self, _: Entity<TextareaState>, event: &InputEvent, cx: &mut Context<Self>) {
        if let InputEvent::Change = event {
            self.backend_handle.send(MessageToBackend::SetInstanceWrapperCommand {
                id: self.instance_id,
                wrapper_command: self.get_wrapper_command_configuration(cx),
            });
        }
    }

    fn get_wrapper_command_configuration(&self, cx: &App) -> InstanceWrapperCommandConfiguration {
        let flags = self.wrapper_command_input_state.read(cx).value();

        InstanceWrapperCommandConfiguration {
            enabled: self.wrapper_command_enabled,
            flags: flags.into(),
        }
    }

    fn send_launch_hooks(&self, cx: &App) {
        self.backend_handle.send(MessageToBackend::SetInstanceLaunchHooks {
            id: self.instance_id,
            pre_launch: self.pre_launch_hook.configuration(cx),
            post_exit: self.post_exit_hook.configuration(cx),
        });
    }

    fn render_hook(
        &self,
        id: &'static str,
        label: &'static str,
        hook: fn(&mut Self) -> &mut HookInput,
        current: &HookInput,
        cx: &mut Context<Self>,
    ) -> Div {
        v_flex()
            .gap_1()
            .child(Checkbox::new(id).label(label).checked(current.enabled).on_click(cx.listener(
                move |page, value, _, cx| {
                    hook(page).enabled = *value;
                    page.send_launch_hooks(cx);
                    cx.notify();
                },
            )))
            .child(Textarea::new(&current.command).disabled(!current.enabled))
    }

    pub fn on_jvm_flags_changed(&mut self, _: Entity<TextareaState>, event: &InputEvent, cx: &mut Context<Self>) {
        if let InputEvent::Change = event {
            self.backend_handle.send(MessageToBackend::SetInstanceJvmFlags {
                id: self.instance_id,
                jvm_flags: self.get_jvm_flags_configuration(cx),
            });
        }
    }

    fn get_jvm_flags_configuration(&self, cx: &App) -> InstanceJvmFlagsConfiguration {
        let flags = self.jvm_flags_input_state.read(cx).value();

        InstanceJvmFlagsConfiguration {
            enabled: self.jvm_flags_enabled,
            flags: flags.into(),
        }
    }

    fn get_jvm_binary_configuration(&self) -> InstanceJvmBinaryConfiguration {
        InstanceJvmBinaryConfiguration {
            enabled: self.jvm_binary_enabled,
            path: self.jvm_binary_path.as_ref().map(PathLabel::path),
        }
    }

    fn get_java_runtime_configuration(&self, cx: &App) -> InstanceJavaRuntimeConfiguration {
        InstanceJavaRuntimeConfiguration {
            enabled: self.java_runtime_enabled,
            component: self.java_runtime_select.read(cx).selected_value().copied().flatten(),
        }
    }

    /// Fills the runtime picker with what the backend has to offer. Done once when the page
    /// opens, since the list only changes when Mojang publishes a new runtime.
    fn load_java_runtimes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.java_runtime_select.clone();
        let backend_handle = self.backend_handle.clone();
        let window_handle = window.window_handle();

        self._java_runtimes_task = cx.spawn(async move |_, cx| {
            let runtimes = java_runtime_picker::request_runtimes(&backend_handle).await.unwrap_or_default();
            _ = cx.update_window(window_handle, |_, window, cx| {
                java_runtime_picker::fill_select(&state, &runtimes, window, cx);
            });
        });

        cx.subscribe(&self.java_runtime_select, |this, _, event: &SelectEvent<_>, cx| {
            let SelectEvent::Confirm(Some(_)) = event else {
                return;
            };
            // The picker already holds the new choice by the time it's confirmed, so there is
            // nothing here to tell a changed choice from an unchanged one
            this.backend_handle.send(MessageToBackend::SetInstanceJavaRuntime {
                id: this.instance_id,
                java_runtime: this.get_java_runtime_configuration(cx),
            });
        })
        .detach();
    }

    fn get_system_libraries_configuration(&self) -> InstanceSystemLibrariesConfiguration {
        InstanceSystemLibrariesConfiguration {
            override_glfw: self.override_glfw_enabled,
            glfw: Self::create_lwjgl_library_path(
                &self.override_glfw_path.as_ref().map(PathLabel::path),
                &*AUTO_LIBRARY_PATH_GLFW,
            ),
            override_openal: self.override_openal_enabled,
            openal: Self::create_lwjgl_library_path(
                &self.override_openal_path.as_ref().map(PathLabel::path),
                &*AUTO_LIBRARY_PATH_OPENAL,
            ),
        }
    }

    fn create_lwjgl_library_path(path: &Option<Arc<Path>>, auto: &Option<Arc<Path>>) -> LwjglLibraryPath {
        if let Some(path) = path {
            if let Some(auto) = auto
                && path == auto
            {
                LwjglLibraryPath::AutoPreferred(path.clone())
            } else {
                LwjglLibraryPath::Explicit(path.clone())
            }
        } else {
            LwjglLibraryPath::Auto
        }
    }

    #[cfg(target_os = "linux")]
    fn get_linux_wrapper_configuration(&self) -> InstanceLinuxWrapperConfiguration {
        InstanceLinuxWrapperConfiguration {
            graphics_backend: self.graphics_backend,
            use_mangohud: self.use_mangohud,
            use_gamemode: self.use_gamemode,
            use_discrete_gpu: self.use_discrete_gpu,
            disable_gl_threaded_optimizations: self.disable_gl_threaded_optimizations,
        }
    }

    pub fn select_file(
        &mut self,
        message: &'static str,
        handle: impl FnOnce(&mut Self, Option<Arc<Path>>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let options = PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(message.into()),
        };
        self.select_path(options, handle, window, cx);
    }

    pub fn select_path(
        &mut self,
        options: PathPromptOptions,
        handle: impl FnOnce(&mut Self, Option<Arc<Path>>) + 'static,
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
                    (handle)(this, paths.first().map(|v| v.as_path().into()));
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
}

impl Render for InstanceSettingsSubpage {
    fn render(&mut self, _window: &mut gpui::Window, cx: &mut gpui::Context<Self>) -> impl gpui::IntoElement {
        let theme = cx.theme();
        let theme_radius = theme.radius;
        let theme_border = theme.border;
        let background = theme.group_box.opacity(InterfaceConfig::get(cx).bg_opacity() * 0.4);

        let header = h_flex().gap_3().mb_1().ml_1().child(div().text_lg().child(t::settings::title()));

        let (is_running, rename_pending, minecraft_version) = {
            let instance = self.instance.read(cx);
            let folder_name = instance.root_path.file_name();
            (
                instance.status != InstanceStatus::NotRunning,
                folder_name.is_some_and(|folder_name| folder_name != std::ffi::OsStr::new(instance.name.as_str())),
                instance.configuration.minecraft_version,
            )
        };

        let memory_override_enabled = self.memory_override_enabled;
        let wrapper_command_enabled = self.wrapper_command_enabled;
        let jvm_flags_enabled = self.jvm_flags_enabled;
        let jvm_binary_enabled = self.jvm_binary_enabled;
        let java_runtime_enabled = self.java_runtime_enabled;

        let icon_element: Option<AnyElement> = self.icon.clone().map(|icon| match icon {
            EmbeddedOrRaw::Embedded(path) => Icon::default().path(path).size_8().min_w_8().min_h_8().into_any_element(),
            EmbeddedOrRaw::Raw(data) => {
                let radius = theme_radius;
                let transform = png_render_cache::ImageTransformation::Resize { width: 32, height: 32 };
                png_render_cache::render_with_transform(data, transform, cx)
                    .rounded(radius)
                    .size_8()
                    .min_w_8()
                    .min_h_8()
                    .into_any_element()
            },
        });

        let mut basic_content = v_flex()
            .gap_4()
            .size_full()
            .overflow_y_scrollbar()
            .child(crate::labelled(
                t::instance::instance_name(),
                v_flex()
                    .gap_1()
                    .child(h_flex().gap_2().child(Input::new(&self.new_name_input_state)).when(
                        self.new_name_change_state != NewNameChangeState::NoChange,
                        |this| {
                            if self.new_name_change_state == NewNameChangeState::InvalidName {
                                this.child(t::instance::invalid_name())
                            } else {
                                this.child(Button::new("setname").label(t::common::update()).on_click({
                                    let instance = self.instance.clone();
                                    let backend_handle = self.backend_handle.clone();
                                    let new_name = self.new_name_input_state.read(cx).value();
                                    move |_, _, cx| {
                                        let instance = instance.read(cx);
                                        let id = instance.id;
                                        backend_handle.send(MessageToBackend::RenameInstance {
                                            id,
                                            name: new_name.as_str().into(),
                                        });
                                    }
                                }))
                            }
                        },
                    ))
                    // Renamed while running, so the folder shown below still has the old name
                    .when(rename_pending, |this| {
                        this.child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(t::instance::rename_pending()),
                        )
                    }),
            ))
            .child(crate::labelled(t::common::icon(), {
                let mut row = h_flex().gap_2().child(
                    Button::new("icon")
                        .icon(crate::icon::PandoraIcon::Plus)
                        .label(t::instance::select_icon())
                        .on_click({
                            let entity = cx.entity();
                            move |_, window, cx| {
                                let entity = entity.clone();
                                crate::modals::select_icon::open_select_icon(
                                    Box::new(move |icon, cx| {
                                        cx.update_entity(&entity, |this, _| {
                                            this.icon = Some(icon.clone());
                                            this.backend_handle.send(MessageToBackend::SetInstanceIcon {
                                                id: this.instance_id,
                                                icon: Some(icon),
                                            });
                                        });
                                    }),
                                    window,
                                    cx,
                                );
                            }
                        }),
                );
                if let Some(el) = icon_element {
                    row = row.child(el);
                }
                row
            }));

        let mut version_content = v_flex().gap_2();

        match self.version_state {
            TypelessFrontendMetadataResult::Loading => {
                version_content = version_content.child(Skeleton::new().w_full().min_h_8().max_h_8().rounded_md());
            },
            TypelessFrontendMetadataResult::Loaded => {
                version_content = version_content
                    .child(Select::new(&self.version_select_state).search_placeholder(t::common::search()).w_full());
            },
            TypelessFrontendMetadataResult::Error(ref error, ..) => {
                version_content =
                    version_content.child(format!("{}: {}", t::instance::versions_loading::error(), error))
            },
        }

        version_content = version_content.child(
            Select::new(&self.loader_select_state)
                .title_prefix(format!("{}: ", t::instance::modloader()))
                .search_placeholder(t::common::search())
                .w_full(),
        );

        if self.loader != Loader::Vanilla {
            match self.loader_versions_state {
                TypelessFrontendMetadataResult::Loading => {
                    version_content = version_content.child(Skeleton::new().w_full().min_h_8().max_h_8().rounded_md())
                },
                TypelessFrontendMetadataResult::Loaded => {
                    version_content = version_content.child(
                        Select::new(&self.loader_version_select_state)
                            .search_placeholder(t::common::search())
                            .title_prefix(format!("{}: ", t::instance::loader_version(self.loader.pretty_name())))
                            .w_full(),
                    )
                },
                TypelessFrontendMetadataResult::Error(ref error, ..) => {
                    version_content = version_content.child(format!(
                        "{}: {}",
                        t::instance::versions_loading::possible_loader_error(),
                        error
                    ))
                },
            }
        }

        basic_content = basic_content
            .child(crate::labelled(t::instance::version(), version_content))
            .child(crate::labelled(
                t::instance::update_channel::label(),
                Select::new(&self.update_channel_select_state).w_full(),
            ))
            .child(crate::labelled(
                t::account::override_account(),
                h_flex().gap_2().child(
                    Select::new(&self.account_items)
                        .placeholder(t::common::no_override())
                        .search_placeholder(t::common::search())
                        .cleanable(true),
                ),
            ))
            .when(finds_skins_by_name(&minecraft_version), |this| {
                this.child(crate::labelled(
                    t::instance::old_versions(),
                    v_flex()
                        .gap_1()
                        .child(
                            Checkbox::new("old_skins")
                                .label(t::instance::old_skins())
                                .checked(self.old_skins)
                                .on_click(cx.listener(|page, value, _, _| {
                                    page.old_skins = *value;
                                    page.backend_handle.send(MessageToBackend::SetInstanceOldSkins {
                                        id: page.instance_id,
                                        old_skins: *value,
                                    });
                                })),
                        )
                        .children(crate::explained(div().text_xs().opacity(0.6).child(t::instance::old_skins_desc()), cx))
                        .when(self.loader == Loader::Vanilla, |view| view.child(
                            Checkbox::new("jar_mods")
                                .label("Enable legacy JAR mods")
                                .checked(self.jar_mods)
                                .on_click(cx.listener(|page, value, _, _| {
                                    page.jar_mods = *value;
                                    page.backend_handle.send(MessageToBackend::SetInstanceJarMods {
                                        id: page.instance_id, enabled: *value,
                                    });
                                }))
                        ).child(div().text_xs().opacity(0.6).child(
                            "Place trusted ZIP or JAR files in .minecraft/jarmods. Files load in filename order, with later files overriding earlier ones. Rename a file to .disabled to skip it."
                        ))),
                ))
            })
            .child(crate::labelled(
                t::instance::sync::label(),
                Checkbox::new("syncing")
                    .label(t::instance::sync::disable_syncing())
                    .checked(self.disable_file_syncing)
                    .on_click(cx.listener(|page, value, _, _| {
                        page.disable_file_syncing = *value;
                        page.backend_handle.send(MessageToBackend::SetInstanceDisableFileSyncing {
                            id: page.instance_id,
                            disable_file_syncing: *value,
                        });
                    })),
            ))
            .child(crate::labelled(
                t::instance::security::label(),
                v_flex()
                    .gap_1()
                    .child(
                        Checkbox::new("sandbox")
                            .label(t::instance::security::sandbox())
                            .disabled(!self.sandbox && !self.sandbox_available)
                            .tooltip(if self.sandbox_available {
                                t::instance::security::sandbox::tooltip()
                            } else {
                                t::instance::security::sandbox::not_available()
                            })
                            .checked(self.sandbox)
                            .on_click(cx.listener(|page, value, _, _| {
                                page.sandbox = *value;
                                page.backend_handle.send(MessageToBackend::SetInstanceSandboxing {
                                    id: page.instance_id,
                                    sandbox: *value,
                                });
                            })),
                    )
                    .child(
                        Checkbox::new("sandbox-network")
                            .label(t::instance::security::sandbox_network())
                            .disabled(!self.sandbox)
                            .tooltip(t::instance::security::sandbox_network::tooltip())
                            .checked(self.sandbox_network_access)
                            .on_click(cx.listener(|page, value, _, _| {
                                page.sandbox_network_access = *value;
                                page.backend_handle.send(MessageToBackend::SetInstanceSandboxNetworkAccess {
                                    id: page.instance_id,
                                    sandbox_network_access: *value,
                                });
                            })),
                    ),
            ));

        let runtime_content = v_flex()
            .gap_4()
            .size_full()
            .overflow_y_scrollbar()
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        Checkbox::new("memory")
                            .label(t::instance::memory())
                            .checked(memory_override_enabled)
                            .on_click(cx.listener(|page, value, _, cx| {
                                if page.memory_override_enabled != *value {
                                    page.memory_override_enabled = *value;
                                    page.backend_handle.send(MessageToBackend::SetInstanceMemory {
                                        id: page.instance_id,
                                        memory: page.get_memory_configuration(cx),
                                    });
                                    cx.notify();
                                }
                            })),
                    )
                    .child(
                        h_flex()
                            .gap_1()
                            .child(
                                v_flex()
                                    .w_full()
                                    .gap_1()
                                    .child(
                                        NumberInput::new(&self.memory_min_input_state)
                                            .small()
                                            .suffix(t::common::size::mib())
                                            .disabled(!memory_override_enabled),
                                    )
                                    .child(
                                        NumberInput::new(&self.memory_max_input_state)
                                            .small()
                                            .suffix(t::common::size::mib())
                                            .disabled(!memory_override_enabled),
                                    ),
                            )
                            .child(
                                v_flex().gap_1().line_height(px(24.0)).child(t::common::min()).child(t::common::max()),
                            ),
                    ),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        Checkbox::new("jvm_flags")
                            .label(t::instance::jvm_flags())
                            .checked(jvm_flags_enabled)
                            .on_click(cx.listener(|page, value, _, cx| {
                                if page.jvm_flags_enabled != *value {
                                    page.jvm_flags_enabled = *value;
                                    page.backend_handle.send(MessageToBackend::SetInstanceJvmFlags {
                                        id: page.instance_id,
                                        jvm_flags: page.get_jvm_flags_configuration(cx),
                                    });
                                    cx.notify();
                                }
                            })),
                    )
                    .child(Textarea::new(&self.jvm_flags_input_state).disabled(!jvm_flags_enabled)),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        Checkbox::new("jvm_binary")
                            .label(t::instance::jvm_binary())
                            .checked(jvm_binary_enabled)
                            .on_click(cx.listener(|page, value, _, cx| {
                                if page.jvm_binary_enabled != *value {
                                    page.jvm_binary_enabled = *value;
                                    page.backend_handle.send(MessageToBackend::SetInstanceJvmBinary {
                                        id: page.instance_id,
                                        jvm_binary: page.get_jvm_binary_configuration(),
                                    });
                                    cx.notify();
                                }
                            })),
                    )
                    .child(
                        PathLabel::button_opt(&self.jvm_binary_path, "select_jvm_binary")
                            .disabled(!jvm_binary_enabled)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.select_path(
                                    java_runtime_picker::jvm_binary_prompt(t::instance::select_jvm_binary()),
                                    |this, path| {
                                        this.jvm_binary_path = path.map(|path| PathLabel::new(path, false));
                                        this.backend_handle.send(MessageToBackend::SetInstanceJvmBinary {
                                            id: this.instance_id,
                                            jvm_binary: this.get_jvm_binary_configuration(),
                                        });
                                    },
                                    window,
                                    cx,
                                );
                            })),
                    ),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        Checkbox::new("java_runtime")
                            .label(t::instance::java_runtime())
                            .checked(java_runtime_enabled)
                            .on_click(cx.listener(|page, value, _, cx| {
                                if page.java_runtime_enabled != *value {
                                    page.java_runtime_enabled = *value;
                                    let java_runtime = page.get_java_runtime_configuration(cx);
                                    page.backend_handle.send(MessageToBackend::SetInstanceJavaRuntime {
                                        id: page.instance_id,
                                        java_runtime,
                                    });
                                    cx.notify();
                                }
                            })),
                    )
                    .child(
                        Select::new(&self.java_runtime_select)
                            .small()
                            .w_full()
                            .placeholder(t::settings::java::runtime::loading())
                            .disabled(!java_runtime_enabled),
                    )
                    .children(crate::explained(
                        div().text_xs().opacity(0.6).child(t::instance::java_runtime_desc()),
                        cx,
                    )),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        Checkbox::new("system_glfw")
                            .label(t::instance::glfw_lib())
                            .checked(self.override_glfw_enabled)
                            .on_click(cx.listener(|page, value, _, cx| {
                                if page.override_glfw_enabled != *value {
                                    page.override_glfw_enabled = *value;
                                    page.backend_handle.send(MessageToBackend::SetInstanceSystemLibraries {
                                        id: page.instance_id,
                                        system_libraries: page.get_system_libraries_configuration(),
                                    });
                                    cx.notify();
                                }
                            })),
                    )
                    .child(
                        PathLabel::button_opt(&self.override_glfw_path, "select_glfw")
                            .disabled(!self.override_glfw_enabled)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.select_file(
                                    t::instance::select_glfw_lib(),
                                    |this, path| {
                                        this.override_glfw_path = path.map(|path| PathLabel::new(path, false));
                                        this.backend_handle.send(MessageToBackend::SetInstanceSystemLibraries {
                                            id: this.instance_id,
                                            system_libraries: this.get_system_libraries_configuration(),
                                        });
                                    },
                                    window,
                                    cx,
                                );
                            })),
                    ),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        Checkbox::new("system_openal")
                            .label(t::instance::openal_lib())
                            .checked(self.override_openal_enabled)
                            .on_click(cx.listener(|page, value, _, cx| {
                                if page.override_openal_enabled != *value {
                                    page.override_openal_enabled = *value;
                                    page.backend_handle.send(MessageToBackend::SetInstanceSystemLibraries {
                                        id: page.instance_id,
                                        system_libraries: page.get_system_libraries_configuration(),
                                    });
                                    cx.notify();
                                }
                            })),
                    )
                    .child(
                        PathLabel::button_opt(&self.override_openal_path, "select_openal")
                            .disabled(!self.override_openal_enabled)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.select_file(
                                    t::instance::select_openal_lib(),
                                    |this, path| {
                                        this.override_openal_path = path.map(|path| PathLabel::new(path, false));
                                        this.backend_handle.send(MessageToBackend::SetInstanceSystemLibraries {
                                            id: this.instance_id,
                                            system_libraries: this.get_system_libraries_configuration(),
                                        });
                                    },
                                    window,
                                    cx,
                                );
                            })),
                    ),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        Checkbox::new("wrapper_command")
                            .label(t::instance::wrapper_command())
                            .checked(wrapper_command_enabled)
                            .on_click(cx.listener(|page, value, _, cx| {
                                if page.wrapper_command_enabled != *value {
                                    page.wrapper_command_enabled = *value;
                                    page.backend_handle.send(MessageToBackend::SetInstanceWrapperCommand {
                                        id: page.instance_id,
                                        wrapper_command: page.get_wrapper_command_configuration(cx),
                                    });
                                    cx.notify();
                                }
                            })),
                    )
                    .child(Textarea::new(&self.wrapper_command_input_state).disabled(!wrapper_command_enabled)),
            )
            // Someone who set these up and went back to the old settings still has to get at them
            .when(
                !InterfaceConfig::get(cx).workspace.classic_look
                    || self.pre_launch_hook.enabled
                    || self.post_exit_hook.enabled,
                |this| {
                    this.child(self.render_hook(
                        "pre_launch_hook",
                        t::instance::pre_launch_hook(),
                        |page| &mut page.pre_launch_hook,
                        &self.pre_launch_hook,
                        cx,
                    ))
                    .child(self.render_hook(
                        "post_exit_hook",
                        t::instance::post_exit_hook(),
                        |page| &mut page.post_exit_hook,
                        &self.post_exit_hook,
                        cx,
                    ))
                },
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        Checkbox::new("skip_integrity_checks")
                            .label(t::instance::skip_integrity_checks())
                            .checked(self.skip_integrity_checks)
                            .on_click(cx.listener(|page, value, _, cx| {
                                if page.skip_integrity_checks != *value {
                                    page.skip_integrity_checks = *value;
                                    page.backend_handle.send(MessageToBackend::SetInstanceSkipIntegrityChecks {
                                        id: page.instance_id,
                                        skip_integrity_checks: *value,
                                    });
                                    cx.notify();
                                }
                            })),
                    )
                    .children(crate::explained(
                        div().text_xs().opacity(0.6).child(t::instance::skip_integrity_checks_desc()),
                        cx,
                    )),
            );

        #[cfg(target_os = "linux")]
        let runtime_content = runtime_content.child(
            v_flex()
                .gap_1()
                .child(t::instance::linux::label())
                .child(crate::labelled(
                    t::instance::linux::graphics_backend(),
                    Select::new(&self.graphics_backend_select_state).w_full(),
                ))
                .child(
                    Checkbox::new("use_mangohud")
                        .label(t::instance::linux::use_mangohud())
                        .checked(self.use_mangohud && self.mangohud_available)
                        .disabled(!self.mangohud_available)
                        .on_click(cx.listener(|page, value, _, cx| {
                            if page.use_mangohud != *value {
                                page.use_mangohud = *value;
                                page.backend_handle.send(MessageToBackend::SetInstanceLinuxWrapper {
                                    id: page.instance_id,
                                    linux_wrapper: page.get_linux_wrapper_configuration(),
                                });
                                cx.notify();
                            }
                        })),
                )
                .child(
                    Checkbox::new("use_gamemode")
                        .label(t::instance::linux::use_gamemode())
                        .checked(self.use_gamemode && self.gamemode_available)
                        .disabled(!self.gamemode_available)
                        .on_click(cx.listener(|page, value, _, cx| {
                            if page.use_gamemode != *value {
                                page.use_gamemode = *value;
                                page.backend_handle.send(MessageToBackend::SetInstanceLinuxWrapper {
                                    id: page.instance_id,
                                    linux_wrapper: page.get_linux_wrapper_configuration(),
                                });
                                cx.notify();
                            }
                        })),
                )
                .child(
                    Checkbox::new("use_discrete_gpu")
                        .label(t::instance::linux::use_discrete_gpu())
                        .checked(self.use_discrete_gpu)
                        .on_click(cx.listener(|page, value, _, cx| {
                            if page.use_discrete_gpu != *value {
                                page.use_discrete_gpu = *value;
                                page.backend_handle.send(MessageToBackend::SetInstanceLinuxWrapper {
                                    id: page.instance_id,
                                    linux_wrapper: page.get_linux_wrapper_configuration(),
                                });
                                cx.notify();
                            }
                        })),
                )
                .child(
                    Checkbox::new("disable_gl_threaded_optimizations")
                        .label(t::instance::linux::disable_gl_threaded_optimizations())
                        .checked(self.disable_gl_threaded_optimizations)
                        .on_click(cx.listener(|page, value, _, cx| {
                            if page.disable_gl_threaded_optimizations != *value {
                                page.disable_gl_threaded_optimizations = *value;
                                page.backend_handle.send(MessageToBackend::SetInstanceLinuxWrapper {
                                    id: page.instance_id,
                                    linux_wrapper: page.get_linux_wrapper_configuration(),
                                });
                                cx.notify();
                            }
                        })),
                ),
        );

        let actions_content = v_flex()
            .gap_4()
            .size_full()
            .overflow_y_scrollbar()
            .child(crate::labelled(
                t::instance::folder(),
                self.instance_root_label
                    .button("relocate")
                    .disabled(is_running)
                    .when(is_running, |button| button.tooltip(t::instance::relocate_while_running()))
                    .on_click({
                        let instance = self.instance.clone();
                        let backend_handle = self.backend_handle.clone();
                        move |_: &ClickEvent, _, cx| {
                            let instance = instance.read(cx);
                            let id = instance.id;

                            let receiver = cx.prompt_for_paths(PathPromptOptions {
                                files: false,
                                directories: true,
                                multiple: false,
                                prompt: Some(t::instance::select_empty_directory().into()),
                            });
                            let backend_handle = backend_handle.clone();
                            cx.spawn(async move |_| {
                                let Ok(Ok(Some(mut paths))) = receiver.await else {
                                    return;
                                };
                                if paths.is_empty() {
                                    return;
                                }
                                backend_handle.send(MessageToBackend::RelocateInstance {
                                    id,
                                    path: paths.swap_remove(0),
                                });
                            })
                            .detach();
                        }
                    }),
            ))
            .child(
                Button::new("shortcut")
                    .label(t::instance::create_shortcut())
                    .icon(PandoraIcon::ExternalLink)
                    .overflow_x_hidden()
                    .success()
                    .on_click({
                        let instance = self.instance.clone();
                        let backend_handle = self.backend_handle.clone();
                        move |_: &ClickEvent, _, cx| {
                            let user_dirs = directories::UserDirs::new();
                            let directory = user_dirs
                                .as_ref()
                                .and_then(directories::UserDirs::desktop_dir)
                                .unwrap_or(Path::new("."));
                            let instance = instance.read(cx);
                            let id = instance.id;
                            let name = instance.name.clone();

                            #[cfg(target_os = "linux")]
                            let suggested_name = format!("{name}.desktop");
                            #[cfg(target_os = "windows")]
                            let suggested_name = format!("{name}.lnk");
                            #[cfg(target_os = "macos")]
                            let suggested_name = format!("{name}.app");

                            let receiver = cx.prompt_for_new_path(directory, Some(&suggested_name));
                            let backend_handle = backend_handle.clone();
                            cx.spawn(async move |_| {
                                let Ok(Ok(Some(path))) = receiver.await else {
                                    return;
                                };
                                backend_handle.send(MessageToBackend::CreateInstanceShortcut { id, path });
                            })
                            .detach();
                        }
                    }),
            )
            .child(
                Button::new("duplicate")
                    .label(t::instance::duplicate::action())
                    .icon(PandoraIcon::Copy)
                    .overflow_x_hidden()
                    .on_click({
                        let instance = self.instance.clone();
                        let instances = self.data.instances.clone();
                        let metadata = self.data.metadata.clone();
                        let backend_handle = self.backend_handle.clone();
                        move |_: &ClickEvent, window, cx| {
                            let instance = instance.read(cx);
                            crate::modals::duplicate_instance::open_duplicate_instance(
                                instance.id,
                                instance.name.clone(),
                                instance.configuration.minecraft_version.as_str().into(),
                                instances.clone(),
                                metadata.clone(),
                                backend_handle.clone(),
                                window,
                                cx,
                            );
                        }
                    }),
            )
            .child(
                Button::new("export")
                    .label(t::instance::export::action())
                    .icon(PandoraIcon::Archive)
                    .overflow_x_hidden()
                    .on_click({
                        let instance = self.instance.clone();
                        let backend_handle = self.backend_handle.clone();
                        move |_: &ClickEvent, window, cx| {
                            let instance = instance.read(cx);
                            crate::modals::export_instance::open_export_instance(
                                instance.id,
                                instance.name.clone(),
                                backend_handle.clone(),
                                window,
                                cx,
                            );
                        }
                    }),
            )
            .child(
                Button::new("delete")
                    .label(t::instance::delete())
                    .icon(PandoraIcon::Trash2)
                    .overflow_x_hidden()
                    .danger()
                    .on_click({
                        let instance = self.instance.clone();
                        let backend_handle = self.backend_handle.clone();
                        move |click: &ClickEvent, window, cx| {
                            let instance = instance.read(cx);
                            let id = instance.id;
                            let name = instance.name.clone();

                            if InterfaceConfig::get(cx).quick_delete_instance && click.modifiers().shift {
                                backend_handle.send(bridge::message::MessageToBackend::DeleteInstance { id });
                            } else {
                                crate::modals::delete_instance::open_delete_instance(
                                    id,
                                    name,
                                    backend_handle.clone(),
                                    window,
                                    cx,
                                );
                            }
                        }
                    }),
            );

        let sections = HorizontalSections::new()
            .size_full()
            .p_4()
            .gap_8()
            .child(basic_content)
            .child(runtime_content)
            .child(actions_content);

        v_flex().p_4().size_full().child(header).child(
            div()
                .size_full()
                .border_1()
                .rounded(theme_radius)
                .border_color(theme_border)
                .bg(background)
                .child(sections),
        )
    }
}
