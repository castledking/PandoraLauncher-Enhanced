//! The memory, JVM flags, arguments and environment something of Horizon's is started with, laid out
//! as in the settings of a Minecraft instance. Java is only there for the mods Skyline runs.
use bridge::horizon::{PlayOptions, ServerOptions, is_server};
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme, Disableable, Sizable,
    checkbox::Checkbox,
    h_flex,
    input::{Input, InputEvent, InputState, NumberInput, NumberInputEvent, StepAction, Textarea, TextareaState},
    v_flex,
};
use schema::instance::{InstanceJvmFlagsConfiguration, InstanceMemoryConfiguration};

use crate::{
    entity::DataEntities,
    icon::PandoraIcon,
    pages::server::settings_subpage::{DEFAULT_MAX_MEMORY, DEFAULT_MIN_MEMORY, card},
};

/// The most memory each of the JVMs that run Skyline's mods gets.
const MAX_MEMORY: &str = "HORIZON_RUNTIME_HEAP";
/// What every JVM takes more flags from.
const JVM_FLAGS: &str = "JAVA_TOOL_OPTIONS";

/// The variables typed in, with those the memory and flags are put in.
pub fn environment(
    typed: &str,
    memory: Option<InstanceMemoryConfiguration>,
    jvm_flags: Option<&InstanceJvmFlagsConfiguration>,
) -> String {
    let memory = memory.filter(|memory| memory.enabled && memory.max > 0);
    let flags = jvm_flags.filter(|flags| flags.enabled).map_or("", |flags| flags.flags.trim());
    // Preserve spaces inside quoted values. Only line breaks need to be flattened.
    let mut flags = flags.lines().map(str::trim).collect::<Vec<_>>().join(" ");
    let mut lines: Vec<String> = typed.lines().map(str::to_owned).collect();
    if let Some(memory) = memory {
        lines.push(format!("{MAX_MEMORY}={}M", memory.max));
        if memory.min > 0 {
            flags = format!("-Xms{}M {flags}", memory.min.min(memory.max));
        }
    }
    if !flags.is_empty() {
        lines.push(format!("{JVM_FLAGS}={}", flags.trim_end()));
    }
    lines.retain(|line| !line.trim().is_empty());
    lines.join("\n")
}

/// The other way around, for what was set somewhere else: the variables that aren't one of those,
/// and the memory and flags in them.
fn split(environment: &str) -> (String, Option<InstanceMemoryConfiguration>, Option<String>) {
    let (mut rest, mut max, mut flags) = (Vec::new(), None, None);
    for line in environment.lines() {
        match line.split_once('=') {
            Some((MAX_MEMORY, value)) if mebibytes(value).is_some_and(|n| n > 0) => max = mebibytes(value),
            Some((JVM_FLAGS, value)) if !value.trim().is_empty() => flags = Some(value),
            _ => rest.push(line),
        }
    }
    // Only a leading minimum alongside Skyline's heap belongs to the memory controls.
    // Other -Xms values are ordinary JVM flags and must survive unrelated edits.
    let memory = max.map(|max| {
        let mut min = 0;
        if let Some(value) = flags
            && let Some(first) = value.split_whitespace().next()
            && let Some(size) = first.strip_prefix("-Xms").and_then(mebibytes)
            && size > 0
            && size <= max
        {
            min = size;
            let other = value.trim_start()[first.len()..].trim_start();
            flags = (!other.is_empty()).then_some(other);
        }
        InstanceMemoryConfiguration {
            enabled: true,
            min,
            max,
        }
    });
    (rest.join("\n"), memory, flags.map(str::to_owned))
}

/// `6G` or `6144M` as a number of MiB.
fn mebibytes(size: &str) -> Option<u32> {
    let size = size.trim().to_uppercase();
    if let Some(amount) = size.strip_suffix('G') {
        amount.parse::<u32>().ok()?.checked_mul(1024)
    } else {
        size.strip_suffix('M')?.parse().ok()
    }
}

/// Something was changed, and is to be saved.
pub struct RuntimeChanged;

pub struct RuntimeSettings {
    memory_enabled: bool,
    memory_min: Entity<InputState>,
    memory_max: Entity<InputState>,
    jvm_flags_enabled: bool,
    jvm_flags: Entity<TextareaState>,
    arguments: Entity<InputState>,
    environment: Entity<TextareaState>,
    /// Shown as the settings of a server, which Minecraft's have a look of their own for.
    server: bool,
    of: String,
    data: DataEntities,
}

impl EventEmitter<RuntimeChanged> for RuntimeSettings {}

