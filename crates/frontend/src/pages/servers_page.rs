use bridge::{
    handle::BackendHandle,
    instance::{InstanceID, InstanceStatus},
    message::MessageToBackend,
    modal_action::ModalAction,
};
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme, Icon, IndexPath, Sizable, StyledExt,
    button::{Button, ButtonVariants},
    h_flex,
    select::{Select, SelectEvent, SelectState},
    table::TableState,
    v_flex,
};
use schema::game::InstanceKind;
use schema::server::{ServerConfiguration, ServerPlatform};
use strum::IntoEnumIterator;

use crate::{
    component::{
        glass::glass_card,
        instance_identity::{editable_icon, editable_name},
        instance_list::{InstanceList, card_corner},
        named_dropdown::{NamedDropdown, NamedDropdownItem},
        welcome::Welcome,
    },
    entity::{DataEntities, instance::InstanceEntry},
    icon::PandoraIcon,
    interface_config::{InterfaceConfig, ViewMode},
    pages::page::Page,
    root, ui,
};

pub struct ServersPage {
    server_table: Entity<TableState<InstanceList>>,
    view_dropdown: Entity<SelectState<NamedDropdown<ViewMode>>>,
}

impl ServersPage {
    pub fn new(data: &DataEntities, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let server_table = InstanceList::create_table(InstanceKind::DedicatedServer, data, window, cx);
        cx.observe(&server_table, |_, _, cx| cx.notify()).detach();
        let view_dropdown = cx.new(|cx| {
            let items = ViewMode::iter()
                .map(|view| NamedDropdownItem {
                    name: view.name(),
                    item: view,
                })
                .collect::<Vec<_>>();
            let current_view = InterfaceConfig::get(cx).servers_view_mode;
            let row = items.iter().position(|v| v.item == current_view).unwrap_or(0);
            SelectState::new(NamedDropdown::new(items), Some(IndexPath::new(row)), window, cx)
        });
        cx.subscribe(&view_dropdown, |_, _, event: &SelectEvent<NamedDropdown<ViewMode>>, cx| {
            let SelectEvent::Confirm(Some(view)) = event else {
                return;
            };
            InterfaceConfig::get_mut(cx).servers_view_mode = *view;
            cx.notify();
        })
        .detach();

        Self {
            server_table,
            view_dropdown,
        }
    }

    fn open_create(&self, window: &mut Window, cx: &mut App) {
        InstanceList::open_create(&self.server_table, window, cx);
    }
}

impl Page for ServersPage {
    fn controls(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let create_server = Button::new("create_server")
            .success()
            .icon(PandoraIcon::Plus)
            .label(t::server::create::title())
            .on_click(cx.listener(|this, _, window, cx| this.open_create(window, cx)));

        let (total, running) = self.server_table.read(cx).delegate().summary();
        let summary = (total > 0).then(|| t::server::list::summary(total, running));
        Some(list_controls([create_server.into_any_element()], &self.view_dropdown, summary, cx).into_any_element())
    }

    fn on_glass(&self, cx: &App) -> bool {
        !self.scrollable(cx) || crate::component::glass::has_background(cx)
    }

    fn scrollable(&self, cx: &App) -> bool {
        InterfaceConfig::get(cx).servers_view_mode == ViewMode::Cards
            || self.server_table.read(cx).delegate().show_empty_state(cx)
    }
}

impl Render for ServersPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = InterfaceConfig::get(cx).servers_view_mode;
        let background = || InstanceList::creation_background(&self.server_table, px(0.));
        if self.server_table.read(cx).delegate().show_empty_state(cx) {
            return div()
                .relative()
                .w_full()
                .min_h_full()
                .flex_shrink_0()
                .child(background())
                .child(render_empty_state(cx))
                .into_any_element();
        }

        match view {
            ViewMode::Cards => {
                let cards = self.server_table.update(cx, |table, cx| table.delegate().render_cards(cx));

                v_flex()
                    .relative()
                    .w_full()
                    .min_h_full()
                    .flex_shrink_0()
                    .p_4()
                    .child(background())
                    .child(cards)
                    .into_any_element()
            },
            view => InstanceList::render_table(&self.server_table, view, cx),
        }
    }
}

