use std::sync::Arc;

use bridge::instance::InstanceStatus;
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme, Disableable, Icon, Sizable, StyledExt,
    button::{Button, ButtonVariants},
    h_flex,
    input::{Input, InputEvent, InputState},
    menu::{DropdownMenu, PopupMenuItem},
    scroll::ScrollableElement,
    spinner::Spinner,
    switch::Switch,
    v_flex,
};
use schema::server::{ServerProperty, ServerPropertyKind, server_property_kind};

use crate::{icon::PandoraIcon, pages::server::server_ref::ServerRef};

/// Sections the editor groups keys into, so the ~60 keys of a modern `server.properties` aren't
/// one long undifferentiated list. Anything not listed lands in "Other".
const SECTIONS: &[(fn() -> &'static str, &[&str])] = &[
    (
        t::server::properties::section_general,
        &[
            "motd",
            "max-players",
            "white-list",
            "enforce-whitelist",
            "online-mode",
            "pvp",
            "hardcore",
            "difficulty",
            "gamemode",
            "force-gamemode",
            "allow-flight",
        ],
    ),
    (
        t::server::properties::section_world,
        &[
            "level-name",
            "level-seed",
            "level-type",
            "generator-settings",
            "generate-structures",
            "allow-nether",
            "spawn-monsters",
            "spawn-protection",
            "max-world-size",
            "view-distance",
            "simulation-distance",
        ],
    ),
    (
        t::server::properties::section_network,
        &[
            "server-ip",
            "server-port",
            "enable-status",
            "enable-query",
            "query.port",
            "enable-rcon",
            "rcon.port",
            "rcon.password",
            "network-compression-threshold",
            "prevent-proxy-connections",
            "rate-limit",
        ],
    ),
    (
        t::server::properties::section_resource_pack,
        &[
            "resource-pack",
            "resource-pack-sha1",
            "resource-pack-prompt",
            "resource-pack-id",
            "require-resource-pack",
        ],
    ),
];

/// The same for the settings Horizon's servers have, which are in sections of their own.
const HORIZON_SECTIONS: &[(fn() -> &'static str, &[&str])] = &[
    (
        t::server::properties::section_general,
        &[
            "server.motd",
            "server.max_players",
            "server.whitelist",
            "server.enforce_whitelist",
            "server.online_mode",
            "world.difficulty",
            "world.game_mode",
            "world.hardcore",
        ],
    ),
    (
        t::server::properties::section_world,
        &[
            "world.name",
            "world.seed",
            "world.level_type",
            "world.generator_settings",
            "world.generate_structures",
            "server.view_distance",
            "server.simulation_distance",
        ],
    ),
    (
        t::server::properties::section_network,
        &["server.bind", "server.port", "server.accept_older_clients"],
    ),
];

enum Field {
    Bool(bool),
    Input(Entity<InputState>),
    Choice(SharedString, &'static [&'static str]),
}

struct Row {
    key: Arc<str>,
    original: Arc<str>,
    field: Field,
}

enum LoadState {
    Loading,
    Failed(SharedString),
    Loaded,
}

pub struct ServerPropertiesSubpage {
    server: ServerRef,
    rows: Vec<Row>,
    /// Keys in the file the launcher has no widget for, which means they came from a different
    /// version of Minecraft. They're still shown, just listed rather than edited.
    state: LoadState,
    search: Entity<InputState>,
    saving: bool,
    _load_task: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl ServerPropertiesSubpage {
    pub fn new(server: ServerRef, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(t::server::properties::search()));
        let subscriptions = vec![cx.subscribe(&search, |_, _, _: &InputEvent, cx| cx.notify())];

        let mut this = Self {
            server,
            rows: Vec::new(),
            state: LoadState::Loading,
            search,
            saving: false,
            _load_task: Task::ready(()),
            _subscriptions: subscriptions,
        };
        this.reload(window, cx);
        this
    }

    fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.state = LoadState::Loading;
        let server = self.server.clone();
        self._load_task = cx.spawn_in(window, async move |this, cx| {
            let properties = server.properties(cx).await;
            _ = this.update_in(cx, |this, window, cx| {
                match properties {
                    Ok(properties) => {
                        this.rows = properties.into_iter().map(|property| make_row(property, window, cx)).collect();
                        this.state = LoadState::Loaded;
                    },
                    Err(message) => this.state = LoadState::Failed(message.into()),
                }
                cx.notify();
            });
        });
        cx.notify();
    }

    fn current_value(row: &Row, cx: &App) -> Arc<str> {
        match &row.field {
            Field::Bool(value) => if *value { "true" } else { "false" }.into(),
            Field::Input(input) => input.read(cx).value().as_str().into(),
            Field::Choice(value, _) => value.as_str().into(),
        }
    }

    fn changed_count(&self, cx: &App) -> usize {
        self.rows.iter().filter(|row| Self::current_value(row, cx) != row.original).count()
    }

    /// Saves what was changed here and nothing else. The page also shows settings the file doesn't
    /// have, which aren't the launcher's to add, and the server may have changed others since they
    /// were loaded, as `whitelist off` does.
    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        let properties: Arc<[ServerProperty]> = self
            .rows
            .iter()
            .filter_map(|row| {
                let value = Self::current_value(row, cx);
                (value != row.original).then(|| ServerProperty {
                    key: row.key.clone(),
                    value,
                })
            })
            .collect();
        if properties.is_empty() {
            return;
        }
        self.saving = true;
        let answer = self.server.set_properties(properties.clone(), cx);
        cx.spawn_in(window, async move |page, cx| {
            let result = answer.await;
            _ = page.update_in(cx, |page, window, cx| {
                page.saving = false;
                match result {
                    Ok(()) => {
                        // Any edits made while waiting still need to be saved.
                        for row in &mut page.rows {
                            if let Some(saved) = properties.iter().find(|property| property.key == row.key) {
                                row.original = saved.value.clone();
                            }
                        }
                    },
                    Err(error) => crate::entity::horizon::show_error(&error, window, cx),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn revert(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for row in &mut self.rows {
            match &mut row.field {
                Field::Bool(value) => *value = &*row.original == "true",
                Field::Input(input) => {
                    let original = row.original.clone();
                    input.update(cx, |input, cx| input.set_value(original.to_string(), window, cx));
                },
                Field::Choice(value, _) => *value = row.original.to_string().into(),
            }
        }
        cx.notify();
    }

    fn render_row(&self, index: usize, row: &Row, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let changed = Self::current_value(row, cx) != row.original;

        let widget = match &row.field {
            Field::Bool(value) => Switch::new(("prop-switch", index))
                .checked(*value)
                .on_click(cx.listener(move |this, checked: &bool, _, cx| {
                    if let Some(Row {
                        field: Field::Bool(value),
                        ..
                    }) = this.rows.get_mut(index)
                    {
                        *value = *checked;
                        cx.notify();
                    }
                }))
                .into_any_element(),
            Field::Input(input) => Input::new(input).small().into_any_element(),
            Field::Choice(value, choices) => {
                let choices = *choices;
                Button::new(("prop-choice", index))
                    .small()
                    .outline()
                    .label(value.clone())
                    .icon(PandoraIcon::ChevronDown)
                    .dropdown_menu({
                        let entity = cx.entity();
                        move |mut menu, _, _| {
                            for choice in choices {
                                let entity = entity.clone();
                                menu = menu.item(PopupMenuItem::new(*choice).on_click(move |_, _, cx| {
                                    entity.update(cx, |this, cx| {
                                        if let Some(Row {
                                            field: Field::Choice(value, _),
                                            ..
                                        }) = this.rows.get_mut(index)
                                        {
                                            *value = (*choice).into();
                                            cx.notify();
                                        }
                                    });
                                }));
                            }
                            menu
                        }
                    })
                    .into_any_element()
            },
        };

        h_flex()
            .w_full()
            .gap_4()
            .px_3()
            .py_2()
            .rounded(theme.radius)
            .when(changed, |this| this.bg(theme.primary.opacity(0.06)))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        h_flex()
                            .gap_1p5()
                            .child(div().text_sm().font_medium().child(pretty_key(&row.key)))
                            .when(changed, |this| this.child(div().size_1p5().rounded_full().bg(theme.primary))),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_family("Roboto Mono")
                            .text_color(theme.muted_foreground)
                            .child(row.key.to_string()),
                    ),
            )
            .child(h_flex().w(px(240.0)).flex_shrink_0().justify_end().child(widget))
            .into_any_element()
    }

    fn render_empty(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let server = self.server.clone();
        let offline = server.status(cx) == InstanceStatus::NotRunning;

        div().size_full().flex().items_center().justify_center().child(
            v_flex()
                .items_center()
                .gap_3()
                .max_w(px(380.0))
                .child(Icon::new(PandoraIcon::SlidersVertical).size_8().text_color(theme.muted_foreground))
                .child(div().font_semibold().child(t::server::properties::empty_title()))
                .child(
                    div()
                        .text_sm()
                        .text_center()
                        .text_color(theme.muted_foreground)
                        .child(t::server::properties::empty_body()),
                )
                .when(offline, |this| {
                    this.child(
                        Button::new("properties-start")
                            .success()
                            .icon(PandoraIcon::Play)
                            .label(t::server::action::start())
                            .on_click(move |_, window, cx| server.start(window, cx)),
                    )
                }),
        )
    }
}

impl Render for ServerPropertiesSubpage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let LoadState::Loading = self.state {
            return div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .child(Spinner::new())
                .into_any_element();
        }
        if let LoadState::Failed(message) = &self.state {
            return v_flex()
                .size_full()
                .gap_3()
                .items_center()
                .justify_center()
                .child(div().max_w(px(440.)).text_sm().text_center().child(message.clone()))
                .child(
                    Button::new("retry-properties")
                        .small()
                        .label(t::server::properties::reload())
                        .on_click(cx.listener(|this, _, window, cx| this.reload(window, cx))),
                )
                .into_any_element();
        }
        if self.rows.is_empty() {
            return self.render_empty(cx).into_any_element();
        }

        let theme = cx.theme().clone();
        let query = self.search.read(cx).value().to_lowercase();
        let changed = self.changed_count(cx);
        let running = self.server.status(cx) == InstanceStatus::Running;

        let matches = |row: &Row| {
            query.is_empty()
                || row.key.to_lowercase().contains(&query)
                || pretty_key(&row.key).to_lowercase().contains(&query)
        };

        let known = match self.server {
            ServerRef::Minecraft { .. } => SECTIONS,
            ServerRef::Horizon { .. } => HORIZON_SECTIONS,
        };
        let mut sections: Vec<(&'static str, Vec<usize>)> =
            known.iter().map(|(title, _)| (title(), Vec::new())).collect();
        let mut other = Vec::new();
        for (index, row) in self.rows.iter().enumerate() {
            if !matches(row) {
                continue;
            }
            match known.iter().position(|(_, keys)| keys.contains(&&*row.key)) {
                Some(section) => sections[section].1.push(index),
                None => other.push(index),
            }
        }
        // Keep each section in the order the keys are listed above, not file order
        for (section, (_, keys)) in sections.iter_mut().zip(known) {
            section.1.sort_by_key(|index| keys.iter().position(|key| *key == &*self.rows[*index].key));
        }
        other.sort_by(|a, b| self.rows[*a].key.cmp(&self.rows[*b].key));
        sections.push((t::server::properties::section_other(), other));

        let mut body = v_flex().gap_5().p_4();
        let mut any = false;
        for (title, indices) in sections {
            if indices.is_empty() {
                continue;
            }
            any = true;
            body = body.child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .px_3()
                            .text_xs()
                            .font_semibold()
                            .text_color(theme.muted_foreground)
                            .child(title.to_uppercase()),
                    )
                    .child(v_flex().p_1().rounded(theme.radius_lg).border_1().border_color(theme.border).children({
                        let mut rows = Vec::with_capacity(indices.len());
                        for index in indices {
                            rows.push(self.render_row(index, &self.rows[index], cx));
                        }
                        rows
                    })),
            );
        }
        if !any {
            body = body.child(
                div()
                    .p_4()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(t::server::properties::no_match()),
            );
        }

        let toolbar = h_flex()
            .gap_2()
            .px_4()
            .py_2()
            .border_b_1()
            .border_color(theme.border)
            .child(
                div()
                    .w(px(280.0))
                    .child(Input::new(&self.search).small().prefix(Icon::new(PandoraIcon::Search).size_4())),
            )
            .child(div().flex_1())
            .when(running && changed > 0, |this| {
                this.child(div().text_xs().text_color(theme.warning).child(t::server::properties::restart_needed()))
            })
            .child(
                Button::new("reload-properties")
                    .small()
                    .ghost()
                    .icon(PandoraIcon::RefreshCcw)
                    .disabled(self.saving)
                    .tooltip(t::server::properties::reload())
                    .on_click(cx.listener(|this, _, window, cx| this.reload(window, cx))),
            )
            .child(
                Button::new("revert-properties")
                    .small()
                    .outline()
                    .label(t::server::properties::revert())
                    .disabled(self.saving || changed == 0)
                    .on_click(cx.listener(|this, _, window, cx| this.revert(window, cx))),
            )
            .child(
                Button::new("save-properties")
                    .small()
                    .success()
                    .label(if changed == 0 {
                        t::server::properties::saved().to_string()
                    } else {
                        t::server::properties::save(changed)
                    })
                    .disabled(self.saving || changed == 0)
                    .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
            );

        v_flex()
            .size_full()
            .child(toolbar)
            .child(div().flex_1().min_h_0().overflow_y_scrollbar().child(body))
            .into_any_element()
    }
}

