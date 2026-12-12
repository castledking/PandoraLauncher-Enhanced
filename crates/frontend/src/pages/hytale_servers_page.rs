//! The Hytale workspace's Servers page: dedicated servers run from the official server files,
//! with their console. Hytale servers have their own records and IDs (see `backend::hytale`), so
//! nothing here touches a Minecraft instance.

use std::{
    net::IpAddr,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use bridge::{
    hytale::{
        DOWNLOADER_SUPPORTED, HytaleConfigRevision, HytaleDeviceCode, HytalePropertiesPatch, HytaleServerId,
        HytaleServerProperties, HytaleServerPropertiesFile, HytaleServerSettings, HytaleServerSummary, Patchline,
        ServerBackup, ServerPackage,
    },
    instance::InstanceStatus,
    message::{GameOutputMsg, MessageToBackend},
    modal_action::ModalAction,
};
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme, Disableable, Icon, Sizable, StyledExt, WindowExt,
    button::{Button, ButtonVariants},
    checkbox::Checkbox,
    h_flex,
    input::{Input, InputEvent, InputState, NumberInput, NumberInputEvent, StepAction},
    menu::{DropdownMenu, PopupMenuItem},
    switch::Switch,
    tooltip::Tooltip,
    v_flex,
};
use schema::{
    hytale,
    instance::{InstanceJvmBinaryConfiguration, InstanceJvmFlagsConfiguration, InstanceMemoryConfiguration},
};

use crate::{
    entity::DataEntities,
    game_output::{GameOutput, GameOutputRoot},
    icon::PandoraIcon,
    pages::{page::Page, servers_page::status_pill},
};

pub struct HytaleServersPage {
    data: DataEntities,
    selected: Option<HytaleServerId>,
    /// The console on screen, and which server it shows.
    console: Option<(HytaleServerId, Entity<GameOutputRoot>)>,
    /// Server requested by the attach task, and whether it was running on the last update.
    attached: Option<(HytaleServerId, bool)>,
    command_input: Entity<InputState>,
    /// The device code last put on the clipboard, and how, shown for [`COPIED_FOR`].
    copied: Option<(HytaleServerId, Arc<str>, CopiedFrom)>,
    countdown: Option<Task<()>>,
    _attach_task: Task<()>,
    _copied_task: Task<()>,
    _subscriptions: Vec<Subscription>,
}

/// How long "Copied!" stays up after a device code is copied.
const COPIED_FOR: Duration = Duration::from_secs(2);

/// What put a device code on the clipboard: clicking the code itself, or the button that also
/// opens Hytale's page.
#[derive(Clone, Copy, PartialEq, Eq)]
enum CopiedFrom {
    Code,
    OpenPage,
}

