//! A Hytale server's Settings tab: its name, Java, crash recovery, public details, memory and
//! network settings, and deleting it.

use std::{
    net::IpAddr,
    path::{Path, PathBuf},
    sync::Arc,
};

use bridge::{
    hytale::{
        HytaleConfigRevision, HytalePropertiesPatch, HytaleServerId, HytaleServerProperties,
        HytaleServerPropertiesFile, HytaleServerSettings, HytaleServerSummary,
    },
    instance::InstanceStatus,
    message::MessageToBackend,
    modal_action::ModalAction,
};
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme, Disableable, Icon, Sizable, StyledExt,
    button::{Button, ButtonVariants},
    checkbox::Checkbox,
    h_flex,
    input::{Input, InputEvent, InputState, NumberInput, NumberInputEvent, StepAction},
    menu::{DropdownMenu, PopupMenuItem},
    scroll::ScrollableElement,
    switch::Switch,
    v_flex,
};
use schema::{
    hytale,
    instance::{InstanceJvmBinaryConfiguration, InstanceJvmFlagsConfiguration, InstanceMemoryConfiguration},
};

use crate::{entity::DataEntities, icon::PandoraIcon, pages::hytale_servers_page::open_delete_dialog};

/// Memory fields start here when a server has no limits set, as Minecraft servers' do.
const DEFAULT_MIN_MEMORY: u32 = 1024;
const DEFAULT_MAX_MEMORY: u32 = hytale::RECOMMENDED_MEMORY;

/// A server's Settings tab. Nothing is saved until Save, so a half-typed port or address never
/// reaches the record.
pub struct HytaleSettingsSubpage {
    id: HytaleServerId,
    data: DataEntities,
    name_input: Entity<InputState>,
    memory_enabled: bool,
    memory_min: Entity<InputState>,
    memory_max: Entity<InputState>,
    jvm_flags_enabled: bool,
    jvm_flags: Entity<InputState>,
    java_enabled: bool,
    java_options: Option<(u32, Vec<(u32, PathBuf)>)>,
    java_path: Option<Arc<Path>>,
    use_aot_cache: bool,
    auto_restart: bool,
    port_input: Entity<InputState>,
    address_input: Entity<InputState>,
    /// The public details from the server's own `config.json`, read once the tab is open.
    properties: PropertiesLoad,
    /// Whether they were read while the server was running: it writes the file again as it stops.
    properties_read_running: bool,
    public_name_input: Entity<InputState>,
    motd_input: Entity<InputState>,
    max_players_input: Entity<InputState>,
    saving: bool,
    /// Shown by Save until something is changed again.
    saved: bool,
    save_error: Option<SharedString>,
    _pick_java_task: Task<()>,
    _properties_task: Task<()>,
    _save_task: Task<()>,
    _subscriptions: Vec<Subscription>,
}

enum PropertiesLoad {
    Loading,
    Loaded(HytaleServerPropertiesFile),
    /// The file can't be edited here, and why.
    Failed(SharedString),
}

/// What's wrong with the settings as typed, field by field. An empty message means a field is
/// incomplete without anything worth pointing out yet.
#[derive(Default)]
struct SettingsErrors {
    name: Option<&'static str>,
    public_name: Option<&'static str>,
    max_players: Option<&'static str>,
    memory: Option<&'static str>,
    port: Option<&'static str>,
    address: Option<&'static str>,
}

impl SettingsErrors {
    fn any(&self) -> bool {
        self.name.is_some()
            || self.public_name.is_some()
            || self.max_players.is_some()
            || self.memory.is_some()
            || self.port.is_some()
            || self.address.is_some()
    }
}

/// A player limit as typed: a whole number, 1 or more.
fn parse_max_players(text: &str) -> Option<i32> {
    text.trim().parse::<i32>().ok().filter(|max_players| *max_players >= 1)
}

/// A port as typed: empty for the default, or 1 to 65535.
fn parse_port(text: &str) -> Result<Option<u16>, ()> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    match text.parse::<u16>() {
        Ok(0) | Err(_) => Err(()),
        // The default is left out of the record, so the server's own default applies
        Ok(hytale::DEFAULT_PORT) => Ok(None),
        Ok(port) => Ok(Some(port)),
    }
}

