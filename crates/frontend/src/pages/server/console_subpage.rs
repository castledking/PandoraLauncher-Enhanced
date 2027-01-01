use bridge::{instance::InstanceStatus, message::GameOutputMsg};
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme, Disableable, Icon, Sizable, StyledExt,
    button::{Button, ButtonVariants},
    h_flex,
    input::{IndentInline, Input, InputEvent, InputState, OutdentInline},
    v_flex,
};
use schema::server::{clear_weather_command, set_day_command};

use crate::{
    game_output::{GameOutput, GameOutputRoot, GameOutputTarget},
    icon::PandoraIcon,
    pages::server::{
        complete::{Completer, common_start},
        server_ref::{ServerRef, Watched},
    },
};

/// Commands offered as one-click buttons, because they're the ones people reach for constantly.
/// Only the ones the server's Minecraft version has, in the form that version takes them.
fn quick_commands(version: &str) -> impl Iterator<Item = (&'static str, &'static str, PandoraIcon)> {
    [
        (Some("list"), t::server::console::quick_players(), PandoraIcon::Users),
        (Some("save-all"), t::server::console::quick_save(), PandoraIcon::HardDrive),
        (set_day_command(version), t::server::console::quick_day(), PandoraIcon::Sun),
        (
            clear_weather_command(version),
            t::server::console::quick_weather(),
            PandoraIcon::CloudSunRain,
        ),
    ]
    .into_iter()
    .filter_map(|(command, label, icon)| Some((command?, label, icon)))
}

/// How many completions are listed at once.
const COMPLETIONS_SHOWN: usize = 24;

pub struct ServerConsoleSubpage {
    server: ServerRef,
    output: Option<Entity<GameOutputRoot>>,
    /// Whether `output` is attached to the session that is running right now, as opposed to
    /// showing what was printed by a session that has since ended.
    attached: bool,
    command_input: Entity<InputState>,
    history: Vec<SharedString>,
    history_cursor: Option<usize>,
    completer: Completer,
    /// What the word being typed can become, while Tab is choosing among it.
    completions: Vec<String>,
    /// The one that's filled in.
    picked: Option<usize>,
    /// What's in the input because of that, to tell it from typing.
    filled: SharedString,
    _complete_task: Task<()>,
    _attach_task: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl ServerConsoleSubpage {
    pub fn new(server: ServerRef, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let command_input = cx.new(|cx| InputState::new(window, cx).placeholder(t::server::console::placeholder()));

        let subscriptions = vec![
            cx.subscribe_in(&command_input, window, |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { .. } => this.submit(window, cx),
                InputEvent::Change => this.on_typed(cx),
                _ => {},
            }),
            match server.watched() {
                Watched::Minecraft(instance) => cx.observe_in(&instance, window, |this, _, window, cx| {
                    this.sync_attachment(window, cx);
                    cx.notify();
                }),
                Watched::Horizon(state) => cx.observe_in(&state, window, |this, _, window, cx| {
                    this.sync_attachment(window, cx);
                    cx.notify();
                }),
            },
        ];

        let mut this = Self {
            server,
            output: None,
            attached: false,
            command_input,
            history: Vec::new(),
            history_cursor: None,
            completer: Completer::default(),
            completions: Vec::new(),
            picked: None,
            filled: SharedString::default(),
            _complete_task: Task::ready(()),
            _attach_task: Task::ready(()),
            _subscriptions: subscriptions,
        };
        this.sync_attachment(window, cx);
        this
    }

    fn is_running(&self, cx: &App) -> bool {
        matches!(self.server.status(cx), InstanceStatus::Running | InstanceStatus::Stopping)
    }

    /// Attaches to the server's output whenever it is running and we aren't already. When it
    /// stops, the last session's output is left on screen until the next start.
    fn sync_attachment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let running = self.is_running(cx);

        if !running {
            if self.attached && matches!(self.server, ServerRef::Horizon { .. }) {
                self._attach_task = Task::ready(());
            }
            self.attached = false;
            return;
        }
        if self.attached {
            return;
        }
        self.attached = true;
        // Its mods and players may be others than last time
        self.completer = Completer::default();