impl HytaleServersPage {
    pub fn new(data: &DataEntities, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let command_input =
            cx.new(|cx| InputState::new(window, cx).placeholder(t::hytale::server::command_placeholder()));
        let subscriptions = vec![
            cx.subscribe_in(&command_input, window, |this, _, event: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    this.submit(window, cx);
                }
            }),
            cx.observe_in(&data.hytale_servers, window, |this, _, window, cx| {
                this.sync(window, cx);
                cx.notify();
            }),
        ];

        let mut this = Self {
            data: data.clone(),
            selected: None,
            console: None,
            attached: None,
            command_input,
            copied: None,
            countdown: None,
            _attach_task: Task::ready(()),
            _copied_task: Task::ready(()),
            _subscriptions: subscriptions,
        };
        this.sync(window, cx);
        this
    }

    /// Puts a device code on the clipboard, so it can be pasted on Hytale's page.
    fn copy_code(&mut self, id: HytaleServerId, code: &Arc<str>, from: CopiedFrom, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(code.to_string()));
        self.copied = Some((id, code.clone(), from));
        self._copied_task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(COPIED_FOR).await;
            _ = this.update(cx, |this, cx| {
                this.copied = None;
                cx.notify();
            });
        });
        cx.notify();
    }

    /// How `code` was last copied, if it was just now.
    fn copied_from(&self, id: HytaleServerId, code: &str) -> Option<CopiedFrom> {
        self.copied
            .as_ref()
            .filter(|(copied_id, copied_code, _)| *copied_id == id && **copied_code == *code)
            .map(|(_, _, from)| *from)
    }

    /// The code to enter on Hytale's page, which copies itself when clicked, and a button that
    /// copies it and opens the page.
    fn render_device_code(&self, id: HytaleServerId, device: &HytaleDeviceCode, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let copied = self.copied_from(id, &device.code);
        let code = device.code.clone();

        let code_chip = h_flex()
            .id("hytale-device-code")
            .gap_1p5()
            .px_2()
            .py_0p5()
            .rounded(theme.radius)
            .cursor_pointer()
            .hover(|this| this.bg(theme.secondary))
            .font_semibold()
            .font_family("Roboto Mono")
            .child(SharedString::from(device.code.clone()))
            .child(
                Icon::new(if copied.is_some() {
                    PandoraIcon::Check
                } else {
                    PandoraIcon::Copy
                })
                .size_3p5()
                .text_color(if copied.is_some() {
                    theme.success
                } else {
                    theme.muted_foreground
                }),
            )
            .tooltip(|window, cx| Tooltip::new(t::hytale::server::device_copy()).build(window, cx))
            .on_click({
                let code = code.clone();
                cx.listener(move |this, _, _, cx| this.copy_code(id, &code, CopiedFrom::Code, cx))
            });

        let open_page = if copied == Some(CopiedFrom::OpenPage) {
            Button::new("hytale-device-page")
                .small()
                .icon(PandoraIcon::Check)
                .label(t::hytale::server::device_copied())
        } else {
            Button::new("hytale-device-page")
                .small()
                .icon(PandoraIcon::ExternalLink)
                .label(t::hytale::server::device_page())
        };
        let page = device.page.clone();
        let open_page = open_page
            // As wide as either label, so the code doesn't shift when "Copied!" replaces it
            .min_w(px(124.0))
            .tooltip(t::hytale::server::device_page_tooltip())
            // The page is one of Hytale's own (see `backend::hytale::auth`), and the code goes
            // on the clipboard rather than into its address
            .on_click(cx.listener(move |this, _, _, cx| {
                this.copy_code(id, &code, CopiedFrom::OpenPage, cx);
                cx.open_url(&page);
            }));

        h_flex()
            .gap_2()
            .px_2()
            .py_1()
            .rounded(theme.radius)
            .bg(theme.primary.opacity(0.08))
            .child(div().flex_1().min_w_0().text_xs().child(t::hytale::server::device_prompt()))
            .child(code_chip)
            .child(open_page)
    }

    fn servers(&self, cx: &App) -> Arc<[HytaleServerSummary]> {
        self.data.hytale_servers.read(cx).servers.clone()
    }

    fn selected_server(&self, cx: &App) -> Option<HytaleServerSummary> {
        let id = self.selected?;
        self.data.hytale_servers.read(cx).get(id).cloned()
    }

    fn select(&mut self, id: HytaleServerId, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected != Some(id) {
            self.selected = Some(id);
            self.sync(window, cx);
            cx.notify();
        }
    }

    /// Keeps a server selected and its console attached while it runs. A server that stops keeps
    /// its last session on screen until it starts again.
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let servers = self.servers(cx);
        // A single repaint timer for all visible countdowns. Only the backend starts processes.
        if !servers.iter().any(|server| server.retry_at.is_some()) {
            self.countdown = None;
        } else if self.countdown.is_none() {
            self.countdown = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(Duration::from_secs(1)).await;
                    if this.update(cx, |_, cx| cx.notify()).is_err() {
                        break;
                    }
                }
            }));
        }
        if !self.selected.is_some_and(|id| servers.iter().any(|server| server.id == id)) {
            self.selected = servers.first().map(|server| server.id);
        }
        let Some(server) = self.selected_server(cx) else {
            self.console = None;
            self.attached = None;
            self._attach_task = Task::ready(());
            return;
        };

        let running = matches!(server.status, InstanceStatus::Running | InstanceStatus::Stopping);
        let previous = self.attached.replace((server.id, running));
        if let Some((id, was_running)) = previous
            && id == server.id
        {
            // Keep the live subscription through shutdown for the last lines. A new
            // launch gets fresh scrollback, including the crash if it was a retry.
            if !running || was_running {
                return;
            }
        } else {
            self.console = None;
        }
        self.attach(server.id, running, window, cx);
    }

    fn attach(&mut self, id: HytaleServerId, running: bool, window: &mut Window, cx: &mut Context<Self>) {
        let (send, recv) = tokio::sync::oneshot::channel();
        self.data
            .backend_handle
            .send(MessageToBackend::SubscribeHytaleServerConsole { id, channel: send });

        self._attach_task = cx.spawn_in(window, async move |this, cx| {
            let Ok((history, mut live)) = recv.await else {
                return;
            };

            // Reopening a stopped server should still show its crash and any cancellation.
            if !running && history.is_empty() {
                return;
            }

            // GameOutput reads one receiver, so the scrollback goes in ahead of the live lines
            let (forward, receiver) = tokio::sync::mpsc::unbounded_channel::<GameOutputMsg>();
            for line in history {
                _ = forward.send(line);
            }

            _ = this.update_in(cx, |this, window, cx| {
                let game_output = cx.new(|cx| GameOutput::new(receiver, cx));
                let root = cx.new(|cx| GameOutputRoot::new(game_output, None, window, cx));
                this.console = Some((id, root));
                cx.notify();
            });

            while let Some(line) = live.recv().await {
                if forward.send(line).is_err() {
                    break;
                }
            }
        });
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(server) = self.selected_server(cx) else {
            return;
        };
        if server.status != InstanceStatus::Running {
            return;
        }
        let command = self.command_input.read(cx).value();
        let command = command.trim();
        if command.is_empty() {
            return;
        }
        // Sent as typed: Hytale's console syntax isn't assumed to match Minecraft's
        self.data.backend_handle.send(MessageToBackend::SendHytaleServerCommand {
            id: server.id,
            command: command.into(),
        });
        self.command_input.update(cx, |input, cx| input.set_value("", window, cx));
    }

    fn render_row(&self, server: &HytaleServerSummary, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let id = server.id;
        let selected = self.selected == Some(id);
        let backend_handle = self.data.backend_handle.clone();

        let subtitle: SharedString = if server.updating {
            t::hytale::server::updating().into()
        } else if !server.files_present {
            t::hytale::server::files_missing().into()
        } else if let Some(channel) = server.channel {
            t::hytale::server::downloaded(channel.name()).into()
        } else if let Some(from) = &server.configuration.imported_from {
            t::hytale::server::imported_from(&from.to_string_lossy()).into()
        } else {
            t::hytale::server::official_files().into()
        };

        let power = match server.status {
            InstanceStatus::NotRunning => Button::new(("hytale-start", id.0))
                .small()
                .success()
                .icon(PandoraIcon::Play)
                .label(t::server::action::start())
                .disabled(!server.files_present || server.updating)
                .on_click({
                    let backend_handle = backend_handle.clone();
                    move |_, window, cx| {
                        let modal_action = ModalAction::default();
                        backend_handle.send(MessageToBackend::StartHytaleServer {
                            id,
                            modal_action: modal_action.clone(),
                        });
                        crate::modals::generic::show_notification(
                            window,
                            cx,
                            t::hytale::server::start_error().into(),
                            modal_action,
                        );
                    }
                }),
            InstanceStatus::Launching => Button::new(("hytale-starting", id.0)).small().warning().label("…"),
            InstanceStatus::Running | InstanceStatus::Stopping => Button::new(("hytale-stop", id.0))
                .small()
                .danger()
                .icon(PandoraIcon::Close)
                .label(t::server::action::stop())
                .disabled(server.status == InstanceStatus::Stopping)
                .on_click({
                    let backend_handle = backend_handle.clone();
                    move |_, _, _| backend_handle.send(MessageToBackend::StopHytaleServer { id })
                }),
        };

        let folder = server.server_dir.clone();
        let name: SharedString = server.name.to_string().into();
        let stopped = server.status == InstanceStatus::NotRunning;

        h_flex()
            .id(("hytale-server", id.0))
            .w_full()
            .gap_3()
            .p_3()
            .rounded(theme.radius_lg)
            .border_1()
            .border_color(if selected { theme.primary } else { theme.border })
            .when(selected, |this| this.bg(theme.primary.opacity(0.06)))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, window, cx| this.select(id, window, cx)))
            .child(
                div()
                    .flex_shrink_0()
                    .size_10()
                    .rounded(theme.radius)
                    .bg(theme.secondary)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(Icon::new(PandoraIcon::Server).size_5()),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().font_semibold().truncate().child(name.clone()))
                    .child(
                        div()
                            .text_xs()
                            .truncate()
                            .text_color(if server.files_present {
                                theme.muted_foreground
                            } else {
                                theme.warning
                            })
                            .child(subtitle),
                    ),
            )
            .map(|row| {
                if let Some(retry_at) = server.retry_at {
                    let remaining = retry_at.saturating_duration_since(Instant::now()).as_secs_f32().ceil() as u64;
                    let backend_handle = self.data.backend_handle.clone();
                    row.child(
                        Button::new(("hytale-cancel-retry", id.0))
                            .small()
                            .warning()
                            .label(t::hytale::server::cancel_restart(&remaining.to_string()))
                            .on_click(move |_, _, _| {
                                backend_handle.send(MessageToBackend::CancelHytaleAutoRestart { id, retry_at });
                            }),
                    )
                } else {
                    row.child(status_pill(server.status, cx))
                }
            })
            .child(power)
            .when(server.status == InstanceStatus::Running, |this| {
                this.child(
                    Button::new(("hytale-restart", id.0))
                        .small()
                        .ghost()
                        .icon(PandoraIcon::RefreshCcw)
                        .tooltip(t::server::action::restart())
                        .on_click({
                            let backend_handle = backend_handle.clone();
                            move |_, window, cx| {
                                let modal_action = ModalAction::default();
                                backend_handle.send(MessageToBackend::RestartHytaleServer {
                                    id,
                                    modal_action: modal_action.clone(),
                                });
                                crate::modals::generic::show_notification(
                                    window,
                                    cx,
                                    t::server::action::restart().into(),
                                    modal_action,
                                );
                            }
                        }),
                )
            })
            .when(stopped, |row| {
                let backend = backend_handle.clone();
                let server = server.clone();
                row.child(
                    Button::new(("hytale-backups", id.0))
                        .small()
                        .ghost()
                        .icon(PandoraIcon::Archive)
                        .tooltip(t::hytale::server::backups())
                        .disabled(server.updating || server.retry_at.is_some())
                        .on_click(move |_, window, cx| open_backups(&backend, &server, window, cx)),
                )
            })
            .when(stopped && (DOWNLOADER_SUPPORTED || server.can_restore), |row| {
                let backend = backend_handle.clone();
                let server = server.clone();
                row.child(
                    Button::new(("hytale-package", id.0))
                        .small()
                        .ghost()
                        .icon(PandoraIcon::Download)
                        .tooltip(t::hytale::server::packages())
                        .disabled(server.updating || server.retry_at.is_some() || !server.files_present)
                        .on_click(move |_, window, cx| open_package_dialog(backend.clone(), &server, window, cx)),
                )
            })
            .child(
                Button::new(("hytale-mods", id.0))
                    .small()
                    .ghost()
                    .icon(PandoraIcon::Puzzle)
                    .tooltip(t::hytale::mods::title())
                    .disabled(!server.files_present)
                    .on_click({
                        let data = self.data.clone();
                        move |_, window, cx| crate::pages::hytale_mods::open_mods_dialog(&data, id, window, cx)
                    }),
            )
            .child(
                Button::new(("hytale-settings", id.0))
                    .disabled(server.updating)
                    .small()
                    .ghost()
                    .icon(PandoraIcon::Settings)
                    .tooltip(t::hytale::server::settings())
                    .on_click({
                        let data = self.data.clone();
                        move |_, window, cx| open_settings_dialog(&data, id, window, cx)
                    }),
            )
            .child(
                Button::new(("hytale-folder", id.0))
                    .small()
                    .ghost()
                    .icon(PandoraIcon::FolderOpen)
                    .tooltip(t::server::action::open_folder())
                    .on_click(move |_, window, cx| crate::open_folder(&folder, window, cx)),
            )
            .child(
                Button::new(("hytale-delete", id.0))
                    .small()
                    .ghost()
                    .icon(PandoraIcon::Trash2)
                    .tooltip(t::server::action::delete())
                    .disabled(!stopped || server.updating)
                    .on_click(move |_, window, cx| {
                        open_delete_dialog(id, name.clone(), backend_handle.clone(), window, cx)
                    }),
            )
    }

    fn server_account(&self, id: HytaleServerId, cx: &Context<Self>) -> impl IntoElement {
        let page = cx.entity();
        Button::new(("hytale-account", id.0))
            .small()
            .outline()
            .label(t::hytale::server::account())
            .icon(PandoraIcon::ChevronDown)
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, window, _| {
                let action = |label: &'static str, command: &'static str| {
                    PopupMenuItem::new(label).on_click(window.listener_for(&page, move |this, _, _, cx| {
                        let Some(server) = this.selected_server(cx) else { return };
                        if server.id == id && server.status == InstanceStatus::Running {
                            this.data.backend_handle.send(MessageToBackend::SendHytaleServerCommand {
                                id,
                                command: command.into(),
                            });
                        }
                    }))
                };
                menu.item(action(t::hytale::server::sign_in(), "/auth login device"))
                    .item(action(t::hytale::server::check_status(), "/auth status"))
                    .item(action(t::hytale::server::cancel_login(), "/auth cancel"))
                    .separator()
                    .item(action(t::hytale::server::check_storage(), "/auth persistence"))
                    .item(action(t::hytale::server::encrypted(), "/auth persistence Encrypted"))
                    .item(action(t::hytale::server::memory_only(), "/auth persistence Memory"))
            })
    }

    fn render_console(&self, server: &HytaleServerSummary, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let running = server.status == InstanceStatus::Running;

        let body = match &self.console {
            Some((id, root)) if *id == server.id => div().flex_1().min_h_0().child(root.clone()).into_any_element(),
            _ => div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .p_6()
                .text_sm()
                .text_color(theme.muted_foreground)
                .child(t::hytale::server::console_offline())
                .into_any_element(),
        };

        v_flex()
            .flex_1()
            .min_h_0()
            .gap_2()
            .child(
                h_flex()
                    .gap_2()
                    .child(div().flex_1().min_w_0().truncate().font_semibold().child(format!(
                        "{} · {}",
                        t::hytale::server::console(),
                        server.name
                    )))
                    .when(running, |row| row.child(self.server_account(server.id, cx))),
            )
            .when(running, |body| {
                if let Some(device) = &server.device_code {
                    body.child(self.render_device_code(server.id, device, cx))
                } else {
                    body.child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(t::hytale::server::sign_in_hint()),
                    )
                }
            })
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .rounded(theme.radius_lg)
                    .border_1()
                    .border_color(theme.border)
                    .overflow_hidden()
                    .child(body),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(div().flex_1().child(Input::new(&self.command_input).disabled(!running)))
                    .child(
                        Button::new("hytale-send")
                            .icon(PandoraIcon::ArrowRight)
                            .label(t::hytale::server::send())
                            .disabled(!running)
                            .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
                    ),
            )
    }
}