/// An address as typed: empty for every address, or an IPv4 or IPv6 address, brackets allowed.
fn parse_address(text: &str) -> Result<Option<IpAddr>, ()> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    let text = text.strip_prefix('[').and_then(|text| text.strip_suffix(']')).unwrap_or(text);
    text.parse().map(Some).map_err(|_| ())
}

impl HytaleSettingsSubpage {
    fn server(&self, cx: &App) -> Option<HytaleServerSummary> {
        self.data.hytale_servers.read(cx).get(self.id).cloned()
    }

    /// Whether another server already has `name`, which this one can't be renamed to.
    fn name_taken(&self, name: &str, cx: &App) -> bool {
        let servers = self.data.hytale_servers.read(cx);
        servers
            .servers
            .iter()
            .any(|other| other.id != self.id && other.name.eq_ignore_ascii_case(name))
    }

    fn memory_values(&self, cx: &App) -> Option<(u32, u32)> {
        let min = self.memory_min.read(cx).value().trim().parse::<u32>().ok()?;
        let max = self.memory_max.read(cx).value().trim().parse::<u32>().ok()?;
        Some((min, max))
    }

    fn errors(&self, running: bool, current_name: &str, cx: &App) -> SettingsErrors {
        let mut errors = SettingsErrors::default();

        let name = self.name_input.read(cx).value();
        let name = name.trim();
        if name != current_name {
            errors.name = if name.is_empty() {
                Some("")
            } else if running {
                Some(t::hytale::server::rename_stopped())
            } else if !crate::is_valid_instance_name(name) || name.starts_with('.') {
                Some(t::hytale::server::name_invalid())
            } else if self.name_taken(name, cx) {
                Some(t::hytale::server::name_taken())
            } else {
                None
            };
        }

        if self.properties_editable(running) {
            if self.public_name_input.read(cx).value().trim().is_empty() {
                errors.public_name = Some(t::hytale::server::public_name_empty());
            }
            if parse_max_players(&self.max_players_input.read(cx).value()).is_none() {
                errors.max_players = Some(t::hytale::server::max_players_invalid());
            }
        }

        if self.memory_enabled {
            errors.memory = match self.memory_values(cx) {
                None | Some((0, _)) | Some((_, 0)) => Some(t::hytale::server::memory_invalid()),
                Some((min, max)) if min > max => Some(t::hytale::server::memory_order()),
                Some(_) => None,
            };
        }

        if parse_port(&self.port_input.read(cx).value()).is_err() {
            errors.port = Some(t::hytale::server::port_invalid());
        }
        if parse_address(&self.address_input.read(cx).value()).is_err() {
            errors.address = Some(t::hytale::server::address_invalid());
        }
        errors
    }

    /// The settings as typed. Only called once [`Self::errors`] has none.
    fn settings(&self, server: &HytaleServerSummary, cx: &App) -> HytaleServerSettings {
        let configuration = &server.configuration;
        let memory = match self.memory_values(cx) {
            // Don't add memory overrides when saving only the crash policy on a legacy record.
            Some((DEFAULT_MIN_MEMORY, DEFAULT_MAX_MEMORY))
                if !self.memory_enabled && configuration.memory.is_none() =>
            {
                None
            },
            Some((min, max)) => Some(InstanceMemoryConfiguration {
                enabled: self.memory_enabled,
                min,
                max,
            }),
            // Switched off with something unreadable typed: keep the numbers it had
            None => configuration.memory.map(|memory| InstanceMemoryConfiguration {
                enabled: false,
                ..memory
            }),
        };
        let flags = self.jvm_flags.read(cx).value();
        let flags = flags.trim();
        let jvm_flags = (self.jvm_flags_enabled || !flags.is_empty()).then(|| InstanceJvmFlagsConfiguration {
            enabled: self.jvm_flags_enabled,
            flags: flags.into(),
        });
        let jvm_binary = (self.java_enabled || self.java_path.is_some()).then(|| InstanceJvmBinaryConfiguration {
            enabled: self.java_enabled,
            path: self.java_path.clone(),
        });

        HytaleServerSettings {
            name: self.name_input.read(cx).value().trim().into(),
            memory,
            jvm_flags,
            jvm_binary,
            use_aot_cache: self.use_aot_cache,
            auto_restart: self.auto_restart,
            port: parse_port(&self.port_input.read(cx).value()).ok().flatten(),
            bind_address: parse_address(&self.address_input.read(cx).value()).ok().flatten(),
        }
    }

