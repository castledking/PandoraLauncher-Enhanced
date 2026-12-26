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
    menu::{DropdownMenu, PopupMenuItem},
    select::{Select, SelectEvent, SelectState},
    table::TableState,
    v_flex,
};
use schema::game::InstanceKind;
use schema::server::{ServerConfiguration, ServerPlatform};
use strum::IntoEnumIterator;

use crate::{
    component::{
        instance_identity::{editable_icon, editable_name, select_icon},
        instance_list::InstanceList,
        named_dropdown::{NamedDropdown, NamedDropdownItem},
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
    fn controls(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let create_server = Button::new("create_server")
            .success()
            .icon(PandoraIcon::Plus)
            .label(t::server::create::title())
            .on_click(cx.listener(|this, _, window, cx| this.open_create(window, cx)));

        // wrapping in div makes it not take up the full space of the titlebar
        let select_view =
            div().child(Select::new(&self.view_dropdown).title_prefix(format!("{}: ", t::instance::view_mode())));

        h_flex().gap_3().child(create_server).child(select_view)
    }

    fn scrollable(&self, cx: &App) -> bool {
        match InterfaceConfig::get(cx).servers_view_mode {
            ViewMode::Cards => true,
            ViewMode::List | ViewMode::Compact => false,
        }
    }
}

impl Render for ServersPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = InterfaceConfig::get(cx).servers_view_mode;
        let background = || InstanceList::creation_background(&self.server_table, px(0.));
        if self.server_table.read(cx).delegate().show_empty_state(view, cx) {
            return div()
                .relative()
                .size_full()
                .child(background())
                .child(render_empty_state(cx))
                .into_any_element();
        }

        match view {
            ViewMode::Cards => {
                let (total, running) = self.server_table.read(cx).delegate().summary();
                let header = h_flex()
                    .gap_2()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(t::server::list::summary(total, running));

                let cards = self.server_table.update(cx, |table, cx| table.delegate().render_cards(cx));

                v_flex()
                    .relative()
                    .w_full()
                    .min_h_full()
                    .flex_shrink_0()
                    .p_4()
                    .gap_3()
                    .child(background())
                    .child(header)
                    .child(cards)
                    .into_any_element()
            },
            view => InstanceList::render_table(&self.server_table, view, cx),
        }
    }
}

/// Additional actions for a server card.
fn server_menu(server: &InstanceEntry, data: &DataEntities, index: usize) -> impl IntoElement {
    let id = server.id;
    let name = server.name.clone();
    let folder = server
        .configuration
        .server
        .as_ref()
        .map(|config| config.platform)
        .unwrap_or_default()
        .working_directory(&server.dot_minecraft_folder);
    let backend_handle = data.backend_handle.clone();
    let instances = data.instances.clone();

    Button::new(("server-menu", index))
        .ghost()
        .small()
        .icon(PandoraIcon::Menu)
        .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
            menu.item(PopupMenuItem::new(t::server::action::open_folder()).on_click({
                let folder = folder.clone();
                move |_, window, cx| crate::open_folder(&folder, window, cx)
            }))
            .item(PopupMenuItem::new("Move to Group").on_click({
                let instance_id = id;
                let instance_name = name.clone();
                let instances = instances.clone();
                let backend_handle = backend_handle.clone();
                move |_, window, cx| {
                    crate::modals::move_instance_to_group::open_move_instance_to_group_modal(
                        instance_id,
                        instance_name.clone(),
                        instances.clone(),
                        backend_handle.clone(),
                        window,
                        cx,
                    );
                }
            }))
            // A server is an instance underneath, so it renames and takes an icon
            // exactly the way one does. The instance card offers the same two, in
            // the same order, so the two menus read the same.
            .item(PopupMenuItem::new(t::common::rename()).on_click({
                let name = name.clone();
                let backend_handle = backend_handle.clone();
                move |_, window, cx| {
                    crate::modals::rename_instance::open_rename_instance(
                        id,
                        name.clone(),
                        backend_handle.clone(),
                        window,
                        cx,
                    );
                }
            }))
            .item(PopupMenuItem::new(t::instance::select_icon()).on_click({
                let backend_handle = backend_handle.clone();
                move |_, window, cx| select_icon(id, &backend_handle, window, cx)
            }))
            .separator()
            .item(
                crate::component::instance_list::delete_menu_item(t::server::action::delete()).on_click({
                    let name = name.clone();
                    let backend_handle = backend_handle.clone();
                    move |_, window, cx| {
                        crate::component::instance_list::delete_instance(
                            id,
                            &name,
                            &backend_handle,
                            window.modifiers().shift,
                            window,
                            cx,
                        );
                    }
                }),
            )
        })
}