impl Page for HytaleServersPage {
    fn controls(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let data = self.data.clone();
        Button::new("hytale-add-server")
            .success()
            .icon(PandoraIcon::Plus)
            .label(t::hytale::server::add())
            .on_click(move |_, window, cx| open_add_dialog(&data, window, cx))
    }

    fn scrollable(&self, _cx: &App) -> bool {
        false
    }
}

impl Render for HytaleServersPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let servers = self.servers(cx);
        let Some(selected) = self.selected_server(cx) else {
            return render_empty_state(&self.data, cx).into_any_element();
        };

        let rows: Vec<_> = servers.iter().map(|server| self.render_row(server, cx).into_any_element()).collect();

        v_flex()
            .size_full()
            .p_4()
            .gap_4()
            .child(
                // As tall as the rows, up to 40% of the page, so the console gets the rest
                v_flex()
                    .id("hytale-server-rows")
                    .flex_shrink_0()
                    .max_h(relative(0.4))
                    .overflow_y_scroll()
                    .gap_2()
                    .children(rows),
            )
            .child(self.render_console(&selected, cx))
            .into_any_element()
    }
}

fn render_empty_state(data: &DataEntities, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let data = data.clone();
    div().size_full().flex().items_center().justify_center().p_8().child(
        v_flex()
            .max_w(px(460.0))
            .gap_4()
            .items_center()
            .child(
                div()
                    .size_16()
                    .rounded_xl()
                    .bg(theme.primary.opacity(0.12))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(Icon::new(PandoraIcon::Server).size_8().text_color(theme.primary)),
            )
            .child(div().text_xl().font_semibold().child(t::hytale::server::empty_title()))
            .child(
                div()
                    .text_sm()
                    .text_center()
                    .text_color(theme.muted_foreground)
                    .child(t::hytale::server::empty_desc()),
            )
            .child(
                Button::new("hytale-add-first")
                    .success()
                    .icon(PandoraIcon::Plus)
                    .label(t::hytale::server::add())
                    .on_click(move |_, window, cx| open_add_dialog(&data, window, cx)),
            ),
    )
}