    /// Whether the public details can be changed: read, and with the server stopped.
    fn properties_editable(&self, running: bool) -> bool {
        !running && matches!(self.properties, PropertiesLoad::Loaded(_))
    }

    /// The public details changed as typed, and the file they were read from. Only meaningful
    /// once [`Self::errors`] has none.
    fn properties_patch(&self, running: bool, cx: &App) -> Option<(HytaleConfigRevision, HytalePropertiesPatch)> {
        let PropertiesLoad::Loaded(file) = &self.properties else {
            return None;
        };
        if running {
            return None;
        }
        let current = &file.properties;
        let name = self.public_name_input.read(cx).value();
        let name = name.trim();
        let typed = HytaleServerProperties {
            // Left alone, a name the file has with spaces around it stays as it is
            server_name: if name == current.server_name.trim() {
                current.server_name.clone()
            } else {
                name.into()
            },
            motd: self.motd_input.read(cx).value().as_ref().into(),
            max_players: parse_max_players(&self.max_players_input.read(cx).value())?,
        };
        let patch = HytalePropertiesPatch::between(current, &typed);
        (!patch.is_empty()).then_some((file.revision, patch))
    }

    /// Reads the public details from the server's `config.json` into the fields.
    fn load_properties(&mut self, running: bool, window: &mut Window, cx: &mut Context<Self>) {
        let (send, recv) = tokio::sync::oneshot::channel();
        self.data.backend_handle.send(MessageToBackend::GetHytaleServerProperties {
            id: self.id,
            channel: send,
        });
        self.properties_read_running = running;
        self._properties_task = cx.spawn_in(window, async move |this, cx| {
            let result = recv.await;
            _ = this.update_in(cx, |this, window, cx| {
                match result {
                    Ok(Ok(file)) => this.show_properties(file, window, cx),
                    Ok(Err(error)) => this.properties = PropertiesLoad::Failed(error.to_string().into()),
                    Err(_) => this.properties = PropertiesLoad::Failed(t::hytale::server::details_unavailable().into()),
                }
                cx.notify();
            });
        });
    }

    fn show_properties(&mut self, file: HytaleServerPropertiesFile, window: &mut Window, cx: &mut Context<Self>) {
        let properties = &file.properties;
        self.public_name_input
            .update(cx, |input, cx| input.set_value(properties.server_name.to_string(), window, cx));
        self.motd_input
            .update(cx, |input, cx| input.set_value(properties.motd.to_string(), window, cx));
        self.max_players_input
            .update(cx, |input, cx| input.set_value(properties.max_players.to_string(), window, cx));
        self.properties = PropertiesLoad::Loaded(file);
    }