fn make_row(property: ServerProperty, window: &mut Window, cx: &mut Context<ServerPropertiesSubpage>) -> Row {
    let kind = match &*property.key {
        "world.game_mode" => ServerPropertyKind::Choice(&["survival", "creative", "adventure", "spectator"]),
        "world.difficulty" => ServerPropertyKind::Choice(&["peaceful", "easy", "normal", "hard"]),
        // Horizon's own are named after their section, and say what they are by their value
        key if key.contains('.') && matches!(&*property.value, "true" | "false") => ServerPropertyKind::Bool,
        key => server_property_kind(key),
    };
    let field = match kind {
        ServerPropertyKind::Bool => Field::Bool(&*property.value == "true"),
        ServerPropertyKind::Choice(choices) => Field::Choice(property.value.to_string().into(), choices),
        ServerPropertyKind::Integer { .. } | ServerPropertyKind::Text => {
            let value = property.value.to_string();
            let input = cx.new(|cx| InputState::new(window, cx).default_value(value));
            cx.subscribe(&input, |_, _, _: &InputEvent, cx| cx.notify()).detach();
            Field::Input(input)
        },
    };
    Row {
        key: property.key.clone(),
        original: property.value,
        field,
    }
}

/// `max-players` → "Max players", `rcon.port` → "RCON port", `pvp` → "PvP".
fn pretty_key(key: &str) -> String {
    let key = ["server.", "world."].iter().find_map(|section| key.strip_prefix(section)).unwrap_or(key);
    let words =
        key.split(['-', '.', '_'])
            .filter(|word| !word.is_empty())
            .enumerate()
            .map(|(index, word)| match word {
                "pvp" => "PvP".to_string(),
                "motd" => "MOTD".to_string(),
                "ip" => "IP".to_string(),
                "id" => "ID".to_string(),
                "rcon" => "RCON".to_string(),
                "jmx" => "JMX".to_string(),
                "sha1" => "SHA-1".to_string(),
                _ if index == 0 => {
                    let mut chars = word.chars();
                    chars.next().map(|first| first.to_uppercase().chain(chars).collect()).unwrap_or_default()
                },
                _ => word.to_string(),
            });
    words.collect::<Vec<_>>().join(" ")
}