fn open_delete_dialog(
    id: HytaleServerId,
    name: SharedString,
    backend_handle: bridge::handle::BackendHandle,
    window: &mut Window,
    cx: &mut App,
) {
    window.open_dialog(cx, move |dialog, _, cx| {
        let backend_handle = backend_handle.clone();
        dialog
            .title(SharedString::from(t::hytale::server::delete_title(&name)))
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(t::hytale::server::delete_desc()),
            )
            .footer(
                h_flex()
                    .w_full()
                    .gap_2()
                    .child(
                        Button::new("cancel")
                            .flex_1()
                            .label(t::common::cancel())
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("delete")
                            .flex_1()
                            .danger()
                            .icon(PandoraIcon::Trash2)
                            .label(t::server::action::delete())
                            .on_click(move |_, window, cx| {
                                backend_handle.send(MessageToBackend::DeleteHytaleServer { id });
                                window.close_dialog(cx);
                            }),
                    ),
            )
    });
}

fn manage_backup(
    backend: &bridge::handle::BackendHandle,
    id: HytaleServerId,
    operation: ServerBackup,
    window: &mut Window,
    cx: &mut App,
) {
    let action = ModalAction::default();
    backend.send(MessageToBackend::ManageHytaleBackup {
        id,
        operation,
        modal_action: action.clone(),
    });
    window.close_dialog(cx);
    crate::modals::generic::show_download_modal(
        window,
        cx,
        t::hytale::server::backups().into(),
        t::hytale::server::backup_error().into(),
        action,
    );
}

