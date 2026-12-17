use std::sync::Arc;

use bridge::{
    handle::BackendHandle,
    instance::{InstanceID, InstanceStatus},
    message::MessageToBackend,
    modal_action::ModalAction,
};
use gpui::{ClickEvent, prelude::*, *};
use gpui_component::{
    ActiveTheme, Icon, IndexPath, Sizable, StyledExt,
    button::{Button, ButtonVariants},
    h_flex,
    menu::{DropdownMenu, PopupMenu, PopupMenuItem},
    select::{Select, SelectEvent, SelectState},
    separator::Separator,
    table::{Column, ColumnSort, DataTable, TableDelegate, TableState},
    v_flex,
};
use indexmap::IndexMap;
use rustc_hash::FxHashMap;
use schema::server::{ServerConfiguration, ServerPlatform};
use strum::IntoEnumIterator;

use crate::{
    component::{
        clipped_element::AnimatedClippedElement,
        named_dropdown::{NamedDropdown, NamedDropdownItem},
        reorderable::{CardDragInfo, Reorderable, ReorderableDragInfo, ReorderableState, SimpleDragPreview},
        responsive_grid::ResponsiveGrid,
    },
    entity::{
        DataEntities,
        instance::{InstanceAddedEvent, InstanceEntries, InstanceEntry, InstanceModifiedEvent, InstanceRemovedEvent},
    },
    icon::PandoraIcon,
    interface_config::{InterfaceConfig, ViewMode},
    pages::page::Page,
    png_render_cache, root, ui,
};

/// The servers among the instances, in the order the page shows them.
fn servers_of(entries: &InstanceEntries, cx: &App) -> Vec<InstanceEntry> {
    let mut servers: Vec<InstanceEntry> = entries
        .entries
        .values()
        .map(|entry| entry.read(cx).clone())
        .filter(|entry| entry.configuration.is_for(schema::game::GameId::Minecraft, schema::game::InstanceKind::DedicatedServer))
        .collect();
    sort_servers(&mut servers);
    servers
}

/// Running servers first, since those are the ones being worked on.
fn sort_servers(servers: &mut [InstanceEntry]) {
    servers.sort_by(|a, b| {
        let running = |entry: &InstanceEntry| entry.status != InstanceStatus::NotRunning;
        running(b)
            .cmp(&running(a))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
}

fn sort_servers_slice(servers: &mut [&InstanceEntry]) {
    servers.sort_by(|a, b| {
        let running = |entry: &InstanceEntry| entry.status != InstanceStatus::NotRunning;
        running(b)
            .cmp(&running(a))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
}

pub struct ServersPage {
    data: DataEntities,
    server_table: Entity<TableState<ServerList>>,
    view_dropdown: Entity<SelectState<NamedDropdown<ViewMode>>>,
    _subscriptions: [Subscription; 3],
}

impl ServersPage {
    pub fn new(data: &DataEntities, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscriptions = [
            cx.subscribe::<_, InstanceAddedEvent>(&data.instances, |_, _, _, cx| cx.notify()),
            cx.subscribe::<_, InstanceRemovedEvent>(&data.instances, |_, _, _, cx| cx.notify()),
            cx.subscribe::<_, InstanceModifiedEvent>(&data.instances, |_, _, _, cx| cx.notify()),
        ];

        let server_table = ServerList::create_table(data, window, cx);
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
        })
        .detach();

        Self {
            data: data.clone(),
            server_table,
            view_dropdown,
            _subscriptions: subscriptions,
        }
    }

    fn open_create(&self, window: &mut Window, cx: &mut App) {
        crate::modals::create_server::open_create_server(
            self.data.metadata.clone(),
            self.data.instances.clone(),
            self.data.backend_handle.clone(),
            None,
            window,
            cx,
        );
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
            ViewMode::List => false,
        }
    }
}

impl Render for ServersPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.server_table.read(cx).delegate().items.is_empty() {
            return render_empty_state(cx).into_any_element();
        }

        match InterfaceConfig::get(cx).servers_view_mode {
            ViewMode::Cards => {
                let (total, running) = self.server_table.read(cx).delegate().summary();
                let header = h_flex()
                    .gap_2()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(t::server::list::summary(total, running));

                let cards = self.server_table.update(cx, |table, cx| table.delegate().render_cards(cx));

                v_flex().size_full().p_4().gap_3().child(header).child(cards).into_any_element()
            },
            // The table brings its own scrolling and its own header, so the card summary
            // above would be sitting on top of the columns
            ViewMode::List => DataTable::new(&self.server_table)
                .bordered(false)
                // Every column is pinned, so there's never anything to scroll sideways to. The
                // scrollbar's track trails a resized column by a frame, though, which made it
                // flash up while a column was being made narrower.
                .scrollbar_visible(true, false)
                .into_any_element(),
        }
    }
}