        let target = match &self.server {
            ServerRef::Minecraft { instance, backend, .. } => Some(GameOutputTarget {
                instance: Some(instance.clone()),
                backend_handle: backend.clone(),
            }),
            ServerRef::Horizon { .. } => None,
        };
        let console = self.server.clone().console();

        self._attach_task = cx.spawn_in(window, async move |this, cx| {
            let Some((history, mut live)) = console.await else {
                return;
            };

            // GameOutput takes a single receiver, so the scrollback is replayed into a fresh
            // channel ahead of the live lines
            let (forward, receiver) = tokio::sync::mpsc::unbounded_channel::<GameOutputMsg>();
            for line in history {
                _ = forward.send(line);
            }

            _ = this.update_in(cx, |this, window, cx| {
                let game_output = cx.new(|cx| GameOutput::new(receiver, cx));
                this.output = Some(cx.new(|cx| GameOutputRoot::new(game_output, target.clone(), window, cx)));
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
        let command = self.command_input.read(cx).value();
        let command = command.trim();
        if command.is_empty() || !self.is_running(cx) {
            return;
        }
        let command: SharedString = command.trim_start_matches('/').to_string().into();
        self.server.send_command(&command, window, cx);

        if self.history.last() != Some(&command) {
            self.history.push(command);
        }
        self.history_cursor = None;
        self.completions.clear();
        self.command_input.update(cx, |input, cx| input.set_value("", window, cx));
    }

    /// Tab fills in what the word being typed can become, and goes through it when there's a choice.
    fn complete(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_running(cx) {
            return;
        }
        if !self.completions.is_empty() {
            let count = self.completions.len();
            let next = match (self.picked, back) {
                (None, false) => 0,
                (None, true) => count - 1,
                (Some(index), false) => (index + 1) % count,
                (Some(index), true) => (index + count - 1) % count,
            };
            self.pick(next, window, cx);
            return;
        }
        let server = self.server.clone();
        let line = self.command_input.read(cx).value().to_string();
        self._complete_task = cx.spawn_in(window, async move |this, cx| {
            // The commands first, which say what else to ask about
            loop {
                let Ok(about) = this.update(cx, |this, _| this.completer.needs(&line)) else {
                    return;
                };
                let Some(about) = about else { break };
                if about.is_empty() {
                    let names = server.clone().names().await;
                    _ = this.update(cx, |this, _| this.completer.set_names(names));
                }
                let help = server.clone().help(about.clone(), cx).await;
                // Still starting, so it's asked again next time
                if about.is_empty() && help.is_empty() {
                    return;
                }
                _ = this.update(cx, |this, _| this.completer.set_help(about, help));
            }
            _ = this.update_in(cx, |this, window, cx| {
                // Something else has been typed while the server was asked
                if this.command_input.read(cx).value().as_str() != line {
                    return;
                }
                let found = this.completer.complete(&line);
                match found.as_slice() {
                    [] => {},
                    [only] => {
                        let line = format!("{} ", Completer::replaced(&line, only));
                        this.fill(line, window, cx);
                    },
                    several => {
                        let start = common_start(several);
                        let typed = line.rsplit([' ', '/']).next().unwrap_or_default();
                        if start.len() > typed.len() && start.starts_with(typed) {
                            this.fill(Completer::replaced(&line, start), window, cx);
                        }
                        this.completions = found;
                        this.picked = None;
                    },
                }
                cx.notify();
            });
        });
    }

    fn fill(&mut self, line: String, window: &mut Window, cx: &mut Context<Self>) {
        self.filled = line.into();
        let line = self.filled.clone();
        self.command_input.update(cx, |input, cx| {
            let end = line.len();
            input.set_value(line, window, cx);
            input.set_selected_range(end..end, cx);
        });
    }

    fn pick(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(word) = self.completions.get(index) else {
            return;
        };
        let line = Completer::replaced(&self.command_input.read(cx).value(), word);
        self.fill(line, window, cx);
        self.picked = Some(index);
        cx.notify();
    }

    /// Typing narrows down what there is to choose from, or ends the choice.
    fn on_typed(&mut self, cx: &mut Context<Self>) {
        let line = self.command_input.read(cx).value();
        if line == self.filled || self.completions.is_empty() {
            return;
        }
        self.completions = if self.completer.needs(&line).is_some() {
            Vec::new()
        } else {
            self.completer.complete(&line)
        };
        self.picked = None;
        cx.notify();
    }

    fn render_completions(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        if self.completions.is_empty() {
            return None;
        }
        let theme = cx.theme();
        // The one that's picked stays in view
        let first = self.picked.map_or(0, |picked| picked / COMPLETIONS_SHOWN * COMPLETIONS_SHOWN);
        let shown = self.completions.iter().enumerate().skip(first).take(COMPLETIONS_SHOWN);
        let more = self.completions.len().saturating_sub(first + COMPLETIONS_SHOWN);
        let words = shown.map(|(index, word)| {
            let picked = self.picked == Some(index);
            div()
                .id(("completion", index))
                .px_1p5()
                .rounded(theme.radius)
                .cursor_pointer()
                .map(|word| {
                    if picked {
                        word.bg(theme.primary.opacity(0.25))
                    } else {
                        word.bg(theme.secondary)
                    }
                })
                .child(SharedString::from(word.clone()))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.pick(index, window, cx);
                    this.command_input.update(cx, |input, cx| input.focus(window, cx));
                }))
        });
        Some(
            h_flex()
                .flex_wrap()
                .gap_1()
                .text_sm()
                .font_family("Roboto Mono")
                .children(words)
                .when(more > 0, |list| {
                    list.child(div().text_color(theme.muted_foreground).child(format!("+{more}")))
                }),
        )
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
        self.completions.clear();
        let value = next.map(|index| self.history[index].clone()).unwrap_or_default();
        self.command_input.update(cx, |input, cx| input.set_value(value, window, cx));
    }