fn confirm_backup(
    backend: &bridge::handle::BackendHandle,
    id: HytaleServerId,
    operation: ServerBackup,
    time: SharedString,
    window: &mut Window,
    cx: &mut App,
) {
    let backend = backend.clone();
    let (title, description, label) = match operation {
        ServerBackup::Delete(_) => (
            t::hytale::server::delete_backup(&time),
            t::hytale::server::delete_backup_desc(),
            t::server::action::delete(),
        ),
        ServerBackup::Restore(_) => (
            t::hytale::server::restore_backup(&time),
            t::hytale::server::restore_backup_desc(),
            t::hytale::server::restore_data(),
        ),
        ServerBackup::Create => return,
    };
    window.close_dialog(cx);
    window.open_dialog(cx, move |dialog, _, cx| {
        let backend = backend.clone();
        dialog
            .title(SharedString::from(title.clone()))
            .child(div().text_sm().text_color(cx.theme().muted_foreground).child(description))
            .footer(
                h_flex()
                    .w_full()
                    .gap_2()
                    .child(
                        Button::new("cancel")
                            .flex_1()
                            .label(t::common::cancel())
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("confirm-backup")
                            .flex_1()
                            .danger()
                            .label(label)
                            .on_click(move |_, window, cx| manage_backup(&backend, id, operation, window, cx)),
                    ),
            )
    });
}

fn open_backups(
    backend: &bridge::handle::BackendHandle,
    server: &HytaleServerSummary,
    window: &mut Window,
    cx: &mut App,
) {
    let backend = backend.clone();
    let id = server.id;
    let snapshots = server.backups.clone();
    let name = server.name.clone();
    window.open_dialog(cx, move |dialog, window, cx| {
        let rows = snapshots
            .iter()
            .copied()
            .enumerate()
            .map(|(i, stamp)| {
                let time: SharedString = chrono::DateTime::from_timestamp_millis(stamp as i64)
                    .map(|date| date.with_timezone(&chrono::Local).format("%Y-%m-%d  %H:%M:%S").to_string())
                    .unwrap_or_else(|| stamp.to_string())
                    .into();
                let restore = backend.clone();
                let delete = backend.clone();
                let restored = time.clone();
                h_flex()
                    .gap_2()
                    .p_2()
                    .rounded(cx.theme().radius)
                    .bg(cx.theme().secondary)
                    .child(div().text_sm().flex_1().child(time.clone()))
                    .child(
                        Button::new(("restore-data", i))
                            .small()
                            .outline()
                            .label(t::hytale::server::restore_data())
                            .on_click(move |_, window, cx| {
                                confirm_backup(&restore, id, ServerBackup::Restore(stamp), restored.clone(), window, cx)
                            }),
                    )
                    .child(
                        Button::new(("delete-backup", i))
                            .small()
                            .ghost()
                            .icon(PandoraIcon::Trash2)
                            .tooltip(t::server::action::delete())
                            .on_click(move |_, window, cx| {
                                confirm_backup(&delete, id, ServerBackup::Delete(stamp), time.clone(), window, cx)
                            }),
                    )
            })
            .collect::<Vec<_>>();
        let backend = backend.clone();
        dialog
            .title(SharedString::from(t::hytale::server::backups_for(&name)))
            .w(px(510.0))
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(t::hytale::server::backups_desc()),
            )
            .child(
                v_flex()
                    .id("backup-list")
                    .gap_2()
                    .max_h(window.viewport_size().height * 0.38)
                    .overflow_y_scroll()
                    .when(rows.is_empty(), |list| {
                        list.child(div().p_3().text_sm().text_center().child(t::hytale::server::no_backups()))
                    })
                    .children(rows),
            )
            .footer(
                Button::new("create-backup")
                    .success()
                    .icon(PandoraIcon::Plus)
                    .label(t::hytale::server::create_backup())
                    .on_click(move |_, window, cx| manage_backup(&backend, id, ServerBackup::Create, window, cx)),
            )
    });
}

fn provision(backend: &bridge::handle::BackendHandle, package: ServerPackage, window: &mut Window, cx: &mut App) {
    let action = ModalAction::default();
    let title = match package {
        ServerPackage::Install { .. } => t::hytale::server::install(),
        ServerPackage::Update { .. } => t::hytale::server::packages(),
        ServerPackage::Restore { .. } => t::hytale::server::restore(),
    };
    backend.send(MessageToBackend::ProvisionHytaleServer {
        package,
        modal_action: action.clone(),
    });
    window.close_dialog(cx);
    crate::modals::generic::show_download_modal(
        window,
        cx,
        title.into(),
        t::hytale::server::package_error().into(),
        action,
    );
}

fn open_package_dialog(
    backend: bridge::handle::BackendHandle,
    server: &HytaleServerSummary,
    window: &mut Window,
    cx: &mut App,
) {
    let id = server.id;
    let name = server.name.clone();
    let can_restore = server.can_restore;
    window.open_dialog(cx, move |dialog, _, cx| {
        let choice = |key: &'static str, label: &'static str, package: ServerPackage| {
            let backend = backend.clone();
            Button::new(key)
                .label(label)
                .on_click(move |_, window, cx| provision(&backend, package.clone(), window, cx))
        };
        dialog
            .title(SharedString::from(t::hytale::server::update_title(&name)))
            .w(px(520.0))
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(t::hytale::server::update_desc()),
            )
            .when(DOWNLOADER_SUPPORTED, |dialog| {
                dialog.child(
                    h_flex()
                        .gap_2()
                        .child(
                            choice(
                                "release",
                                t::hytale::server::release(),
                                ServerPackage::Update {
                                    id,
                                    channel: Patchline::Release,
                                },
                            )
                            .flex_1()
                            .success(),
                        )
                        .child(
                            choice(
                                "preview",
                                t::hytale::server::pre_release(),
                                ServerPackage::Update {
                                    id,
                                    channel: Patchline::PreRelease,
                                },
                            )
                            .flex_1(),
                        ),
                )
            })
            .footer(
                h_flex()
                    .w_full()
                    .gap_2()
                    .when(can_restore, |row| {
                        row.child(
                            choice("restore", t::hytale::server::restore(), ServerPackage::Restore { id }).flex_1(),
                        )
                    })
                    .child(
                        Button::new("cancel")
                            .flex_1()
                            .label(t::common::cancel())
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    ),
            )
    });
}

