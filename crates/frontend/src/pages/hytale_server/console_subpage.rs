//! A Hytale server's Console tab: its output, a command line, and signing the server in with a
//! device code. Laid out like a Minecraft server's console.

use std::{sync::Arc, time::Duration};

use bridge::{
    hytale::{HytaleDeviceCode, HytaleServerId, HytaleServerSummary},
    instance::InstanceStatus,
    message::{GameOutputMsg, MessageToBackend},
};
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme, Disableable, Icon, Sizable, StyledExt,
    button::{Button, ButtonVariants},
    h_flex,
    input::{Input, InputEvent, InputState},
    menu::{DropdownMenu, PopupMenuItem},
    tooltip::Tooltip,
    v_flex,
};

use crate::{
    entity::DataEntities,
    game_output::{GameOutput, GameOutputRoot},
    icon::PandoraIcon,
    pages::hytale_servers_page::start_server,
};

/// How long "Copied!" stays up after a device code is copied.
const COPIED_FOR: Duration = Duration::from_secs(2);

/// What put a device code on the clipboard: clicking the code itself, or the button that also
/// opens Hytale's page.
#[derive(Clone, Copy, PartialEq, Eq)]
enum CopiedFrom {
    Code,
    OpenPage,
}

pub struct HytaleConsoleSubpage {
    id: HytaleServerId,
    data: DataEntities,
    /// The output on screen: the session running now, or the last one until the next start.
    output: Option<Entity<GameOutputRoot>>,
    /// Whether the server was running when the attach task last looked.
    attached_running: Option<bool>,
    command_input: Entity<InputState>,
    history: Vec<SharedString>,
    history_cursor: Option<usize>,
    /// The device code last put on the clipboard, and how, shown for [`COPIED_FOR`].
    copied: Option<(Arc<str>, CopiedFrom)>,
    _attach_task: Task<()>,
    _copied_task: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl HytaleConsoleSubpage {
    pub fn new(id: HytaleServerId, data: &DataEntities, window: &mut Window, cx: &mut Context<Self>) -> Self {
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
            id,
            data: data.clone(),
            output: None,
            attached_running: None,
            command_input,
            history: Vec::new(),
            history_cursor: None,
            copied: None,
            _attach_task: Task::ready(()),
            _copied_task: Task::ready(()),
            _subscriptions: subscriptions,
        };
        this.sync(window, cx);
        this
    }

    fn server(&self, cx: &App) -> Option<HytaleServerSummary> {
        self.data.hytale_servers.read(cx).get(self.id).cloned()
    }

    fn is_running(&self, cx: &App) -> bool {
        self.server(cx).is_some_and(|server| server.status == InstanceStatus::Running)
    }