fn render_empty_state(cx: &mut Context<ServersPage>) -> impl IntoElement {
    let theme = cx.theme();

    let feature = |icon: PandoraIcon, title: &'static str, description: &'static str| {
        h_flex()
            .gap_3()
            .items_start()
            .child(
                div()
                    .flex_shrink_0()
                    .size_8()
                    .rounded(theme.radius)
                    .bg(theme.primary.opacity(0.12))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(Icon::new(icon).size_4().text_color(theme.primary)),
            )
            .child(
                v_flex()
                    .child(div().text_sm().font_medium().child(title))
                    .child(div().text_xs().text_color(theme.muted_foreground).child(description)),
            )
    };

    div().size_full().flex().items_center().justify_center().p_8().child(
        v_flex()
            .max_w(px(460.0))
            .gap_6()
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
            .child(
                v_flex()
                    .items_center()
                    .gap_1()
                    .child(div().text_xl().font_semibold().child(t::server::list::empty_title()))
                    .child(
                        div()
                            .text_sm()
                            .text_center()
                            .text_color(theme.muted_foreground)
                            .child(t::server::list::empty_body()),
                    ),
            )
            .child(
                v_flex()
                    .w_full()
                    .gap_3()
                    .p_4()
                    .rounded(theme.radius_lg)
                    .border_1()
                    .border_color(theme.border)
                    .child(feature(
                        PandoraIcon::SquareTerminal,
                        t::server::list::feature_console(),
                        t::server::list::feature_console_desc(),
                    ))
                    .child(feature(
                        PandoraIcon::Puzzle,
                        t::server::list::feature_content(),
                        t::server::list::feature_content_desc(),
                    ))
                    .child(feature(
                        PandoraIcon::RefreshCcw,
                        t::server::list::feature_sync(),
                        t::server::list::feature_sync_desc(),
                    )),
            )
            .child(
                Button::new("create_first_server")
                    .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                    .success()
                    .large()
                    .icon(PandoraIcon::Plus)
                    .label(t::server::list::create_first())
                    .on_click(cx.listener(|this, _, window, cx| this.open_create(window, cx))),
            ),
    )
}

pub fn platform_icon(platform: ServerPlatform) -> PandoraIcon {
    match platform {
        ServerPlatform::Vanilla => PandoraIcon::Box,
        ServerPlatform::Pumpkin => PandoraIcon::SquareTerminal,
        ServerPlatform::Poseidon | ServerPlatform::PoseidonV2 | ServerPlatform::UberBukkit => PandoraIcon::Waves,
        ServerPlatform::Paper => PandoraIcon::Feather,
        ServerPlatform::Purpur => PandoraIcon::Zap,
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

    let menu = server_menu(server, data, index);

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
        .child(div().absolute().right_2().top_2().child(menu))
        .child(
            h_flex().w_full().gap_2().child(icon).child(
                v_flex()
                    .truncate()
                    .w_full()
                    .gap_0p5()
                    .child(div().min_w_0().font_semibold().child(editable_name(server, &data.backend_handle)))
                    .child(div().truncate().text_xs().text_color(theme.muted_foreground).child(subtitle))
                    .pr_6(),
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