    fn on_servers_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Read again once a server that was running has stopped and written its file
        let stopped = self.server(cx).is_some_and(|server| server.status == InstanceStatus::NotRunning);
        if stopped && self.properties_read_running && !self.saving {
            self.load_properties(false, window, cx);
        }
        cx.notify();
    }

    fn on_players_step(
        &mut self,
        state: &Entity<InputState>,
        event: &NumberInputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let NumberInputEvent::Step(action) = event;
        let Some(value) = parse_max_players(&state.read(cx).value()) else {
            return;
        };
        let value = match action {
            StepAction::Increment => value.saturating_add(1),
            StepAction::Decrement => value.saturating_sub(1).max(1),
        };
        state.update(cx, |input, cx| input.set_value(value.to_string(), window, cx));
    }

    fn on_memory_step(
        &mut self,
        state: &Entity<InputState>,
        event: &NumberInputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let NumberInputEvent::Step(action) = event;
        let Ok(value) = state.read(cx).value().trim().parse::<u32>() else {
            return;
        };
        // Steps in 512 MiB, as the Minecraft server settings do
        let value = match action {
            StepAction::Increment => (value / 512 + 1) * 512,
            StepAction::Decrement => (value.saturating_sub(1) / 512).saturating_mul(512).max(512),
        };
        state.update(cx, |input, cx| input.set_value(value.to_string(), window, cx));
    }

    fn pick_java(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: true,
            multiple: false,
            prompt: Some(t::server::settings::java_pick().into()),
        });
        self._pick_java_task = cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(mut paths))) = receiver.await else {
                return;
            };
            if paths.is_empty() {
                return;
            }
            let path: Arc<Path> = paths.swap_remove(0).into();
            _ = this.update(cx, |this, cx| {
                this.java_path = Some(path);
                this.java_enabled = true;
                cx.notify();
            });
        });
    }

    /// Sends what changed. A refusal (a name taken meanwhile, a folder that can't be renamed, a
    /// config.json changed elsewhere) shows by the Save button rather than in a toast.
    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(server) = self.server(cx) else {
            return;
        };
        let running = server.status != InstanceStatus::NotRunning;
        if self.saving || self.errors(running, &server.name, cx).any() {
            return;
        }
        let properties = self.properties_patch(running, cx);
        let settings = self.settings(&server, cx);
        let settings =
            (settings != HytaleServerSettings::of(server.name.clone(), &server.configuration)).then_some(settings);
        if properties.is_none() && settings.is_none() {
            return;
        }
        self.saving = true;
        self.saved = false;
        self.save_error = None;
        cx.notify();

        let id = self.id;
        let backend_handle = self.data.backend_handle.clone();
        self._save_task = cx.spawn_in(window, async move |this, cx| {
            let failed = |this: WeakEntity<Self>, cx: &mut AsyncWindowContext, error: SharedString| {
                _ = this.update(cx, |this, cx| {
                    this.saving = false;
                    this.save_error = Some(error);
                    cx.notify();
                });
            };

            // The server's own file first. A rename in the settings moves the folder it's in, which
            // the backend follows by the server's id either way.
            if let Some((revision, patch)) = properties {
                let (send, recv) = tokio::sync::oneshot::channel();
                backend_handle.send(MessageToBackend::SaveHytaleServerProperties {
                    id,
                    revision,
                    patch,
                    channel: send,
                });
                match recv.await {
                    Ok(Ok(file)) => {
                        // Saved, so a refusal of the settings below doesn't offer them again
                        _ = this.update_in(cx, |this, window, cx| this.show_properties(file, window, cx));
                    },
                    Ok(Err(error)) => return failed(this, cx, error.to_string().into()),
                    Err(_) => return failed(this, cx, t::hytale::server::details_unavailable().into()),
                }
            }

            if let Some(settings) = settings {
                let modal_action = ModalAction::default();
                backend_handle.send(MessageToBackend::SaveHytaleServerSettings {
                    id,
                    settings,
                    modal_action: modal_action.clone(),
                });
                let notify = modal_action.get_notify();
                while modal_action.get_finished_at().is_none() {
                    notify.notified().await;
                }
                if let Some(error) = modal_action.get_error_message() {
                    return failed(this, cx, error.to_string().into());
                }
            }

            _ = this.update(cx, |this, cx| {
                this.saving = false;
                this.saved = true;
                cx.notify();
            });
        });
    }

    pub fn new(id: HytaleServerId, data: &DataEntities, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name_input = cx.new(|cx| InputState::new(window, cx));
        let memory_min = cx.new(|cx| InputState::new(window, cx));
        let memory_max = cx.new(|cx| InputState::new(window, cx));
        let jvm_flags =
            cx.new(|cx| InputState::new(window, cx).placeholder(t::server::settings::jvm_flags_placeholder()));
        let port_input = cx.new(|cx| InputState::new(window, cx).placeholder(hytale::DEFAULT_PORT.to_string()));
        let address_input =
            cx.new(|cx| InputState::new(window, cx).placeholder(t::hytale::server::address_placeholder()));
        // Filled in once the server's config.json has been read
        let public_name_input = cx.new(|cx| InputState::new(window, cx));
        let motd_input = cx.new(|cx| InputState::new(window, cx));
        let max_players_input = cx.new(|cx| InputState::new(window, cx));

        let mut subscriptions = vec![
            cx.subscribe_in(&memory_min, window, Self::on_memory_step),
            cx.subscribe_in(&memory_max, window, Self::on_memory_step),
            cx.subscribe_in(&max_players_input, window, Self::on_players_step),
            cx.observe_in(&data.hytale_servers, window, |this, _, window, cx| this.on_servers_changed(window, cx)),
        ];
        for input in [
            &name_input,
            &public_name_input,
            &motd_input,
            &max_players_input,
            &memory_min,
            &memory_max,
            &jvm_flags,
            &port_input,
            &address_input,
        ] {
            subscriptions.push(cx.subscribe(input, |_, _, _: &InputEvent, cx| cx.notify()));
        }

        let mut this = Self {
            id,
            data: data.clone(),
            name_input,
            memory_enabled: false,
            memory_min,
            memory_max,
            jvm_flags_enabled: false,
            jvm_flags,
            java_enabled: false,
            java_options: None,
            java_path: None,
            use_aot_cache: true,
            auto_restart: false,
            port_input,
            address_input,
            properties: PropertiesLoad::Loading,
            properties_read_running: false,
            public_name_input,
            motd_input,
            max_players_input,
            saving: false,
            saved: false,
            save_error: None,
            _pick_java_task: Task::ready(()),
            _properties_task: Task::ready(()),
            _save_task: Task::ready(()),
            _subscriptions: subscriptions,
        };

        let (channel, result) = tokio::sync::oneshot::channel();
        data.backend_handle.send(MessageToBackend::HytaleJavaOptions { id, channel });
        cx.spawn(async move |this, cx| {
            if let Ok(options) = result.await {
                _ = this.update(cx, |this, cx| {
                    this.java_options = Some(options);
                    cx.notify();
                });
            }
        })
        .detach();
        this.revert(window, cx);
        this
    }

    /// Puts the saved settings back in the fields, and reads the public details again.
    fn revert(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(server) = self.server(cx) else {
            return;
        };
        let configuration = &server.configuration;
        // Unset memory shows as off, with the numbers the manual suggests ready for when it's on
        let memory = configuration.memory.unwrap_or(InstanceMemoryConfiguration {
            enabled: false,
            min: DEFAULT_MIN_MEMORY,
            max: DEFAULT_MAX_MEMORY,
        });
        let jvm_flags = configuration.jvm_flags.clone().unwrap_or_default();
        let jvm_binary = configuration.jvm_binary.clone().unwrap_or_default();

        let values = [
            (&self.name_input, server.name.to_string()),
            (&self.memory_min, memory.min.to_string()),
            (&self.memory_max, memory.max.to_string()),
            (&self.jvm_flags, jvm_flags.flags.to_string()),
            (&self.port_input, configuration.port.map(|port| port.to_string()).unwrap_or_default()),
            (
                &self.address_input,
                configuration.bind_address.map(|address| address.to_string()).unwrap_or_default(),
            ),
        ];
        for (input, value) in values {
            input.update(cx, |input, cx| input.set_value(value, window, cx));
        }
        self.memory_enabled = memory.enabled;
        self.jvm_flags_enabled = jvm_flags.enabled;
        self.java_enabled = jvm_binary.enabled;
        self.java_path = jvm_binary.path.clone();
        self.use_aot_cache = configuration.use_aot_cache;
        self.auto_restart = configuration.auto_restart;
        self.save_error = None;
        self.saved = false;
        self.load_properties(server.status != InstanceStatus::NotRunning, window, cx);
        cx.notify();
    }
}