/// Add from a detected install, a local folder or the official downloader.
struct AddServerState {
    backend_handle: bridge::handle::BackendHandle,
    name_input: Entity<InputState>,
    taken_names: Vec<String>,
    installs: Vec<PathBuf>,
    chosen_folder: Option<PathBuf>,
    source: Option<PathBuf>,
    download: Option<Patchline>,
    _find_task: Task<()>,
    _pick_task: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl AddServerState {
    fn name_error(&self, cx: &App) -> Option<&'static str> {
        let name = self.name_input.read(cx).value();
        let name = name.trim();
        if name.is_empty() {
            return Some("");
        }
        if !crate::is_valid_instance_name(name) {
            return Some(t::hytale::server::name_invalid());
        }
        if self.taken_names.iter().any(|taken| taken.eq_ignore_ascii_case(name)) {
            return Some(t::hytale::server::name_taken());
        }
        None
    }

    fn pick_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(t::hytale::server::pick_folder().into()),
        });
        self._pick_task = cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(mut paths))) = receiver.await else {
                return;
            };
            if paths.is_empty() {
                return;
            }
            let path = paths.swap_remove(0);
            _ = this.update(cx, |this, cx| {
                this.chosen_folder = Some(path.clone());
                this.source = Some(path);
                this.download = None;
                cx.notify();
            });
        });
    }

    fn render_source(&self, path: &PathBuf, label: SharedString, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let selected = self.download.is_none() && self.source.as_ref() == Some(path);
        let path_text: SharedString = path.to_string_lossy().into_owned().into();
        let chosen = path.clone();
        v_flex()
            .id(("hytale-source", index))
            .w_full()
            .px_3()
            .py_2()
            .rounded(theme.radius)
            .border_1()
            .border_color(if selected { theme.primary } else { theme.border })
            .when(selected, |this| this.bg(theme.primary.opacity(0.08)))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.source = Some(chosen.clone());
                this.download = None;
                cx.notify();
            }))
            .child(div().text_sm().font_medium().child(label))
            .child(div().text_xs().text_color(theme.muted_foreground).truncate().child(path_text))
            .into_any_element()
    }

    fn render(
        &mut self,
        dialog: gpui_component::dialog::Dialog,
        cx: &mut Context<Self>,
    ) -> gpui_component::dialog::Dialog {
        let theme = cx.theme().clone();
        let name_error = self.name_error(cx);

        let mut sources: Vec<AnyElement> = Vec::new();
        for (index, install) in self.installs.iter().enumerate() {
            let patchline = if install.components().any(|part| part.as_os_str() == "pre-release") {
                "pre-release"
            } else {
                "release"
            };
            let label = SharedString::from(t::hytale::server::official_install(patchline));
            sources.push(self.render_source(install, label, index, cx));
        }
        if let Some(folder) = self.chosen_folder.clone()
            && !self.installs.contains(&folder)
        {
            let label = SharedString::from(t::hytale::server::choose_folder().trim_end_matches('…').to_string());
            sources.push(self.render_source(&folder, label, self.installs.len(), cx));
        }

        let content = v_flex()
            .gap_4()
            .child(div().text_sm().text_color(theme.muted_foreground).child(t::hytale::server::add_desc()))
            .child(crate::labelled(
                t::hytale::server::name(),
                v_flex()
                    .gap_1()
                    .child(Input::new(&self.name_input))
                    .when_some(name_error.filter(|error| !error.is_empty()), |this, error| {
                        this.child(div().text_xs().text_color(theme.danger).child(error))
                    }),
            ))
            .child(crate::labelled(
                t::hytale::server::source(),
                v_flex()
                    .gap_2()
                    .when(self.installs.is_empty() && self.chosen_folder.is_none(), |this| {
                        this.child(
                            div().text_xs().text_color(theme.muted_foreground).child(t::hytale::server::no_install()),
                        )
                    })
                    .children(sources)
                    .child(
                        Button::new("hytale-choose-folder")
                            .small()
                            .outline()
                            .icon(PandoraIcon::FolderOpen)
                            .label(t::hytale::server::choose_folder())
                            .on_click(cx.listener(|this, _, window, cx| this.pick_folder(window, cx))),
                    ),
            ));

        let content = content.when(DOWNLOADER_SUPPORTED, |content| {
            let option = |key: &'static str, label: &'static str, channel: Patchline| {
                Button::new(key)
                    .small()
                    .flex_1()
                    .label(label)
                    .when(self.download == Some(channel), |b| b.primary())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.download = Some(channel);
                        cx.notify();
                    }))
            };
            content.child(
                v_flex()
                    .gap_2()
                    .child(div().text_sm().font_semibold().child(t::hytale::server::downloader()))
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(t::hytale::server::download_desc()),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .child(option("download-release", t::hytale::server::release(), Patchline::Release))
                            .child(option("download-preview", t::hytale::server::pre_release(), Patchline::PreRelease)),
                    ),
            )
        });
        let download = self.download;
        let can_add = name_error.is_none() && (self.source.is_some() || download.is_some());
        let backend_handle = self.backend_handle.clone();
        let name_input = self.name_input.clone();
        let source = self.source.clone();

        dialog
            .title(t::hytale::server::add_title())
            .w(px(520.0))
            .overlay_closable(false)
            .child(content)
            .footer(
                h_flex()
                    .w_full()
                    .gap_2()
                    .child(
                        Button::new("cancel")
                            .flex_1()
                            .label(t::common::cancel())
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("add")
                            .flex_1()
                            .success()
                            .icon(PandoraIcon::Server)
                            .label(if download.is_some() {
                                t::hytale::server::install()
                            } else {
                                t::hytale::server::add()
                            })
                            .disabled(!can_add)
                            .on_click(move |_, window, cx| {
                                let name = name_input.read(cx).value().trim().to_string();
                                if let Some(channel) = download {
                                    provision(
                                        &backend_handle,
                                        ServerPackage::Install {
                                            name: name.into(),
                                            channel,
                                        },
                                        window,
                                        cx,
                                    );
                                    return;
                                }
                                let Some(source) = source.clone() else {
                                    return;
                                };
                                let modal_action = ModalAction::default();
                                backend_handle.send(MessageToBackend::ImportHytaleServer {
                                    name: name.into(),
                                    source,
                                    modal_action: modal_action.clone(),
                                });
                                window.close_dialog(cx);
                                crate::modals::generic::show_notification(
                                    window,
                                    cx,
                                    t::hytale::server::add_error().into(),
                                    modal_action,
                                );
                            }),
                    ),
            )
    }
}