/// The buttons of a page with cards or a list, with the choice between those, and what's in it.
pub(crate) fn list_controls(
    buttons: impl IntoIterator<Item = AnyElement>,
    view: &Entity<SelectState<NamedDropdown<ViewMode>>>,
    summary: Option<String>,
    cx: &App,
) -> impl IntoElement {
    h_flex()
        .flex_1()
        .min_w_0()
        .gap_3()
        .children(buttons)
        // On its own it would take all of the space that's left
        .child(div().child(Select::new(view).title_prefix(format!("{}: ", t::instance::view_mode()))))
        // Cards are dragged as they are
        .children(
            view.read(cx)
                .selected_value()
                .is_some_and(|view| *view != ViewMode::Cards)
                .then(|| crate::component::list_order::edit_button(cx)),
        )
        .children(summary.map(|summary| {
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_right()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(summary)
        }))
}

fn render_empty_state(cx: &mut Context<ServersPage>) -> impl IntoElement {
    Welcome::new(
        Icon::new(PandoraIcon::Server).size_8(),
        t::server::list::empty_title(),
        t::server::list::empty_body(),
    )
    .feature(
        PandoraIcon::SquareTerminal,
        t::server::list::feature_console(),
        t::server::list::feature_console_desc(),
    )
    .feature(
        PandoraIcon::Puzzle,
        t::server::list::feature_content(),
        t::server::list::feature_content_desc(),
    )
    .feature(
        PandoraIcon::RefreshCcw,
        t::server::list::feature_sync(),
        t::server::list::feature_sync_desc(),
    )
    .action(
        Button::new("create_first_server")
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .success()
            .large()
            .icon(PandoraIcon::Plus)
            .label(t::server::list::create_first())
            .on_click(cx.listener(|this, _, window, cx| this.open_create(window, cx))),
    )
}

pub fn platform_icon(platform: ServerPlatform) -> PandoraIcon {
    match platform {
        ServerPlatform::Vanilla => PandoraIcon::Box,
        ServerPlatform::Pumpkin => PandoraIcon::SquareTerminal,
        ServerPlatform::Poseidon | ServerPlatform::PoseidonV2 | ServerPlatform::UberBukkit => PandoraIcon::Waves,
        ServerPlatform::Paper => PandoraIcon::Feather,
        ServerPlatform::Purpur => PandoraIcon::Zap,
        ServerPlatform::Sugarcane | ServerPlatform::SugarcaneCanvas => PandoraIcon::Sugarcane,
        ServerPlatform::Babric | ServerPlatform::Fabric => PandoraIcon::Layers,
        ServerPlatform::Forge => PandoraIcon::Anvil,
        ServerPlatform::NeoForge => PandoraIcon::Swords,
    }
}

/// The plugin servers name their builds; for the modded platforms the resolved value is the
/// loader version, so it's labelled as such.
pub fn build_label(platform: ServerPlatform) -> &'static str {
    if platform.needs_build() {
        t::server::build()
    } else {
        t::server::loader()
    }
}

/// The platform and version line shown under a server's name, with whatever jar it runs.
pub fn server_details(server: &ServerConfiguration, minecraft_version: &str) -> String {
    let platform = format!("{} {}", server.display_platform(), minecraft_version);
    if let Some(jar) = server.active_custom_jar() {
        format!("{platform} · {} {jar}", t::server::jar::custom_label())
    } else if let Some(build) = &server.build {
        format!("{platform} · {} {build}", build_label(server.platform))
    } else {
        platform
    }
}

/// The coloured dot and label used everywhere a server's state is shown.
pub fn status_pill(status: InstanceStatus, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let (label, color) = match status {
        InstanceStatus::Running => (t::server::status::online(), theme.success),
        InstanceStatus::Launching => (t::server::status::starting(), theme.warning),
        InstanceStatus::Stopping => (t::server::status::stopping(), theme.warning),
        InstanceStatus::NotRunning => (t::server::status::offline(), theme.muted_foreground),
    };

    h_flex()
        .flex_shrink_0()
        .gap_1p5()
        .px_2()
        .py_0p5()
        .rounded_full()
        .bg(color.opacity(0.12))
        .text_xs()
        .font_medium()
        .text_color(color)
        .child(div().size_1p5().rounded_full().bg(color))
        .child(label)
}