/// The row's overflow menu, shared by the card and the table row so both offer the same
/// actions on the same terms.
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
                move |_, window, cx| {
                    let send = backend_handle.clone();
                    crate::modals::select_icon::open_select_icon(
                        Box::new(move |icon, _| {
                            send.send(MessageToBackend::SetInstanceIcon { id, icon: Some(icon) });
                        }),
                        window,
                        cx,
                    );
                }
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
        ServerPlatform::Paper => PandoraIcon::Feather,
        ServerPlatform::Purpur => PandoraIcon::Zap,
        ServerPlatform::Fabric => PandoraIcon::Layers,
        ServerPlatform::Forge => PandoraIcon::Anvil,
        ServerPlatform::NeoForge => PandoraIcon::Swords,
    }
}

/// Paper and Purpur number their builds; for the modded platforms the resolved value is the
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

fn render_server_card(server: &InstanceEntry, data: &DataEntities, cx: &mut App) -> Stateful<Div> {
    let Some(config) = &server.configuration.server else {
        return div().id(("server-card-empty", server.id.index));
    };
    let theme = cx.theme().clone();
    let id = server.id;
    let index = id.index;

    // Sized and shaped like the instance card's icon, so the two card views
    // line up; the platform mark only stands in when there is no icon.
    let icon = if let Some(icon) = server.icon.clone() {
        let transform = png_render_cache::ImageTransformation::Resize { width: 64, height: 64 };
        png_render_cache::render_with_transform(icon, transform, cx)
            .rounded(theme.radius)
            .size_16()
            .min_w_16()
            .min_h_16()
            .into_any_element()
    } else {
        div()
            .size_16()
            .min_w_16()
            .min_h_16()
            .rounded(theme.radius)
            .bg(theme.primary.opacity(0.12))
            .flex()
            .items_center()
            .justify_center()
            .child(Icon::new(platform_icon(config.platform)).size_6().text_color(theme.primary))
            .into_any_element()
    };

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

    let display_name = server.display_name();
    let drag_info = CardDragInfo {
        id: server.id,
        name: server.name.clone(),
        is_server: true,
        current_group: server.configuration.group.clone().map(SharedString::from),
    };
    let target_id = server.id;
    let target_name = server.name.clone();
    let target_group = server.configuration.group.clone().map(SharedString::from);
    let backend_handle = data.backend_handle.clone();

    v_flex()
        .id(("server-card", index))
        .relative()
        .flex_1()
        .p_2()
        .gap_2()
        .w_full()
        .min_w_64()
        .border_1()
        .border_color(if server.status == InstanceStatus::Running {
            theme.success.opacity(0.5)
        } else {
            theme.border
        })
        .rounded(theme.radius_lg)
        .cursor_grab()
        .on_drag(drag_info, {
            let preview_name = display_name.clone();
            move |_: &CardDragInfo, _, _, cx| {
                cx.new(|_| SimpleDragPreview {
                    name: preview_name.clone(),
                })
            }
        })
        .drag_over(move |style, drag: &CardDragInfo, _, cx| {
            if drag.is_server && drag.id != target_id {
                style.border_color(cx.theme().primary).bg(cx.theme().primary.opacity(0.06))
            } else {
                style
            }
        })
        .on_drop({
            let backend_handle = backend_handle.clone();
            let target_group = target_group.clone();
            let target_name = target_name.clone();
            move |drag: &CardDragInfo, window, cx| {
                if !drag.is_server || drag.id == target_id {
                    return;
                }
                if drag.current_group != target_group {
                    backend_handle.send(MessageToBackend::MoveInstanceToGroup {
                        instance_id: drag.id,
                        group: target_group.as_ref().map(|g| g.to_string().into()).unwrap_or_else(|| "".into()),
                    });
                }
                let config = InterfaceConfig::get_mut(cx);
                config.server_card_order.retain(|n| n != &drag.name);
                if let Some(pos) = config.server_card_order.iter().position(|n| n == &target_name) {
                    config.server_card_order.insert(pos, drag.name.clone());
                } else {
                    config.server_card_order.push(target_name.clone());
                    config.server_card_order.push(drag.name.clone());
                }
                window.refresh();
            }
        })
        .child(div().absolute().right_2().top_2().child(menu))
        .child(
            h_flex().w_full().gap_2().child(icon).child(
                v_flex()
                    .truncate()
                    .w_full()
                    .gap_0p5()
                    .child(div().truncate().font_semibold().child(display_name))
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

#[derive(Clone)]
struct ServerGroupMenu {
    members: Vec<(InstanceID, SharedString)>,
    backend_handle: BackendHandle,
}

impl ServerGroupMenu {
    fn build(&self, menu: PopupMenu, group_name: SharedString) -> PopupMenu {
        menu.item(PopupMenuItem::new(t::instance::group::ungroup()).on_click({
            let menu = self.clone();
            let group_name = group_name.clone();
            move |_, _, cx| {
                for (instance_id, _) in &menu.members {
                    menu.backend_handle.send(MessageToBackend::MoveInstanceToGroup {
                        instance_id: *instance_id,
                        group: "".into(),
                    });
                }
                crate::modals::delete_group::forget_group(&group_name, cx);
            }
        }))
        .separator()
        .item(crate::component::instance_list::delete_menu_item(t::instance::group::delete()).on_click({
            let menu = self.clone();
            move |_, window, cx| {
                crate::modals::delete_group::open_delete_group(
                    group_name.clone(),
                    menu.members.clone(),
                    menu.backend_handle.clone(),
                    window,
                    cx,
                );
            }
        }))
    }
}

/// The list view's backing data, kept in step with the instance entries the same way the
/// instance list is, so a server starting, renaming or going away shows up without the
/// page having to rebuild the table.
pub struct ServerList {
    columns: Vec<Column>,
    pub items: Vec<InstanceEntry>,
    reorderable_state: Entity<ReorderableState>,
    data: DataEntities,
    _instance_added_subscription: Subscription,
    _instance_removed_subscription: Subscription,
    _instance_modified_subscription: Subscription,
}

impl ServerList {
    fn create_table(data: &DataEntities, window: &mut Window, cx: &mut App) -> Entity<TableState<Self>> {
        let instances = data.instances.clone();
        let items = servers_of(&instances.read(cx), cx);

        cx.new(|cx| {
            let _instance_added_subscription =
                cx.subscribe::<_, InstanceAddedEvent>(&instances, |table: &mut TableState<Self>, _, event, cx| {
                    if !event.instance.configuration.is_for(schema::game::GameId::Minecraft, schema::game::InstanceKind::DedicatedServer) {
                        return;
                    }
                    let items = &mut table.delegate_mut().items;
                    items.retain(|entry| entry.id != event.instance.id);
                    items.insert(0, event.instance.clone());
                    sort_servers(items);
                    cx.notify();
                });
            let _instance_removed_subscription =
                cx.subscribe::<_, InstanceRemovedEvent>(&instances, |table, _, event, cx| {
                    table.delegate_mut().items.retain(|entry| entry.id != event.id);
                    cx.notify();
                });
            let _instance_modified_subscription =
                cx.subscribe::<_, InstanceModifiedEvent>(&instances, |table, _, event, cx| {
                    let is_server = event.instance.configuration.is_for(schema::game::GameId::Minecraft, schema::game::InstanceKind::DedicatedServer);
                    let items = &mut table.delegate_mut().items;
                    if is_server {
                        if let Some(entry) = items.iter_mut().find(|entry| entry.id == event.instance.id) {
                            *entry = event.instance.clone();
                        } else {
                            items.insert(0, event.instance.clone());
                            sort_servers(items);
                        }
                    } else {
                        items.retain(|entry| entry.id != event.instance.id);
                    }
                    cx.notify();
                });

            let server_list = Self {
                columns: vec![
                    Column::new("controls", "").width(190.).fixed_left().movable(false).resizable(false),
                    Column::new("name", t::instance::name())
                        .width(200.)
                        .fixed_left()
                        .sortable()
                        .resizable(true),
                    Column::new("version", t::server::column::version())
                        .width(120.)
                        .fixed_left()
                        .sortable()
                        .resizable(true),
                    Column::new("platform", t::server::column::platform())
                        .width(120.)
                        .fixed_left()
                        .sortable()
                        .resizable(true),
                    Column::new("status", t::server::column::status())
                        .width(120.)
                        .fixed_left()
                        .resizable(true),
                    Column::new("remove", "").width(44.).fixed_left().movable(false).resizable(false),
                ],
                items,
                reorderable_state: ReorderableState::new(window, cx),
                data: data.clone(),
                _instance_added_subscription,
                _instance_removed_subscription,
                _instance_modified_subscription,
            };
            TableState::new(server_list, window, cx)
        })
    }

    pub fn summary(&self) -> (usize, usize) {
        let running = self.items.iter().filter(|s| s.status == InstanceStatus::Running).count();
        (self.items.len(), running)
    }

    pub fn render_cards(&self, cx: &mut App) -> AnyElement {
        let mut members = IndexMap::<Option<Arc<str>>, Vec<&InstanceEntry>>::default();
        for item in &self.items {
            members.entry(item.configuration.group.clone()).or_default().push(item);
        }
        let card_ordering = &InterfaceConfig::get(cx).server_card_order;
        for group in members.values_mut() {
            if card_ordering.is_empty() {
                sort_servers_slice(group);
            } else {
                group.sort_by(|a, b| {
                    let pos_a = card_ordering.iter().position(|name| name == &a.name);
                    let pos_b = card_ordering.iter().position(|name| name == &b.name);
                    match (pos_a, pos_b) {
                        (Some(pa), Some(pb)) => pa.cmp(&pb),
                        (Some(_), None) => std::cmp::Ordering::Less,
                        (None, Some(_)) => std::cmp::Ordering::Greater,
                        (None, None) => {
                            let running = |entry: &InstanceEntry| entry.status != InstanceStatus::NotRunning;
                            running(b)
                                .cmp(&running(a))
                                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
                        },
                    }
                });
            }
        }

        let mut menus = FxHashMap::default();
        let mut by_group = IndexMap::<Option<Arc<str>>, Vec<AnyElement>>::default();
        for (group, items) in members {
            if let Some(group) = &group {
                let members = items.iter().map(|item| (item.id, item.name.clone())).collect();
                menus.insert(
                    group.clone(),
                    ServerGroupMenu {
                        members,
                        backend_handle: self.data.backend_handle.clone(),
                    },
                );
            }
            let cards = items.into_iter().map(|item| self.render_card(item, cx).into_any_element()).collect();
            by_group.insert(group, cards);
        }

        let size = Size::new(AvailableSpace::Definite(px(256.0)), AvailableSpace::MinContent);
        // Groups get headers whenever there is one at all, so a lone group can still be collapsed
        if by_group.len() == 1 && by_group.contains_key(&None) {
            ResponsiveGrid::new(size)
                .size_full()
                .gap_4()
                .children(by_group.into_iter().next().unwrap().1)
                .into_any_element()
        } else {
            let size_without_no_group = if by_group.contains_key(&None) {
                by_group.len() - 1
            } else {
                by_group.len()
            };

            let ordering = &InterfaceConfig::get(cx).server_group_order;
            let fallback_ordering = &InterfaceConfig::get(cx).instance_group_order;

            by_group.sort_by_cached_key(|group_name, _| {
                if let Some(group_name) = group_name {
                    ordering
                        .iter()
                        .position(|ordering_name| ordering_name == group_name)
                        .or_else(|| fallback_ordering.iter().position(|ordering_name| ordering_name == group_name))
                        .map(|v| v + 1)
                        .unwrap_or(0)
                } else {
                    std::usize::MAX
                }
            });

            if size_without_no_group == 1 {
                v_flex()
                    .w_full()
                    .gap_2()
                    .children(by_group.into_iter().map(|(group_name, children)| {
                        let menu = group_name.as_ref().and_then(|group| menus.remove(group));
                        let group_name = group_name.clone().map(SharedString::from).unwrap_or("No Group".into());
                        Self::render_card_group(group_name, children, menu, self.data.backend_handle.clone(), cx, None)
                    }))
                    .into_any_element()
            } else {
                if !cx.has_active_drag() {
                    self.reorderable_state.update(cx, |state, cx| {
                        let Some((from, to)) = state.take_reorder() else {
                            return;
                        };

                        // Move element
                        let Some((key, value)) = by_group.shift_remove_index(from) else {
                            return;
                        };
                        by_group.shift_insert(to, key, value);

                        // Update ordering
                        let order = &mut InterfaceConfig::get_mut(cx).server_group_order;
                        order.clear();
                        for (key, _) in &by_group {
                            if let Some(key) = key {
                                order.push(key.clone());
                            }
                        }
                    });
                }

                let no_group_children = by_group.swap_remove(&None);

                let backend_handle = self.data.backend_handle.clone();
                let reorderable =
                    Reorderable::new(&self.reorderable_state, by_group.len(), cx, move |render_index, info, _, cx| {
                        let Some((group_name, children)) = by_group.get_index_mut(render_index) else {
                            return div().into_any_element();
                        };
                        let Some(group) = group_name.clone() else {
                            return div().into_any_element();
                        };
                        let menu = menus.get(&group).cloned();
                        Self::render_card_group(
                            group.into(),
                            std::mem::take(children),
                            menu,
                            backend_handle.clone(),
                            cx,
                            Some(info),
                        )
                    })
                    .w_full()
                    .v_flex()
                    .gap_2()
                    .into_any_element();

                v_flex()
                    .w_full()
                    .gap_2()
                    .child(reorderable)
                    .when_some(no_group_children, |this, no_group_children| {
                        this.child(Self::render_card_group(
                            "No Group".into(),
                            no_group_children,
                            None,
                            self.data.backend_handle.clone(),
                            cx,
                            None,
                        ))
                    })
                    .into_any_element()
            }
        }
    }

    fn render_card_group(
        group_name: SharedString,
        children: Vec<AnyElement>,
        menu: Option<ServerGroupMenu>,
        backend_handle: BackendHandle,
        cx: &mut App,
        drag_info: Option<ReorderableDragInfo>,
    ) -> AnyElement {
        let size = Size::new(AvailableSpace::Definite(px(256.0)), AvailableSpace::MinContent);

        let open = !InterfaceConfig::get(cx).server_groups_closed.contains(&group_name);
        let group_target = (group_name != "No Group").then(|| group_name.to_string().into());
        let backend = backend_handle.clone();

        v_flex()
            .child(
                h_flex()
                    .pb_1()
                    .gap_2()
                    .drag_over(move |style, drag: &CardDragInfo, _, cx| {
                        if drag.is_server {
                            style.bg(cx.theme().primary.opacity(0.12)).rounded(cx.theme().radius)
                        } else {
                            style
                        }
                    })
                    .on_drop({
                        let backend = backend.clone();
                        let group_target = group_target.clone();
                        let target_group_str = group_target.as_ref().map(|g: &Arc<str>| SharedString::from(g.clone()));
                        move |drag: &CardDragInfo, window, _cx| {
                            if !drag.is_server {
                                return;
                            }
                            if drag.current_group != target_group_str {
                                backend.send(MessageToBackend::MoveInstanceToGroup {
                                    instance_id: drag.id,
                                    group: group_target.clone().unwrap_or_else(|| "".into()),
                                });
                                window.refresh();
                            }
                        }
                    })
                    .when_some(drag_info, |this, drag_info| {
                        this.child(drag_info.create_grip(cx, {
                            let group_name = group_name.clone();
                            move |_: &ReorderableDragInfo, _, _, cx| {
                                cx.new(|_| SimpleDragPreview {
                                    name: group_name.clone(),
                                })
                            }
                        }))
                    })
                    .child(group_name.clone())
                    .child(
                        h_flex()
                            .when_some(menu, |this, menu| {
                                this.child(
                                    Button::new((group_name.clone(), 0x34C51F2A))
                                        .ghost()
                                        .small()
                                        .icon(PandoraIcon::Menu)
                                        .dropdown_menu_with_anchor(Anchor::TopLeft, {
                                            let group_name = group_name.clone();
                                            move |this, _, _| menu.build(this, group_name.clone())
                                        }),
                                )
                            })
                            .child(
                                Button::new((group_name.clone(), 0x34C51F2B))
                                    .ghost()
                                    .small()
                                    .icon(if open {
                                        PandoraIcon::ChevronDown
                                    } else {
                                        PandoraIcon::ChevronLeft
                                    })
                                    .on_click({
                                        let group_name = group_name.clone();
                                        move |_, _, cx| {
                                            if open {
                                                InterfaceConfig::get_mut(cx)
                                                    .server_groups_closed
                                                    .insert(group_name.clone());
                                            } else {
                                                InterfaceConfig::get_mut(cx).server_groups_closed.remove(&group_name);
                                            }
                                        }
                                    }),
                            ),
                    ),
            )
            .child(Separator::horizontal().pb_2())
            .child(AnimatedClippedElement::new((group_name, 0x34C51F2C).into(), open, move |amount| {
                ResponsiveGrid::new(size)
                    .size_full()
                    .gap_4()
                    .children(children)
                    .opacity(amount)
                    .into_any_element()
            }))
            .into_any_element()
    }

    fn render_card(&self, item: &InstanceEntry, cx: &mut App) -> Stateful<Div> {
        render_server_card(item, &self.data, cx)
    }
}

impl TableDelegate for ServerList {
    fn columns_count(&self, _cx: &App) -> usize {
        self.columns.len()
    }

    fn rows_count(&self, _cx: &App) -> usize {
        self.items.len()
    }

    fn column(&self, col_ix: usize, _cx: &App) -> Column {
        self.columns[col_ix].clone()
    }

    fn perform_sort(
        &mut self,
        col_ix: usize,
        sort: ColumnSort,
        _window: &mut Window,
        _cx: &mut Context<TableState<Self>>,
    ) {
        let Some(col) = self.columns.get_mut(col_ix) else {
            return;
        };

        // The running-first ordering is the page's own, so it's kept as the starting point
        // and only replaced once a column has actually been chosen
        match col.key.as_ref() {
            "name" => self.items.sort_by(|a, b| {
                let ordering = lexical_sort::natural_lexical_cmp(&a.display_name(), &b.display_name());
                if sort == ColumnSort::Descending {
                    ordering.reverse()
                } else {
                    ordering
                }
            }),
            "platform" => self.items.sort_by(|a, b| {
                let ordering = a.display_platform().cmp(b.display_platform());
                if sort == ColumnSort::Descending {
                    ordering.reverse()
                } else {
                    ordering
                }
            }),
            "version" => self.items.sort_by(|a, b| {
                let ordering = lexical_sort::natural_lexical_cmp(
                    &a.configuration.minecraft_version,
                    &b.configuration.minecraft_version,
                );
                if sort == ColumnSort::Descending {
                    ordering.reverse()
                } else {
                    ordering
                }
            }),
            _ => {},
        }
    }

    fn render_td(
        &mut self,
        row_ix: usize,
        col_ix: usize,
        _window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let Some(server) = self.items.get(row_ix) else {
            return div().into_any_element();
        };
        let Some(config) = server.configuration.server.clone() else {
            return div().into_any_element();
        };
        let backend_handle = self.data.backend_handle.clone();
        let id = server.id;
        let index = id.index;
        let status = server.status;

        let Some(col) = self.columns.get(col_ix).cloned() else {
            return div().into_any_element();
        };

        match col.key.as_ref() {
            "name" => h_flex()
                .gap_2()
                .items_center()
                .child(div().size_6().flex_shrink_0().child(platform_icon(config.platform)))
                .child(div().truncate().child(server.display_name()))
                .into_any_element(),
            "platform" => SharedString::from(config.display_platform().to_owned()).into_any_element(),
            "version" => server.configuration.minecraft_version.as_str().into_any_element(),
            "status" => status_pill(status, cx).into_any_element(),
            "controls" => h_flex()
                .size_full()
                .gap_2()
                // The same inset as the instance table's, so switching between the two tables
                // doesn't change the buttons' size
                .border_r_4()
                .child(power_button(id, status, &backend_handle).flex_1().small())
                .child(Button::new("view").flex_1().small().info().label(t::instance::view()).on_click({
                    let name = server.name.clone();
                    move |_, window, cx| {
                        root::switch_page(
                            ui::PageType::ServerPage { name: name.clone() },
                            &[ui::PageType::Servers],
                            window,
                            cx,
                        );
                    }
                }))
                .child(Button::new("open-folder").compact().small().icon(PandoraIcon::FolderOpen).on_click({
                    let folder = server
                        .configuration
                        .server
                        .as_ref()
                        .map(|config| config.platform)
                        .unwrap_or_default()
                        .working_directory(&server.dot_minecraft_folder);
                    move |_, window, cx| {
                        cx.stop_propagation();
                        window.prevent_default();
                        crate::open_folder(&folder, window, cx);
                    }
                }))
                .into_any_element(),
            "remove" => h_flex()
                .size_full()
                .items_center()
                .child(
                    Button::new(("remove", index))
                        .danger()
                        .small()
                        .compact()
                        .icon(PandoraIcon::Trash2)
                        .on_click({
                            let name = server.name.clone();
                            move |click: &ClickEvent, window, cx| {
                                cx.stop_propagation();
                                window.prevent_default();
                                crate::component::instance_list::delete_instance(
                                    id,
                                    &name,
                                    &backend_handle,
                                    click.modifiers().shift,
                                    window,
                                    cx,
                                );
                            }
                        }),
                )
                .into_any_element(),
            _ => div().into_any_element(),
        }
    }
}