    /// Keeps the console attached while the server runs. A server that stops keeps its last
    /// session on screen until it starts again.
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(server) = self.server(cx) else {
            return;
        };
        let running = matches!(server.status, InstanceStatus::Running | InstanceStatus::Stopping);
        let was_running = self.attached_running.replace(running);
        // Keep the live subscription through shutdown for the last lines. A new launch gets fresh
        // scrollback, including the crash if it was a retry.
        if let Some(was_running) = was_running
            && (!running || was_running)
        {
            return;
        }
        self.attach(running, window, cx);
    }

    fn attach(&mut self, running: bool, window: &mut Window, cx: &mut Context<Self>) {
        let (send, recv) = tokio::sync::oneshot::channel();
        self.data.backend_handle.send(MessageToBackend::SubscribeHytaleServerConsole {
            id: self.id,
            channel: send,
        });

        self._attach_task = cx.spawn_in(window, async move |this, cx| {
            let Ok((history, mut live)) = recv.await else {
                return;
            };

            // Reopening a stopped server should still show its crash and any cancellation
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
                this.output = Some(cx.new(|cx| GameOutputRoot::new(game_output, None, window, cx)));
                cx.notify();
            });

            while let Some(line) = live.recv().await {
                if forward.send(line).is_err() {
                    break;
                }
            }
        });
    }

    fn send_command(&self, command: &str) {
        self.data.backend_handle.send(MessageToBackend::SendHytaleServerCommand {
            id: self.id,
            command: command.into(),
        });
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_running(cx) {
            return;
        }
        let command = self.command_input.read(cx).value();
        let command = command.trim();
        if command.is_empty() {
            return;
        }
        // Sent as typed: Hytale's console syntax isn't assumed to match Minecraft's
        self.send_command(command);
        let command = SharedString::from(command.to_owned());
        if self.history.last() != Some(&command) {
            self.history.push(command);
        }
        self.history_cursor = None;
        self.command_input.update(cx, |input, cx| input.set_value("", window, cx));
    }

    /// Up and down walk back through previously sent commands, like a terminal.
    fn step_history(&mut self, older: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.history.is_empty() {
            return;
        }
        let next = match (self.history_cursor, older) {
            (None, true) => Some(self.history.len() - 1),
            (None, false) => None,
            (Some(0), true) => Some(0),
            (Some(index), true) => Some(index - 1),
            (Some(index), false) if index + 1 < self.history.len() => Some(index + 1),
            (Some(_), false) => None,
        };
        self.history_cursor = next;
        let value = next.map(|index| self.history[index].clone()).unwrap_or_default();
        self.command_input.update(cx, |input, cx| input.set_value(value, window, cx));
    }

    /// Puts a device code on the clipboard, so it can be pasted on Hytale's page.
    fn copy_code(&mut self, code: &Arc<str>, from: CopiedFrom, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(code.to_string()));
        self.copied = Some((code.clone(), from));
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
    fn copied_from(&self, code: &str) -> Option<CopiedFrom> {
        self.copied
            .as_ref()
            .filter(|(copied_code, _)| **copied_code == *code)
            .map(|(_, from)| *from)
    }

    /// The code to enter on Hytale's page, which copies itself when clicked, and a button that
    /// copies it and opens the page.
    fn render_device_code(&self, device: &HytaleDeviceCode, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let copied = self.copied_from(&device.code);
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
                cx.listener(move |this, _, _, cx| this.copy_code(&code, CopiedFrom::Code, cx))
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
                this.copy_code(&code, CopiedFrom::OpenPage, cx);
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

    fn render_account_menu(&self, cx: &Context<Self>) -> impl IntoElement {
        let page = cx.entity();
        Button::new("hytale-account")
            .small()
            .outline()
            .label(t::hytale::server::account())
            .icon(PandoraIcon::ChevronDown)
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, window, _| {
                let action = |label: &'static str, command: &'static str| {
                    PopupMenuItem::new(label).on_click(window.listener_for(&page, move |this, _, _, cx| {
                        if this.is_running(cx) {
                            this.send_command(command);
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

    fn render_offline(&self, server: &HytaleServerSummary, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let id = self.id;
        let backend = self.data.backend_handle.clone();

        div().size_full().flex().items_center().justify_center().child(
            v_flex()
                .items_center()
                .gap_3()
                .max_w(px(360.0))
                .child(
                    div()
                        .size_12()
                        .rounded_full()
                        .bg(theme.secondary)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(Icon::new(PandoraIcon::SquareTerminal).size_6().text_color(theme.muted_foreground)),
                )
                .child(div().font_semibold().child(t::server::console::offline_title()))
                .child(
                    div()
                        .text_sm()
                        .text_center()
                        .text_color(theme.muted_foreground)
                        .child(t::hytale::server::console_offline()),
                )
                .child(
                    Button::new("hytale-console-start")
                        .success()
                        .icon(PandoraIcon::Play)
                        .label(t::server::action::start())
                        .disabled(
                            server.status != InstanceStatus::NotRunning || !server.files_present || server.updating,
                        )
                        .on_click(move |_, window, cx| start_server(id, &backend, window, cx)),
                ),
        )
    }
}

impl Render for HytaleConsoleSubpage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(server) = self.server(cx) else {
            return div().into_any_element();
        };
        let running = server.status == InstanceStatus::Running;
        let theme = cx.theme().clone();

        let output = match &self.output {
            Some(output) => div().size_full().child(output.clone()).into_any_element(),
            None => self.render_offline(&server, cx).into_any_element(),
        };

        let account = running.then(|| {
            let prompt = match &server.device_code {
                Some(device) => self.render_device_code(device, cx).flex_1().min_w_0().into_any_element(),
                None => div()
                    .flex_1()
                    .min_w_0()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(t::hytale::server::sign_in_hint())
                    .into_any_element(),
            };
            h_flex().gap_2().child(prompt).child(self.render_account_menu(cx))
        });

        let input_row = h_flex()
            .gap_2()
            .child(
                div()
                    .flex_shrink_0()
                    .font_family("Roboto Mono")
                    .text_color(if running { theme.success } else { theme.muted_foreground })
                    .child(">"),
            )
            .child(
                div()
                    .flex_1()
                    .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                        match event.keystroke.key.as_str() {
                            "up" => this.step_history(true, window, cx),
                            "down" => this.step_history(false, window, cx),
                            _ => return,
                        }
                        cx.stop_propagation();
                    }))
                    .child(Input::new(&self.command_input).disabled(!running)),
            )
            .child(
                Button::new("hytale-send")
                    .primary()
                    .icon(PandoraIcon::ArrowRight)
                    .label(t::hytale::server::send())
                    .when(!running, |button| button.text_color(theme.muted_foreground))
                    .disabled(!running)
                    .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
            );

        v_flex()
            .size_full()
            .child(div().flex_1().min_h_0().child(output))
            .child(
                v_flex()
                    .gap_2()
                    .p_3()
                    .border_t_1()
                    .border_color(theme.border)
                    .children(account)
                    .child(input_row),
            )
            .into_any_element()
    }
}