/// Start, or stop when it's running. Shared by the cards and the server page.
pub fn power_button(id: InstanceID, status: InstanceStatus, backend_handle: &BackendHandle) -> Button {
    let backend_handle = backend_handle.clone();
    match status {
        InstanceStatus::NotRunning => Button::new(("server-start", id.index))
            .success()
            .icon(PandoraIcon::Play)
            .label(t::server::action::start())
            .on_click(move |_, window, cx| start_server(id, &backend_handle, window, cx)),
        InstanceStatus::Running => Button::new(("server-stop", id.index))
            .danger()
            .icon(PandoraIcon::Close)
            .label(t::server::action::stop())
            .on_click(move |_, _, _| backend_handle.send(MessageToBackend::StopServer { id })),
        InstanceStatus::Launching => Button::new(("server-starting", id.index))
            .warning()
            .icon(PandoraIcon::Loader)
            .label(t::server::status::starting()),
        // Stopping has hung if it's still pressed, so offer the hard kill
        InstanceStatus::Stopping => Button::new(("server-kill", id.index))
            .danger()
            .icon(PandoraIcon::Loader)
            .label(t::server::action::force_stop())
            .on_click(move |_, _, _| backend_handle.send(MessageToBackend::KillInstance { id })),
    }
}

pub fn start_server(id: InstanceID, backend_handle: &BackendHandle, window: &mut Window, cx: &mut App) {
    let modal_action = ModalAction::default();
    backend_handle.send(MessageToBackend::StartServer {
        id,
        modal_action: modal_action.clone(),
    });
    crate::modals::generic::show_notification(window, cx, t::server::action::start_error().into(), modal_action);
}

pub(crate) fn render_server_card(server: &InstanceEntry, data: &DataEntities, cx: &mut App) -> Stateful<Div> {
    let Some(config) = &server.configuration.server else {
        return div().id(("server-card-empty", server.id.index));
    };
    let theme = cx.theme().clone();
    let id = server.id;
    let index = id.index;

    let icon = editable_icon(server, &data.backend_handle, ViewMode::Cards, cx);
    let subtitle = server_details(config, &server.configuration.minecraft_version);

    let warning = (!config.eula_accepted).then(|| {
        h_flex()
            .gap_1p5()
            .text_xs()
            .text_color(theme.warning)
            .child(Icon::new(PandoraIcon::TriangleAlert).size_3p5())
            .child(t::server::eula::needed_short())
    });

    let linked = config.linked_instance.clone().map(|linked| {
        h_flex()
            .gap_1p5()
            .text_xs()
            .text_color(theme.muted_foreground)
            .child(Icon::new(PandoraIcon::Link).size_3p5())
            .child(div().truncate().child(t::server::list::linked_to(&linked)))
    });

    v_flex()
        .id(("server-card", index))
        .relative()
        .flex_1()
        .p_2()
        .gap_2()
        .w_full()
        .min_w_0()
        .border_1()
        .border_color(if server.status == InstanceStatus::Running {
            theme.success.opacity(0.5)
        } else {
            theme.border
        })
        .rounded(theme.radius_lg)
        .child(glass_card(cx))
        .child(card_corner(server, data, cx))
        .child(
            h_flex().w_full().gap_2().child(icon).child(
                v_flex()
                    .truncate()
                    .w_full()
                    .gap_0p5()
                    .child(div().min_w_0().font_semibold().child(editable_name(server, &data.backend_handle)))
                    .child(div().truncate().text_xs().text_color(theme.muted_foreground).child(subtitle))
                    .pr(crate::component::list_order::ListLayout::current(cx).corner_width()),
            ),
        )
        .child(
            h_flex()
                .gap_2()
                .flex_wrap()
                .child(status_pill(server.status, cx))
                .children(warning)
                .children(linked),
        )
        .child(
            h_flex()
                .gap_2()
                .child(power_button(id, server.status, &data.backend_handle).flex_1().small())
                .child(
                    Button::new(("server-open", index))
                        .flex_1()
                        .small()
                        .info()
                        .icon(PandoraIcon::Settings2)
                        .label(t::instance::view())
                        .on_click({
                            let name = server.name.clone();
                            move |_, window, cx| {
                                root::switch_page(
                                    ui::PageType::ServerPage { name: name.clone() },
                                    &[ui::PageType::Servers],
                                    window,
                                    cx,
                                );
                            }
                        }),
                ),
        )
}