    fn render_offline(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let server = self.server.clone();
        let eula_accepted = server.eula_accepted(cx);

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
                .children(crate::explained(
                    div()
                        .text_sm()
                        .text_center()
                        .text_color(theme.muted_foreground)
                        .child(t::server::console::offline_body()),
                    cx,
                ))
                .child(
                    Button::new("console-start")
                        .success()
                        .icon(PandoraIcon::Play)
                        .label(t::server::action::start())
                        .disabled(!eula_accepted)
                        .on_click(move |_, window, cx| server.start(window, cx)),
                ),
        )
    }
}

impl Render for ServerConsoleSubpage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let running = self.is_running(cx);
        let theme = cx.theme().clone();

        let output = match &self.output {
            Some(output) => div().size_full().child(output.clone()).into_any_element(),
            None => self.render_offline(cx).into_any_element(),
        };

        let version = self.server.version(cx);
        let quick_commands = h_flex().gap_1p5().flex_wrap().children(quick_commands(&version).enumerate().map(
            |(index, (command, label, icon))| {
                Button::new(("quick-command", index))
                    .xsmall()
                    .outline()
                    .icon(Icon::new(icon).size_3p5())
                    .label(label)
                    .disabled(!running)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.server.send_command(command, window, cx);
                    }))
            },
        ));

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
                    // Tab would go to the next input otherwise
                    .on_action(cx.listener(|this, _: &IndentInline, window, cx| this.complete(false, window, cx)))
                    .on_action(cx.listener(|this, _: &OutdentInline, window, cx| this.complete(true, window, cx)))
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
                Button::new("send-command")
                    .primary()
                    .icon(PandoraIcon::ArrowRight)
                    .label(t::server::console::send())
                    .when(!running, |button| button.text_color(theme.muted_foreground))
                    .disabled(!running)
                    .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
            );

        v_flex().size_full().child(div().flex_1().min_h_0().child(output)).child(
            v_flex()
                .gap_2()
                .p_3()
                .border_t_1()
                .border_color(theme.border)
                .child(quick_commands)
                .children(self.render_completions(cx))
                .child(input_row),
        )
    }
}