pub fn open_add_dialog(data: &DataEntities, window: &mut Window, cx: &mut App) {
    let taken_names: Vec<String> = data
        .hytale_servers
        .read(cx)
        .servers
        .iter()
        .map(|server| server.name.to_string())
        .collect();
    let default_name = unique_name(t::hytale::server::default_name(), &taken_names);
    let backend_handle = data.backend_handle.clone();

    let state = cx.new(|cx| {
        let name_input = cx.new(|cx| InputState::new(window, cx).default_value(default_name));
        let subscriptions = vec![cx.subscribe(&name_input, |_, _, _: &InputEvent, cx| cx.notify())];

        let (send, recv) = tokio::sync::oneshot::channel();
        backend_handle.send(MessageToBackend::FindHytaleInstalls { channel: send });
        let find_task = cx.spawn(async move |this, cx| {
            let Ok(installs) = recv.await else {
                return;
            };
            _ = this.update(cx, |this: &mut AddServerState, cx| {
                if this.source.is_none() {
                    this.source = installs.first().cloned();
                }
                this.installs = installs;
                cx.notify();
            });
        });

        AddServerState {
            backend_handle,
            name_input,
            taken_names,
            installs: Vec::new(),
            chosen_folder: None,
            source: None,
            download: None,
            _find_task: find_task,
            _pick_task: Task::ready(()),
            _subscriptions: subscriptions,
        }
    });

    window.open_dialog(cx, move |dialog, _, cx| cx.update_entity(&state, |state, cx| state.render(dialog, cx)));
}

/// Memory fields start here when a server has no limits set, as Minecraft servers' do.
const DEFAULT_MIN_MEMORY: u32 = 1024;
const DEFAULT_MAX_MEMORY: u32 = hytale::RECOMMENDED_MEMORY;

/// A server's settings being edited. Nothing is saved until Save, so a half-typed port or address
/// never reaches the record.
struct SettingsState {
    id: HytaleServerId,
    data: DataEntities,
    /// The other servers' names, which this one can't be renamed to.
    taken_names: Vec<String>,
    /// Whether the server files ship [`hytale::AOT_CACHE`], without which the switch does nothing.
    has_aot_cache: bool,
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
    /// The public details from the server's own `config.json`, read once the dialog is open.
    properties: PropertiesLoad,
    /// Whether they were read while the server was running: it writes the file again as it stops.
    properties_read_running: bool,
    public_name_input: Entity<InputState>,
    motd_input: Entity<InputState>,
    max_players_input: Entity<InputState>,
    saving: bool,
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

impl SettingsState {
    fn server(&self, cx: &App) -> Option<HytaleServerSummary> {
        self.data.hytale_servers.read(cx).get(self.id).cloned()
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
            } else if self.taken_names.iter().any(|taken| taken.eq_ignore_ascii_case(name)) {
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

    /// Sends what changed and keeps the dialog open until it's saved, so a refusal (a name taken
    /// meanwhile, a folder that can't be renamed, a config.json changed elsewhere) shows here
    /// rather than in a toast.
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

            _ = this.update_in(cx, |this, window, cx| {
                this.saving = false;
                window.close_dialog(cx);
            });
        });
    }

    fn render(
        &mut self,
        dialog: gpui_component::dialog::Dialog,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui_component::dialog::Dialog {
        let theme = cx.theme().clone();
        let Some(server) = self.server(cx) else {
            return dialog.title(t::hytale::server::settings());
        };
        let running = server.status != InstanceStatus::NotRunning;
        let errors = self.errors(running, &server.name, cx);
        let changed = !errors.any()
            && (self.properties_patch(running, cx).is_some()
                || self.settings(&server, cx) != HytaleServerSettings::of(server.name.clone(), &server.configuration));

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
                v_flex()
                    .child(div().font_semibold().child(title))
                    .child(div().text_xs().text_color(theme.muted_foreground).child(description)),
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
                    .child(v_flex().flex_1().min_w_0().child(div().text_sm().child(t::hytale::server::aot())).child(
                        div().text_xs().text_color(theme.muted_foreground).child(if self.has_aot_cache {
                            t::hytale::server::aot_desc()
                        } else {
                            t::hytale::server::aot_absent()
                        }),
                    ))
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
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(t::hytale::server::auto_restart_desc()),
                    ),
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

        dialog
            .title(SharedString::from(t::hytale::server::settings_title(&server.name)))
            .w(px(560.0))
            .max_h(window.viewport_size().height * 0.8)
            .overlay_closable(false)
            .child(content)
            .footer(
                // A refusal shows by the buttons, where it's seen however far the settings scroll
                v_flex()
                    .w_full()
                    .gap_2()
                    .when_some(self.save_error.clone(), |this, error| {
                        this.child(
                            div()
                                .p_2()
                                .rounded(theme.radius)
                                .bg(theme.danger.opacity(0.1))
                                .text_sm()
                                .text_color(theme.danger)
                                .child(error),
                        )
                    })
                    .child(
                        h_flex()
                            .w_full()
                            .gap_2()
                            .child(
                                Button::new("cancel")
                                    .flex_1()
                                    .label(t::common::cancel())
                                    .on_click(|_, window, cx| window.close_dialog(cx)),
                            )
                            .child(
                                Button::new("save")
                                    .flex_1()
                                    .primary()
                                    .label(t::common::save())
                                    .loading(self.saving)
                                    .disabled(!changed || self.saving)
                                    .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                            ),
                    ),
            )
    }
}