impl Render for HytaleSettingsSubpage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let Some(server) = self.server(cx) else {
            return div().into_any_element();
        };
        let running = server.status != InstanceStatus::NotRunning;
        let errors = self.errors(running, &server.name, cx);
        let dirty = self.properties_patch(running, cx).is_some()
            || self.settings(&server, cx) != HytaleServerSettings::of(server.name.clone(), &server.configuration);
        let changed = !errors.any() && dirty;
        // Whether the server files ship the ahead-of-time cache, without which its switch does nothing
        let has_aot_cache = server.server_dir.join(hytale::AOT_CACHE).is_file();

        let error_text = |error: Option<&'static str>| {
            error
                .filter(|error| !error.is_empty())
                .map(|error| div().text_xs().text_color(theme.danger).child(error))
        };
        let note = |warning: bool, text: SharedString| {
            h_flex()
                .gap_1p5()
                .items_start()
                .text_xs()
                .text_color(if warning { theme.warning } else { theme.muted_foreground })
                .child(
                    Icon::new(if warning {
                        PandoraIcon::TriangleAlert
                    } else {
                        PandoraIcon::Info
                    })
                    .size_3p5()
                    .flex_shrink_0()
                    .mt_px(),
                )
                .child(div().flex_1().min_w_0().child(text))
        };
        let section = |title: &'static str, description: &'static str| {
            v_flex().gap_2().pt_3().border_t_1().border_color(theme.border).child(
                v_flex().child(div().font_semibold().child(title)).children(
                    crate::explained(description, cx)
                        .filter(|text| !text.is_empty())
                        .map(|text| div().text_xs().text_color(theme.muted_foreground).child(text)),
                ),
            )
        };

        let name = crate::labelled(
            t::hytale::server::name(),
            v_flex()
                .gap_1()
                .child(Input::new(&self.name_input).small().disabled(running))
                .when(running, |this| {
                    this.child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(t::hytale::server::rename_stopped()),
                    )
                })
                .children(error_text(errors.name.filter(|_| !running))),
        );

        let editable = self.properties_editable(running);
        let details = section(t::hytale::server::details_title(), t::hytale::server::details_desc())
            .when(running, |this| this.child(note(false, t::hytale::server::details_running().into())))
            .when_some(
                match &self.properties {
                    PropertiesLoad::Failed(error) => Some(error.clone()),
                    _ => None,
                },
                |this, error| this.child(note(true, error)),
            )
            .child(
                crate::labelled(
                    t::hytale::server::public_name(),
                    Input::new(&self.public_name_input).small().disabled(!editable),
                )
                .children(error_text(errors.public_name)),
            )
            .child(crate::labelled(
                t::hytale::server::motd(),
                Input::new(&self.motd_input).small().disabled(!editable),
            ))
            .child(
                crate::labelled(
                    t::hytale::server::max_players(),
                    NumberInput::new(&self.max_players_input).small().disabled(!editable),
                )
                .w(px(160.0)),
            )
            .children(error_text(errors.max_players));

        let memory_enabled = self.memory_enabled;
        let memory_low = memory_enabled
            && errors.memory.is_none()
            && self.memory_values(cx).is_some_and(|(_, max)| max < hytale::RECOMMENDED_MEMORY);
        let memory = section(t::server::settings::memory_title(), t::hytale::server::memory_desc())
            .child(
                Checkbox::new("hytale-memory-enabled")
                    .label(t::server::settings::memory_custom())
                    .checked(memory_enabled)
                    .on_click(cx.listener(|this, value: &bool, _, cx| {
                        this.memory_enabled = *value;
                        cx.notify();
                    })),
            )
            .child(
                h_flex()
                    .gap_3()
                    .child(
                        crate::labelled(
                            t::common::min(),
                            NumberInput::new(&self.memory_min)
                                .small()
                                .suffix(t::common::size::mib())
                                .disabled(!memory_enabled),
                        )
                        .flex_1(),
                    )
                    .child(
                        crate::labelled(
                            t::common::max(),
                            NumberInput::new(&self.memory_max)
                                .small()
                                .suffix(t::common::size::mib())
                                .disabled(!memory_enabled),
                        )
                        .flex_1(),
                    ),
            )
            .children(error_text(errors.memory))
            .when(memory_low, |this| this.child(note(true, t::hytale::server::memory_low().into())));

        let jvm_flags_enabled = self.jvm_flags_enabled;
        let java_enabled = self.java_enabled;
        let page = cx.entity();
        let options = self.java_options.clone().unwrap_or_default().1;
        let java_label: SharedString = if java_enabled {
            self.java_path
                .as_ref()
                .map(|p| p.display().to_string().into())
                .unwrap_or_else(|| t::server::settings::java_none().into())
        } else {
            t::hytale::server::automatic().into()
        };
        let requirement: SharedString = match &self.java_options {
            Some((major, options)) if !java_enabled && *major > hytale::JAVA_MAJOR && options.is_empty() => {
                t::hytale::server::java_missing(&major.to_string()).into()
            },
            Some((major, _)) => t::hytale::server::java_required(&major.to_string()).into(),
            None => t::hytale::server::java_scanning().into(),
        };
        let java = section(t::server::settings::java_title(), t::hytale::server::java_desc())
            .child(div().text_xs().child(requirement))
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("hytale-java-options")
                            .small()
                            .outline()
                            .flex_1()
                            .min_w_0()
                            .icon(PandoraIcon::ChevronDown)
                            .child(div().min_w_0().truncate().child(java_label))
                            .dropdown_menu_with_anchor(Anchor::TopLeft, move |mut menu, window, _| {
                                menu = menu.item(PopupMenuItem::new(t::hytale::server::automatic()).on_click(
                                    window.listener_for(&page, |this, _, _, cx| {
                                        this.java_enabled = false;
                                        this.java_path = None;
                                        cx.notify();
                                    }),
                                ));
                                for (major, path) in &options {
                                    let label = SharedString::from(format!("Java {major}  ·  {}", path.display()));
                                    let path: Arc<Path> = path.clone().into();
                                    menu = menu.item(PopupMenuItem::new(label).on_click(window.listener_for(
                                        &page,
                                        move |this, _, _, cx| {
                                            this.java_enabled = true;
                                            this.java_path = Some(path.clone());
                                            cx.notify();
                                        },
                                    )));
                                }
                                menu
                            }),
                    )
                    .child(
                        Button::new("hytale-pick-java")
                            .small()
                            .outline()
                            .icon(PandoraIcon::FolderOpen)
                            .label(t::server::settings::java_browse())
                            .on_click(cx.listener(|this, _, window, cx| this.pick_java(window, cx))),
                    ),
            )
            .child(
                Checkbox::new("hytale-jvm-flags-enabled")
                    .label(t::server::settings::jvm_flags())
                    .checked(jvm_flags_enabled)
                    .on_click(cx.listener(|this, value: &bool, _, cx| {
                        this.jvm_flags_enabled = *value;
                        cx.notify();
                    })),
            )
            .child(Input::new(&self.jvm_flags).small().disabled(!jvm_flags_enabled))
            .child(
                h_flex()
                    .gap_4()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(div().text_sm().child(t::hytale::server::aot()))
                            .children(
                                // That there's none is always worth knowing
                                if has_aot_cache {
                                    crate::explained(t::hytale::server::aot_desc(), cx)
                                } else {
                                    Some(t::hytale::server::aot_absent())
                                }
                                .map(|text| div().text_xs().text_color(theme.muted_foreground).child(text)),
                            ),
                    )
                    .child(Switch::new("hytale-aot").checked(self.use_aot_cache).on_click(cx.listener(
                        |this, value: &bool, _, cx| {
                            this.use_aot_cache = *value;
                            cx.notify();
                        },
                    ))),
            );

        let network = section(t::hytale::server::network_title(), t::hytale::server::network_desc())
            .child(
                h_flex()
                    .gap_3()
                    .child(
                        crate::labelled(t::hytale::server::port(), Input::new(&self.port_input).small())
                            .w(px(140.0))
                            .flex_shrink_0(),
                    )
                    .child(
                        crate::labelled(t::hytale::server::address(), Input::new(&self.address_input).small())
                            .flex_1()
                            .min_w_0(),
                    ),
            )
            // Under both fields, where a message has the dialog's width to fit in
            .children(error_text(errors.port))
            .children(error_text(errors.address));

        let recovery = h_flex()
            .gap_4()
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().text_sm().child(t::server::settings::auto_restart()))
                    .children(crate::explained(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(t::hytale::server::auto_restart_desc()),
                        cx,
                    )),
            )
            .child(Switch::new("hytale-auto-restart").checked(self.auto_restart).on_click(cx.listener(
                |this, value: &bool, _, cx| {
                    this.auto_restart = *value;
                    cx.notify();
                },
            )));

        let content = v_flex()
            .gap_4()
            .when(running, |this| this.child(note(false, t::hytale::server::settings_running().into())))
            .child(name)
            .child(java)
            .child(recovery)
            .child(details)
            .child(memory)
            .child(network);

        let id = self.id;
        let name: SharedString = server.name.to_string().into();
        let backend = self.data.backend_handle.clone();
        let delete = section(t::server::settings::delete_title(), "")
            .child(div().text_xs().text_color(theme.muted_foreground).child(t::hytale::server::delete_desc()))
            .child(
                h_flex().child(
                    Button::new("hytale-delete-server")
                        .danger()
                        .small()
                        .icon(PandoraIcon::Trash2)
                        .label(t::server::action::delete())
                        .disabled(running || server.updating)
                        .on_click(move |_, window, cx| {
                            open_delete_dialog(id, name.clone(), backend.clone(), window, cx)
                        }),
                ),
            );
        let content = content.child(delete);

        // A refusal shows by the buttons, where it's seen however far the settings scroll
        let status = if let Some(error) = self.save_error.clone() {
            div()
                .px_2()
                .py_1()
                .rounded(theme.radius)
                .bg(theme.danger.opacity(0.1))
                .text_sm()
                .text_color(theme.danger)
                .child(error)
                .into_any_element()
        } else if self.saved && !dirty {
            h_flex()
                .gap_1p5()
                .text_sm()
                .text_color(theme.success)
                .child(Icon::new(PandoraIcon::Check).size_4())
                .child(t::hytale::server::settings_saved())
                .into_any_element()
        } else {
            div().into_any_element()
        };

        v_flex()
            .size_full()
            .child(
                div().flex_1().min_h_0().child(
                    v_flex()
                        .size_full()
                        .overflow_y_scrollbar()
                        .child(v_flex().w_full().max_w(px(720.0)).p_4().pb_8().child(content)),
                ),
            )
            .child(
                h_flex()
                    .px_4()
                    .py_3()
                    .gap_2()
                    .border_t_1()
                    .border_color(theme.border)
                    .child(div().flex_1().min_w_0().child(status))
                    .child(
                        Button::new("hytale-settings-revert")
                            .outline()
                            .label(t::server::properties::revert())
                            .disabled(self.saving || !(dirty || errors.any()))
                            .on_click(cx.listener(|this, _, window, cx| this.revert(window, cx))),
                    )
                    .child(
                        Button::new("hytale-settings-save")
                            .primary()
                            .label(t::common::save())
                            .loading(self.saving)
                            .disabled(!changed || self.saving)
                            .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                    ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{parse_address, parse_max_players, parse_port};

    #[test]
    fn ports_and_addresses_are_read_as_typed() {
        assert_eq!(parse_port(""), Ok(None));
        assert_eq!(parse_port(" 5599 "), Ok(Some(5599)));
        // The default isn't written out, so the server's own default applies
        assert_eq!(parse_port("5520"), Ok(None));
        for bad in ["0", "65536", "-1", "port"] {
            assert_eq!(parse_port(bad), Err(()), "{bad:?}");
        }

        assert_eq!(parse_address(""), Ok(None));
        assert_eq!(parse_address("192.168.1.20"), Ok(Some("192.168.1.20".parse().unwrap())));
        assert_eq!(parse_address("::1"), Ok(Some("::1".parse().unwrap())));
        assert_eq!(parse_address("[::1]"), Ok(Some("::1".parse().unwrap())));
        for bad in ["localhost", "192.168.1", "1.2.3.4:5520"] {
            assert_eq!(parse_address(bad), Err(()), "{bad:?}");
        }
    }

    #[test]
    fn player_limits_are_whole_numbers_from_one() {
        assert_eq!(parse_max_players("1"), Some(1));
        assert_eq!(parse_max_players(" 24 "), Some(24));
        assert_eq!(parse_max_players("2147483647"), Some(i32::MAX));
        for bad in ["", "0", "-3", "2.5", "2147483648", "lots"] {
            assert_eq!(parse_max_players(bad), None, "{bad:?}");
        }
    }
}