impl RuntimeSettings {
    /// `of` is the ID of the instance or server. `environment` has the memory and flags in it when they're on.
    pub fn new(
        arguments: String,
        environment: &str,
        memory: Option<InstanceMemoryConfiguration>,
        jvm_flags: Option<InstanceJvmFlagsConfiguration>,
        of: &str,
        data: &DataEntities,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let server = is_server(of);
        // Another version may not have Java
        cx.observe(&data.horizon, |_, _, cx| cx.notify()).detach();
        // Keep environment overrides visible as typed when there are no Java controls.
        let (typed, heap, flags) = if data.horizon.read(cx).runs_java_mods(of, cx) {
            split(environment)
        } else {
            (environment.to_owned(), None, None)
        };
        let mut memory = memory.unwrap_or(if server {
            InstanceMemoryConfiguration {
                enabled: false,
                min: DEFAULT_MIN_MEMORY,
                max: DEFAULT_MAX_MEMORY,
            }
        } else {
            Default::default()
        });
        memory.enabled = false;
        let memory = heap.unwrap_or(memory);
        let mut jvm_flags = jvm_flags.unwrap_or_default();
        jvm_flags.enabled = flags.is_some();
        if let Some(flags) = flags {
            jvm_flags.flags = flags.into();
        }

        let mut number = |value: u32| {
            let input = cx.new(|cx| InputState::new(window, cx).default_value(value.to_string()));
            cx.subscribe_in(&input, window, Self::on_step).detach();
            cx.subscribe(&input, Self::on_input).detach();
            input
        };
        let (memory_min, memory_max) = (number(memory.min), number(memory.max));
        let flags = jvm_flags.flags.to_string();
        let jvm_flags_input = cx.new(|cx| TextareaState::new(window, cx).auto_grow(1, 8).default_value(flags));
        cx.subscribe(&jvm_flags_input, Self::on_textarea).detach();
        let arguments = cx.new(|cx| InputState::new(window, cx).default_value(arguments));
        cx.subscribe(&arguments, Self::on_input).detach();
        let environment = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, 8)
                .placeholder("NAME=value")
                .default_value(typed)
        });
        cx.subscribe(&environment, Self::on_textarea).detach();
        Self {
            memory_enabled: memory.enabled,
            memory_min,
            memory_max,
            jvm_flags_enabled: jvm_flags.enabled,
            jvm_flags: jvm_flags_input,
            arguments,
            environment,
            server,
            of: of.to_owned(),
            data: data.clone(),
        }
    }

    fn on_input(&mut self, _: Entity<InputState>, event: &InputEvent, cx: &mut Context<Self>) {
        if matches!(event, InputEvent::Change) {
            cx.emit(RuntimeChanged);
        }
    }

    fn on_textarea(&mut self, _: Entity<TextareaState>, event: &InputEvent, cx: &mut Context<Self>) {
        if matches!(event, InputEvent::Change) {
            cx.emit(RuntimeChanged);
        }
    }

    fn on_step(
        &mut self,
        input: &Entity<InputState>,
        event: &NumberInputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let NumberInputEvent::Step(step) = event;
        let Ok(value) = input.read(cx).value().parse::<u32>() else {
            return;
        };
        let steps = value / 256;
        let steps = match step {
            StepAction::Decrement => steps.saturating_sub(1),
            StepAction::Increment => steps.saturating_add(1),
        };
        let value = steps.saturating_mul(256).max(128);
        input.update(cx, |input, cx| input.set_value(value.to_string(), window, cx));
        cx.emit(RuntimeChanged);
    }

    fn memory(&self, cx: &App) -> InstanceMemoryConfiguration {
        let number = |input: &Entity<InputState>| input.read(cx).value().parse().unwrap_or(0);
        InstanceMemoryConfiguration {
            enabled: self.memory_enabled,
            min: number(&self.memory_min),
            max: number(&self.memory_max),
        }
    }

    fn flags(&self, cx: &App) -> InstanceJvmFlagsConfiguration {
        InstanceJvmFlagsConfiguration {
            enabled: self.jvm_flags_enabled,
            flags: self.jvm_flags.read(cx).value().trim().into(),
        }
    }

    pub fn play_options(&self, sandbox: bool, no_network: bool, cx: &App) -> PlayOptions {
        PlayOptions {
            arguments: self.arguments.read(cx).value().trim().to_owned(),
            sandbox,
            no_network: sandbox && no_network,
            memory: Some(self.memory(cx)).filter(|memory| *memory != Default::default()),
            jvm_flags: Some(self.flags(cx)).filter(|flags| !flags.flags.is_empty()),
        }
    }

    pub fn server_options(&self, cx: &App) -> ServerOptions {
        let options = self.play_options(false, false, cx);
        ServerOptions {
            arguments: options.arguments,
            environment: self.environment.read(cx).value().to_string(),
            memory: options.memory,
            jvm_flags: options.jvm_flags,
            linked_instance: None,
        }
    }

    /// Everything that goes in the environment.
    pub fn whole_environment(&self, cx: &App) -> String {
        let typed = self.environment.read(cx).value();
        environment(&typed, Some(self.memory(cx)), Some(&self.flags(cx)))
    }
}