pub fn open_settings_dialog(data: &DataEntities, id: HytaleServerId, window: &mut Window, cx: &mut App) {
    let servers = data.hytale_servers.read(cx);
    let Some(server) = servers.get(id).cloned() else {
        return;
    };
    let taken_names: Vec<String> = servers
        .servers
        .iter()
        .filter(|other| other.id != id)
        .map(|other| other.name.to_string())
        .collect();
    let has_aot_cache = server.server_dir.join(hytale::AOT_CACHE).is_file();
    let configuration = server.configuration.clone();
    let data = data.clone();

    let state = cx.new(|cx| {
        // Unset memory shows as off, with the numbers the manual suggests ready for when it's on
        let memory = configuration.memory.unwrap_or(InstanceMemoryConfiguration {
            enabled: false,
            min: DEFAULT_MIN_MEMORY,
            max: DEFAULT_MAX_MEMORY,
        });
        let jvm_flags = configuration.jvm_flags.clone().unwrap_or_default();
        let jvm_binary = configuration.jvm_binary.clone().unwrap_or_default();

        let name_input = cx.new(|cx| InputState::new(window, cx).default_value(server.name.to_string()));
        let memory_min = cx.new(|cx| InputState::new(window, cx).default_value(memory.min.to_string()));
        let memory_max = cx.new(|cx| InputState::new(window, cx).default_value(memory.max.to_string()));
        let jvm_flags_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(t::server::settings::jvm_flags_placeholder())
                .default_value(jvm_flags.flags.to_string())
        });
        let port_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(hytale::DEFAULT_PORT.to_string())
                .default_value(configuration.port.map(|port| port.to_string()).unwrap_or_default())
        });
        let address_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(t::hytale::server::address_placeholder())
                .default_value(configuration.bind_address.map(|address| address.to_string()).unwrap_or_default())
        });
        // Filled in once the server's config.json has been read
        let public_name_input = cx.new(|cx| InputState::new(window, cx));
        let motd_input = cx.new(|cx| InputState::new(window, cx));
        let max_players_input = cx.new(|cx| InputState::new(window, cx));

        let mut subscriptions = vec![
            cx.subscribe_in(&memory_min, window, SettingsState::on_memory_step),
            cx.subscribe_in(&memory_max, window, SettingsState::on_memory_step),
            cx.subscribe_in(&max_players_input, window, SettingsState::on_players_step),
            cx.observe_in(&data.hytale_servers, window, |this, _, window, cx| this.on_servers_changed(window, cx)),
        ];
        for input in [
            &name_input,
            &public_name_input,
            &motd_input,
            &max_players_input,
            &memory_min,
            &memory_max,
            &jvm_flags_input,
            &port_input,
            &address_input,
        ] {
            subscriptions.push(cx.subscribe(input, |_, _, _: &InputEvent, cx| cx.notify()));
        }

        let mut state = SettingsState {
            id,
            data: data.clone(),
            taken_names,
            has_aot_cache,
            name_input,
            memory_enabled: memory.enabled,
            memory_min,
            memory_max,
            jvm_flags_enabled: jvm_flags.enabled,
            jvm_flags: jvm_flags_input,
            java_enabled: jvm_binary.enabled,
            java_options: None,
            java_path: jvm_binary.path.clone(),
            use_aot_cache: configuration.use_aot_cache,
            auto_restart: configuration.auto_restart,
            port_input,
            address_input,
            properties: PropertiesLoad::Loading,
            properties_read_running: false,
            public_name_input,
            motd_input,
            max_players_input,
            saving: false,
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
        state.load_properties(server.status != InstanceStatus::NotRunning, window, cx);
        state
    });

    window.open_dialog(cx, move |dialog, window, cx| {
        cx.update_entity(&state, |state, cx| state.render(dialog, window, cx))
    });
}

fn unique_name(base: &str, taken: &[String]) -> String {
    let free = |name: &str| !taken.iter().any(|taken| taken.eq_ignore_ascii_case(name));
    if free(base) {
        return base.to_string();
    }
    (2..).map(|n| format!("{base} ({n})")).find(|name| free(name)).unwrap()
}

#[cfg(test)]
mod tests {
    use super::{parse_address, parse_max_players, parse_port, unique_name};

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

    #[test]
    fn new_servers_get_a_free_name() {
        assert_eq!(unique_name("Hytale Server", &[]), "Hytale Server");
        let taken = vec!["hytale server".to_string(), "Hytale Server (2)".to_string()];
        assert_eq!(unique_name("Hytale Server", &taken), "Hytale Server (3)");
    }
}