impl RuntimeSettings {
    fn render_server(&self, java: bool, cx: &mut Context<Self>) -> Div {
        let memory = java.then(|| {
            card(
                PandoraIcon::Cpu,
                t::server::settings::memory_title(),
                t::server::settings::memory_desc(),
                cx,
            )
            .child(
                Checkbox::new("memory-enabled")
                    .label(t::server::settings::memory_custom())
                    .checked(self.memory_enabled)
                    .on_click(cx.listener(|page, value: &bool, _, cx| {
                        page.memory_enabled = *value;
                        cx.emit(RuntimeChanged);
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
                                .disabled(!self.memory_enabled),
                        )
                        .flex_1(),
                    )
                    .child(
                        crate::labelled(
                            t::common::max(),
                            NumberInput::new(&self.memory_max)
                                .small()
                                .suffix(t::common::size::mib())
                                .disabled(!self.memory_enabled),
                        )
                        .flex_1(),
                    ),
            )
        });
        let flags = java.then(|| {
            card(
                PandoraIcon::CodeXml,
                t::server::settings::java_title(),
                t::horizon::servers::java_desc(),
                cx,
            )
            .child(
                Checkbox::new("jvm-flags-enabled")
                    .label(t::server::settings::jvm_flags())
                    .checked(self.jvm_flags_enabled)
                    .on_click(cx.listener(|page, value: &bool, _, cx| {
                        page.jvm_flags_enabled = *value;
                        cx.emit(RuntimeChanged);
                        cx.notify();
                    })),
            )
            .child(Textarea::new(&self.jvm_flags).disabled(!self.jvm_flags_enabled))
        });
        let start = card(
            PandoraIcon::SquareTerminal,
            t::horizon::servers::start_title(),
            t::horizon::servers::start_desc(),
            cx,
        )
        .child(crate::labelled(t::horizon::play_args(), Input::new(&self.arguments).small()))
        .child(crate::labelled(t::horizon::play_env(), Textarea::new(&self.environment)));
        v_flex().gap_4().children(memory).children(flags).child(start)
    }
}

fn hint(text: &'static str, cx: &App) -> Option<Div> {
    crate::explained(div().text_xs().text_color(cx.theme().muted_foreground).child(text), cx)
}

impl Render for RuntimeSettings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Without Skyline there's no Java for them
        let java = self.data.horizon.read(cx).runs_java_mods(&self.of, cx);
        if self.server {
            return self.render_server(java, cx);
        }
        v_flex()
            .gap_4()
            .when(java, |settings| {
                settings
                    .child(
                        v_flex()
                            .gap_1()
                            .child(
                                Checkbox::new("memory")
                                    .label(t::instance::memory())
                                    .checked(self.memory_enabled)
                                    .on_click(cx.listener(|page, value, _, cx| {
                                        page.memory_enabled = *value;
                                        cx.emit(RuntimeChanged);
                                        cx.notify();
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
                                                NumberInput::new(&self.memory_min)
                                                    .small()
                                                    .suffix(t::common::size::mib())
                                                    .disabled(!self.memory_enabled),
                                            )
                                            .child(
                                                NumberInput::new(&self.memory_max)
                                                    .small()
                                                    .suffix(t::common::size::mib())
                                                    .disabled(!self.memory_enabled),
                                            ),
                                    )
                                    .child(
                                        v_flex()
                                            .gap_1()
                                            .line_height(px(24.0))
                                            .child(t::common::min())
                                            .child(t::common::max()),
                                    ),
                            ),
                    )
                    .child(
                        v_flex()
                            .gap_1()
                            .child(
                                Checkbox::new("jvm_flags")
                                    .label(t::instance::jvm_flags())
                                    .checked(self.jvm_flags_enabled)
                                    .on_click(cx.listener(|page, value, _, cx| {
                                        page.jvm_flags_enabled = *value;
                                        cx.emit(RuntimeChanged);
                                        cx.notify();
                                    })),
                            )
                            .child(Textarea::new(&self.jvm_flags).disabled(!self.jvm_flags_enabled)),
                    )
            })
            .child(
                crate::labelled(t::horizon::play_args(), Input::new(&self.arguments))
                    .children(hint(t::horizon::play_args_hint(), cx)),
            )
            .child(
                crate::labelled(t::horizon::play_env(), Textarea::new(&self.environment))
                    .children(hint(t::horizon::play_env_hint(), cx)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{environment, split};
    use schema::instance::InstanceJvmFlagsConfiguration;

    #[test]
    fn horizon_external_flags_survive_without_a_managed_heap() {
        let (_, heap, flags) = split("JAVA_TOOL_OPTIONS=-Xms2G -Dname=\"a  b\"");
        assert_eq!(heap, None);
        assert_eq!(flags.as_deref(), Some("-Xms2G -Dname=\"a  b\""));
    }

    #[test]
    fn skyline_heap_and_quoted_flags_round_trip() {
        for text in [
            "A=1\nHORIZON_RUNTIME_HEAP=4096M",
            "A=1\nHORIZON_RUNTIME_HEAP=4096M\nJAVA_TOOL_OPTIONS=-Xms768M -Dname=\"a  b\"",
            "A=1\nHORIZON_RUNTIME_HEAP=4096M\nJAVA_TOOL_OPTIONS=-Xms768M",
        ] {
            let (typed, heap, flags) = split(text);
            let flags = flags.map(|flags| InstanceJvmFlagsConfiguration {
                enabled: true,
                flags: flags.into(),
            });
            assert_eq!(environment(&typed, heap, flags.as_ref()), text);
        }
    }
}
