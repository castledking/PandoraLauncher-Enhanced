//! The Hytale workspace's Servers page: dedicated servers run from the official server files, shown
//! as cards or a list the way Minecraft's servers are. Each server opens a page of its own (see
//! [`crate::pages::hytale_server`]). Hytale servers have their own records and IDs (see
//! `backend::hytale`), so nothing here touches a Minecraft instance.

use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

use bridge::{
    handle::BackendHandle,
    hytale::{DOWNLOADER_SUPPORTED, HytaleServerId, HytaleServerSummary, Patchline, ServerBackup, ServerPackage},
    instance::InstanceStatus,
    message::{EmbeddedOrRaw, MessageToBackend},
    modal_action::ModalAction,
};
use gpui::{ClickEvent, prelude::*, *};
use gpui_component::{
    ActiveTheme, Disableable, Icon, IndexPath, Sizable, StyledExt, WindowExt,
    button::{Button, ButtonVariants},
    h_flex,
    input::{Input, InputEvent, InputState},
    menu::{DropdownMenu, PopupMenu, PopupMenuItem},
    select::{Select, SelectEvent, SelectState},
    table::{Column, ColumnSort, DataTable, TableDelegate, TableState},
    tooltip::Tooltip,
    v_flex,
};
use schema::hytale;
use strum::IntoEnumIterator;

use crate::{
    component::{
        instance_identity::{card_size, icon_button, icon_size, name_button},
        list_order::{self, ListOrder, drag_handle, drop_row, move_item, order_header},
        named_dropdown::{NamedDropdown, NamedDropdownItem},
        reorderable::SimpleDragPreview,
        responsive_grid::ResponsiveGrid,
    },
    entity::DataEntities,
    icon::PandoraIcon,
    interface_config::{InterfaceConfig, ViewMode},
    pages::{page::Page, servers_page::status_pill},
    png_render_cache, root,
    ui::PageType,
    workspace::WorkspacePage,
};

/// Keep the launcher's running-first default for new servers after any manually ordered ones.
fn sort_manual(servers: &mut [HytaleServerSummary], cx: &App) {
    list_order::sort_manual(
        servers,
        &InterfaceConfig::get(cx).hytale_server_order,
        |server| &server.name,
        |server| (server.status == InstanceStatus::NotRunning, server.name.to_lowercase()),
    );
}

pub struct HytaleServersPage {
    data: DataEntities,
    table: Entity<TableState<HytaleServerList>>,
    view_dropdown: Entity<SelectState<NamedDropdown<ViewMode>>>,
    countdown: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl HytaleServersPage {
    pub fn new(data: &DataEntities, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let table = HytaleServerList::create_table(data, window, cx);
        let view_dropdown = cx.new(|cx| {
            let items = ViewMode::iter()
                .map(|view| NamedDropdownItem {
                    name: view.name(),
                    item: view,
                })
                .collect::<Vec<_>>();
            let current_view = InterfaceConfig::get(cx).hytale_servers_view_mode;
            let row = items.iter().position(|v| v.item == current_view).unwrap_or(0);
            SelectState::new(NamedDropdown::new(items), Some(IndexPath::new(row)), window, cx)
        });
        let subscriptions = vec![
            cx.subscribe(&view_dropdown, |_, _, event: &SelectEvent<NamedDropdown<ViewMode>>, cx| {
                if let SelectEvent::Confirm(Some(view)) = event {
                    InterfaceConfig::get_mut(cx).hytale_servers_view_mode = *view;
                    cx.notify();
                }
            }),
            cx.observe(&data.hytale_servers, |this, _, cx| {
                this.countdown = keep_counting_down(this.countdown.take(), &this.data, cx);
                cx.notify();
            }),
        ];

        let countdown = keep_counting_down(None, data, cx);
        Self {
            data: data.clone(),
            table,
            view_dropdown,
            countdown,
            _subscriptions: subscriptions,
        }
    }
}

/// A repaint every second while any server counts down to a crash restart, so the countdown on its
/// button moves. Only the backend starts processes.
pub fn keep_counting_down<T: 'static>(
    countdown: Option<Task<()>>,
    data: &DataEntities,
    cx: &mut Context<T>,
) -> Option<Task<()>> {
    if !data.hytale_servers.read(cx).servers.iter().any(|server| server.retry_at.is_some()) {
        return None;
    }
    countdown.or_else(|| {
        Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        }))
    })
}

impl Page for HytaleServersPage {
    fn controls(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let data = self.data.clone();
        let add = Button::new("hytale-add-server")
            .success()
            .icon(PandoraIcon::Plus)
            .label(t::hytale::server::add())
            .on_click(move |_, window, cx| open_add_dialog(&data, window, cx));

        // Wrapped in a div so it doesn't take up the rest of the title bar
        let select_view =
            div().child(Select::new(&self.view_dropdown).title_prefix(format!("{}: ", t::instance::view_mode())));

        h_flex().gap_3().child(add).child(select_view)
    }

    fn scrollable(&self, cx: &App) -> bool {
        InterfaceConfig::get(cx).hytale_servers_view_mode == ViewMode::Cards
    }
}

impl Render for HytaleServersPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let list = self.table.read(cx).delegate();
        if list.items.is_empty() {
            return render_empty_state(&self.data, cx).into_any_element();
        }

        match InterfaceConfig::get(cx).hytale_servers_view_mode {
            ViewMode::Cards => {
                let servers = &list.items;
                let running = servers.iter().filter(|server| server.status == InstanceStatus::Running).count();
                let header = h_flex()
                    .gap_2()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(t::server::list::summary(servers.len(), running));
                let cards: Vec<_> = self.table.update(cx, |table, cx| {
                    table
                        .delegate()
                        .items
                        .iter()
                        .map(|server| render_server_card(server, &self.data, &self.table, cx).into_any_element())
                        .collect()
                });
                let size = card_size(cx);

                v_flex()
                    .size_full()
                    .p_4()
                    .gap_3()
                    .child(header)
                    .child(ResponsiveGrid::new(size).size_full().gap_4().children(cards))
                    .into_any_element()
            },
            // The table brings its own scrolling and header
            view @ (ViewMode::List | ViewMode::Compact) => DataTable::new(&self.table)
                .with_size(view.row_height(cx))
                .bordered(false)
                .scrollbar_visible(true, true)
                .into_any_element(),
        }
    }
}

/// Opens a server's own page, with the Servers page to go back to.
pub fn open_server(name: &str, window: &mut Window, cx: &mut App) {
    root::switch_page(
        PageType::HytaleServerPage {
            name: name.to_string().into(),
        },
        &[PageType::Hytale {
            page: WorkspacePage::Servers,
        }],
        window,
        cx,
    );
}

/// The Hytale mark on a tinted square, where a Minecraft server shows its platform.
fn default_server_icon(size: Pixels, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    div()
        .size(size)
        .flex_shrink_0()
        .rounded(theme.radius)
        .bg(theme.primary.opacity(0.12))
        .flex()
        .items_center()
        .justify_center()
        .child(png_render_cache::embedded_image("images/hytale-icon.png").size(size * 0.6))
}

pub fn server_icon(server: &HytaleServerSummary, size: Pixels, cx: &mut App) -> AnyElement {
    match &server.icon {
        Some(EmbeddedOrRaw::Raw(bytes)) => {
            let transform = png_render_cache::ImageTransformation::Resize { width: 64, height: 64 };
            png_render_cache::render_with_transform(bytes.clone(), transform, cx)
                .size(size)
                .rounded(cx.theme().radius)
                .into_any_element()
        },
        Some(EmbeddedOrRaw::Embedded(path)) => Icon::default().path(path.clone()).size(size).into_any_element(),
        None => default_server_icon(size, cx).into_any_element(),
    }
}

fn editable_server_icon(
    server: &HytaleServerSummary,
    view: ViewMode,
    backend: &BackendHandle,
    cx: &mut App,
) -> AnyElement {
    let size = icon_size(view, cx);
    let icon = server_icon(server, size, cx);
    let id = server.id;
    let backend = backend.clone();
    icon_button(id.0 as usize, size, icon, cx, move |window, cx| {
        let backend = backend.clone();
        crate::modals::select_icon::open_select_icon(
            Box::new(move |icon, _| {
                backend.send(MessageToBackend::SetHytaleServerIcon { id, icon });
            }),
            window,
            cx,
        );
    })
}

fn editable_server_name(server: &HytaleServerSummary, data: &DataEntities) -> AnyElement {
    let id = server.id;
    if server_busy(server) {
        return div()
            .id(("busy-name", id.0))
            .truncate()
            .tooltip(|window, cx| Tooltip::new(t::hytale::server::rename_stopped()).build(window, cx))
            .child(SharedString::from(server.name.clone()))
            .into_any_element();
    }
    let data = data.clone();
    name_button(id.0 as usize, server.name.clone().into(), move |window, cx| {
        crate::modals::rename_instance::open_rename_hytale_server(id, data.clone(), window, cx);
    })
}

/// Where the server's files came from.
pub fn source_label(server: &HytaleServerSummary) -> String {
    if let Some(channel) = server.channel {
        t::hytale::server::downloaded(channel.name())
    } else if let Some(from) = &server.configuration.imported_from {
        t::hytale::server::imported_from(&from.to_string_lossy())
    } else {
        t::hytale::server::official_files().to_owned()
    }
}

/// The version and source line shown under a server's name.
pub fn server_details(server: &HytaleServerSummary) -> String {
    match &server.version {
        Some(version) => format!("{} · {}", t::hytale::server::version(version), source_label(server)),
        None => source_label(server),
    }
}

/// Where the server listens, as its settings say: `*:port` when it's every address.
pub fn server_address(server: &HytaleServerSummary) -> String {
    let port = server.configuration.port.unwrap_or(hytale::DEFAULT_PORT);
    match server.configuration.bind_address {
        Some(std::net::IpAddr::V6(address)) => format!("[{address}]:{port}"),
        Some(address) => format!("{address}:{port}"),
        None => format!("*:{port}"),
    }
}

/// Where players connect, in words: the UDP port, and the one address when it's bound to one.
pub fn listen_label(server: &HytaleServerSummary) -> String {
    match server.configuration.bind_address {
        Some(_) => t::hytale::server::listens_on(&server_address(server)),
        None => {
            t::hytale::server::listens_on_port(&server.configuration.port.unwrap_or(hytale::DEFAULT_PORT).to_string())
        },
    }
}

/// The server's state, or while it waits to be restarted after a crash, a button to cancel that.
pub fn status_or_retry(server: &HytaleServerSummary, backend: &BackendHandle, cx: &App) -> AnyElement {
    let Some(retry_at) = server.retry_at else {
        return status_pill(server.status, cx).into_any_element();
    };
    let remaining = retry_at.saturating_duration_since(Instant::now()).as_secs_f32().ceil() as u64;
    let backend = backend.clone();
    let id = server.id;
    Button::new(("hytale-cancel-retry", id.0))
        .xsmall()
        .warning()
        .label(t::hytale::server::cancel_restart(&remaining.to_string()))
        .on_click(move |_, _, _| backend.send(MessageToBackend::CancelHytaleAutoRestart { id, retry_at }))
        .into_any_element()
}

/// What stops the server from starting, or what it's busy with, if anything. `compact` shows only
/// the icon, with the words in its tooltip.
pub fn server_notice(server: &HytaleServerSummary, compact: bool, cx: &App) -> Option<impl IntoElement + use<>> {
    let theme = cx.theme();
    let (icon, color, text) = if server.updating {
        (PandoraIcon::Loader, theme.muted_foreground, t::hytale::server::updating())
    } else if !server.files_present {
        (PandoraIcon::TriangleAlert, theme.warning, t::hytale::server::files_missing())
    } else {
        return None;
    };
    Some(
        h_flex()
            .id(("hytale-notice", server.id.0))
            .gap_1p5()
            .min_w_0()
            .text_xs()
            .text_color(color)
            .child(Icon::new(icon).size_3p5().flex_shrink_0())
            .map(|notice| {
                if compact {
                    notice.tooltip(move |window, cx| Tooltip::new(text).build(window, cx))
                } else {
                    notice.child(div().truncate().child(text))
                }
            }),
    )
}

pub fn start_server(id: HytaleServerId, backend: &BackendHandle, window: &mut Window, cx: &mut App) {
    let modal_action = ModalAction::default();
    backend.send(MessageToBackend::StartHytaleServer {
        id,
        modal_action: modal_action.clone(),
    });
    crate::modals::generic::show_notification(window, cx, t::hytale::server::start_error().into(), modal_action);
}

pub fn restart_server(id: HytaleServerId, backend: &BackendHandle, window: &mut Window, cx: &mut App) {
    let modal_action = ModalAction::default();
    backend.send(MessageToBackend::RestartHytaleServer {
        id,
        modal_action: modal_action.clone(),
    });
    crate::modals::generic::show_notification(window, cx, t::server::action::restart().into(), modal_action);
}

/// Start, or stop when it's running. Shared by the cards, the list and the server's page.
pub fn power_button(server: &HytaleServerSummary, backend: &BackendHandle) -> Button {
    let id = server.id;
    let backend = backend.clone();
    match server.status {
        InstanceStatus::NotRunning => Button::new(("hytale-start", id.0))
            .success()
            .icon(PandoraIcon::Play)
            .label(t::server::action::start())
            .disabled(!server.files_present || server.updating)
            .on_click(move |_, window, cx| start_server(id, &backend, window, cx)),
        InstanceStatus::Launching => Button::new(("hytale-starting", id.0))
            .warning()
            .icon(PandoraIcon::Loader)
            .label(t::server::status::starting()),
        InstanceStatus::Running => Button::new(("hytale-stop", id.0))
            .danger()
            .icon(PandoraIcon::Close)
            .label(t::server::action::stop())
            .on_click(move |_, _, _| backend.send(MessageToBackend::StopHytaleServer { id })),
        // The backend escalates a stop that hangs by itself
        InstanceStatus::Stopping => Button::new(("hytale-stopping", id.0))
            .danger()
            .icon(PandoraIcon::Loader)
            .label(t::server::status::stopping())
            .disabled(true),
    }
}

/// Whether the server's files can't be changed now: it's running, about to restart, or busy with
/// another change.
pub fn server_busy(server: &HytaleServerSummary) -> bool {
    server.status != InstanceStatus::NotRunning || server.updating || server.retry_at.is_some()
}

/// The actions in a server's overflow menu, shared by its card and its row so both offer the same
/// ones on the same terms.
pub fn server_menu_items(menu: PopupMenu, server: &HytaleServerSummary, backend: &BackendHandle) -> PopupMenu {
    let busy = server_busy(server);
    let folder = server.server_dir.clone();
    let menu = menu
        .item(
            PopupMenuItem::new(t::server::action::open_folder())
                .on_click(move |_, window, cx| crate::open_folder(&folder, window, cx)),
        )
        .item(PopupMenuItem::new(t::hytale::server::backups()).disabled(busy).on_click({
            let backend = backend.clone();
            let server = server.clone();
            move |_, window, cx| open_backups(&backend, &server, window, cx)
        }))
        .when(DOWNLOADER_SUPPORTED || server.can_restore, |menu| {
            menu.item(
                PopupMenuItem::new(t::hytale::server::packages())
                    .disabled(busy || !server.files_present)
                    .on_click({
                        let backend = backend.clone();
                        let server = server.clone();
                        move |_, window, cx| open_package_dialog(backend.clone(), &server, window, cx)
                    }),
            )
        });

    let id = server.id;
    let name: SharedString = server.name.to_string().into();
    let backend = backend.clone();
    menu.separator().item(
        crate::component::instance_list::delete_menu_item(t::server::action::delete())
            .disabled(server.status != InstanceStatus::NotRunning || server.updating)
            .on_click(move |_, window, cx| open_delete_dialog(id, name.clone(), backend.clone(), window, cx)),
    )
}

#[derive(Clone)]
struct HytaleCardDrag {
    table: EntityId,
    name: SharedString,
}

fn render_server_card(
    server: &HytaleServerSummary,
    data: &DataEntities,
    table: &Entity<TableState<HytaleServerList>>,
    cx: &mut App,
) -> Stateful<Div> {
    let icon = editable_server_icon(server, ViewMode::Cards, &data.backend_handle, cx);
    let theme = cx.theme();
    let id = server.id;
    let backend = data.backend_handle.clone();
    let table_id = table.entity_id();
    let target = SharedString::from(server.name.clone());
    let drag = HytaleCardDrag {
        table: table_id,
        name: target.clone(),
    };

    let menu = {
        let server = server.clone();
        let backend = backend.clone();
        Button::new(("hytale-server-menu", id.0))
            .ghost()
            .small()
            .icon(PandoraIcon::Menu)
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| server_menu_items(menu, &server, &backend))
    };

    v_flex()
        .id(("hytale-server-card", id.0))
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
        .cursor_grab()
        .on_drag(drag, |drag: &HytaleCardDrag, _, _, cx| {
            cx.new(|_| SimpleDragPreview {
                name: drag.name.clone(),
            })
        })
        .drag_over({
            let target = target.clone();
            move |style, drag: &HytaleCardDrag, _, cx| {
                if drag.table == table_id && drag.name != target {
                    style.border_color(cx.theme().primary).bg(cx.theme().primary.opacity(0.06))
                } else {
                    style
                }
            }
        })
        .on_drop({
            let table = table.clone();
            move |drag: &HytaleCardDrag, window, cx| {
                if drag.table == table_id {
                    HytaleServerList::move_server(&table, &drag.name, &target, window, cx);
                }
            }
        })
        .child(div().absolute().right_2().top_2().child(menu))
        .child(
            h_flex().w_full().gap_2().child(icon).child(
                v_flex()
                    .truncate()
                    .w_full()
                    .gap_0p5()
                    .pr_6()
                    .child(div().min_w_0().font_semibold().child(editable_server_name(server, data)))
                    .child(
                        div()
                            .truncate()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(server_details(server)),
                    )
                    .child(div().truncate().text_xs().text_color(theme.muted_foreground).child(listen_label(server))),
            ),
        )
        .child(
            h_flex()
                .gap_2()
                .flex_wrap()
                .child(status_or_retry(server, &backend, cx))
                .children(server_notice(server, false, cx)),
        )
        .child(
            h_flex().gap_2().child(power_button(server, &backend).flex_1().small()).child(
                Button::new(("hytale-open", id.0))
                    .flex_1()
                    .small()
                    .info()
                    .icon(PandoraIcon::Settings2)
                    .label(t::instance::view())
                    .on_click({
                        let name = server.name.clone();
                        move |_, window, cx| open_server(&name, window, cx)
                    }),
            ),
        )
}

fn render_empty_state(data: &DataEntities, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let data = data.clone();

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
                    .flex_1()
                    .min_w_0()
                    .child(div().text_sm().font_medium().child(title))
                    .child(div().text_xs().text_color(theme.muted_foreground).child(description)),
            )
    };

    div().size_full().flex().items_center().justify_center().p_8().child(
        v_flex()
            .max_w(px(460.0))
            .gap_6()
            .items_center()
            .child(default_server_icon(px(64.0), cx))
            .child(
                v_flex()
                    .items_center()
                    .gap_1()
                    .child(div().text_xl().font_semibold().child(t::hytale::server::empty_title()))
                    .child(
                        div()
                            .text_sm()
                            .text_center()
                            .text_color(theme.muted_foreground)
                            .child(t::hytale::server::empty_desc()),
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
                        t::hytale::server::feature_console(),
                        t::hytale::server::feature_console_desc(),
                    ))
                    .child(feature(
                        PandoraIcon::Puzzle,
                        t::hytale::server::feature_mods(),
                        t::hytale::server::feature_mods_desc(),
                    ))
                    .child(feature(
                        PandoraIcon::Archive,
                        t::hytale::server::feature_backups(),
                        t::hytale::server::feature_backups_desc(),
                    )),
            )
            .child(
                Button::new("hytale-add-first")
                    .success()
                    .large()
                    .icon(PandoraIcon::Plus)
                    .label(t::hytale::server::create_first())
                    .on_click(move |_, window, cx| open_add_dialog(&data, window, cx)),
            ),
    )
}

/// The list view's rows, kept in step with the servers as they change.
pub struct HytaleServerList {
    columns: Vec<Column>,
    pub items: Vec<HytaleServerSummary>,
    data: DataEntities,
    /// The column the user sorted by, which the rows keep to as servers change.
    order: ListOrder,
    _observe: Subscription,
}

impl HytaleServerList {
    /// The key this list's column widths are saved under.
    const COLUMN_WIDTHS_KEY: &'static str = "hytale_servers";

    fn create_table(data: &DataEntities, window: &mut Window, cx: &mut App) -> Entity<TableState<Self>> {
        let servers = data.hytale_servers.clone();
        cx.new(|cx| {
            list_order::remember_widths(cx, Self::COLUMN_WIDTHS_KEY, |list: &mut Self| &mut list.columns);
            let _observe = cx.observe(&servers, |table: &mut TableState<Self>, servers, cx| {
                let list = table.delegate_mut();
                list.items = servers.read(cx).servers.to_vec();
                sort_manual(&mut list.items, cx);
                list.apply_sort();
                cx.notify();
            });
            let mut items = servers.read(cx).servers.to_vec();
            sort_manual(&mut items, cx);
            let padding = Edges {
                top: px(1.),
                bottom: px(1.),
                left: px(8.),
                right: px(8.),
            };
            let mut list = Self {
                columns: vec![
                    Column::new("grip", "").width(26.).fixed_left().movable(false).resizable(false).p_0(),
                    list_order::controls_column(cx),
                    Column::new("name", t::instance::name())
                        .width(210.)
                        .movable(false)
                        .paddings(padding)
                        .sortable()
                        .resizable(true),
                    Column::new("version", t::server::column::version())
                        .width(120.)
                        .movable(false)
                        .paddings(padding)
                        .sortable()
                        .resizable(true),
                    Column::new("address", t::hytale::server::address_column())
                        .width(150.)
                        .movable(false)
                        .paddings(padding)
                        .sortable()
                        .resizable(true),
                    Column::new("status", t::server::column::status())
                        .width(150.)
                        .movable(false)
                        .paddings(padding)
                        .resizable(true),
                    Column::new("source", t::hytale::server::source())
                        .width(194.)
                        .movable(false)
                        .paddings(padding)
                        .resizable(true),
                    Column::new("remove", "").width(44.).paddings(padding).movable(false).resizable(false),
                ],
                items,
                data: data.clone(),
                order: Default::default(),
                _observe,
            };
            list_order::apply_widths(
                &mut list.columns,
                InterfaceConfig::get(cx).column_widths.get(Self::COLUMN_WIDTHS_KEY),
            );
            TableState::new(list, window, cx)
        })
    }

    fn save_order(&self, cx: &mut App) {
        InterfaceConfig::get_mut(cx).hytale_server_order =
            self.order.names(&self.items, |server| SharedString::from(server.name.clone()));
    }

    fn move_server(table: &Entity<TableState<Self>>, source: &str, target: &str, window: &mut Window, cx: &mut App) {
        table.update(cx, |table, cx| {
            let list = table.delegate_mut();
            if !move_item(&mut list.items, source, target, |server| &server.name) {
                return;
            }
            let sorted = !list.order.manual();
            list.order.clear();
            list.save_order(cx);
            if sorted {
                table.refresh(cx);
            }
            table.clear_selection(cx);
            window.refresh();
        });
    }

    fn apply_sort(&mut self) {
        self.order.refresh(&self.items, |server, key| match key {
            "name" => server.name.clone().into(),
            "version" => server.version.clone().unwrap_or_default().into(),
            "address" => server_address(server).into(),
            _ => SharedString::default(),
        });
    }
}

impl TableDelegate for HytaleServerList {
    fn columns_count(&self, _cx: &App) -> usize {
        self.columns.len()
    }

    fn rows_count(&self, _cx: &App) -> usize {
        self.items.len()
    }

    fn column(&self, col_ix: usize, _cx: &App) -> Column {
        self.columns[col_ix].clone()
    }

    fn render_th(
        &mut self,
        col_ix: usize,
        _window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let table = cx.entity();
        order_header(
            &self.columns[col_ix],
            self.order.manual(),
            move |save, _, cx| {
                table.update(cx, |table, cx| {
                    let list = table.delegate_mut();
                    if save {
                        list.save_order(cx);
                        sort_manual(&mut list.items, cx);
                    }
                    list.order.clear();
                    table.refresh(cx);
                    table.clear_selection(cx);
                    cx.notify();
                });
            },
            cx,
        )
    }

    fn render_tr(&mut self, row_ix: usize, _window: &mut Window, cx: &mut Context<TableState<Self>>) -> Stateful<Div> {
        let Some(target) = self.items.get(row_ix).filter(|_| self.order.manual()) else {
            return div().id(("row", row_ix));
        };
        let table = cx.entity();
        let target = target.name.clone();
        drop_row(cx.entity_id(), row_ix, move |source, window, cx| {
            Self::move_server(&table, source, &target, window, cx);
        })
    }

    fn perform_sort(
        &mut self,
        col_ix: usize,
        sort: ColumnSort,
        _window: &mut Window,
        _cx: &mut Context<TableState<Self>>,
    ) {
        self.order.sort_by(&self.columns[col_ix], sort);
        self.apply_sort();
    }

    fn render_td(
        &mut self,
        row_ix: usize,
        col_ix: usize,
        _window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let (Some(server), Some(column)) = (self.items.get(self.order.index(row_ix)), self.columns.get(col_ix)) else {
            return div().into_any_element();
        };
        let backend = self.data.backend_handle.clone();
        let id = server.id;
        let muted = cx.theme().muted_foreground;
        let view = InterfaceConfig::get(cx).hytale_servers_view_mode;
        let compact = view == ViewMode::Compact;
        let button_size = if compact {
            gpui_component::Size::XSmall
        } else {
            gpui_component::Size::Small
        };
        let text_cell = |text: Div| h_flex().size_full().child(text.truncate()).into_any_element();

        match column.key.as_ref() {
            "grip" if self.order.manual() => {
                drag_handle(cx.entity_id(), row_ix, SharedString::from(server.name.clone()), cx)
            },
            "name" => h_flex()
                .h_full()
                .gap_2()
                .items_center()
                .child(editable_server_icon(server, view, &backend, cx))
                .child(editable_server_name(server, &self.data))
                .into_any_element(),
            "version" => text_cell(div().child(SharedString::from(server.version.as_deref().unwrap_or("—")))),
            "address" => text_cell(div().font_family("Roboto Mono").text_sm().child(server_address(server))),
            "status" => h_flex()
                .h_full()
                .gap_2()
                .min_w_0()
                .child(status_or_retry(server, &backend, cx))
                .children(server_notice(server, true, cx))
                .into_any_element(),
            "source" => text_cell(div().text_sm().text_color(muted).child(source_label(server))),
            "controls" => h_flex()
                .size_full()
                .gap_1p5()
                .child(power_button(server, &backend).flex_1().with_size(button_size))
                .child(
                    Button::new(("hytale-view", id.0))
                        .flex_1()
                        .with_size(button_size)
                        .info()
                        .label(t::instance::view())
                        .on_click({
                            let name = server.name.clone();
                            move |_, window, cx| open_server(&name, window, cx)
                        }),
                )
                .child(
                    Button::new(("hytale-folder", id.0))
                        .compact()
                        .with_size(button_size)
                        .icon(PandoraIcon::FolderOpen)
                        .tooltip(t::server::action::open_folder())
                        .on_click({
                            let folder = server.server_dir.clone();
                            move |_, window, cx| {
                                cx.stop_propagation();
                                window.prevent_default();
                                crate::open_folder(&folder, window, cx);
                            }
                        }),
                )
                .into_any_element(),
            "remove" => {
                let name: SharedString = server.name.to_string().into();
                h_flex()
                    .size_full()
                    .items_center()
                    .child(
                        Button::new(("hytale-remove", id.0))
                            .danger()
                            .with_size(button_size)
                            .compact()
                            .icon(PandoraIcon::Trash2)
                            .tooltip(t::server::action::delete())
                            .disabled(server.status != InstanceStatus::NotRunning || server.updating)
                            .on_click(move |_: &ClickEvent, window, cx| {
                                cx.stop_propagation();
                                window.prevent_default();
                                open_delete_dialog(id, name.clone(), backend.clone(), window, cx);
                            }),
                    )
                    .into_any_element()
            },
            _ => div().into_any_element(),
        }
    }
}

pub fn open_delete_dialog(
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

pub fn open_backups(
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

pub fn open_package_dialog(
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

fn unique_name(base: &str, taken: &[String]) -> String {
    let free = |name: &str| !taken.iter().any(|taken| taken.eq_ignore_ascii_case(name));
    if free(base) {
        return base.to_string();
    }
    (2..).map(|n| format!("{base} ({n})")).find(|name| free(name)).unwrap()
}

#[cfg(test)]
mod tests {
    use super::unique_name;

    #[test]
    fn new_servers_get_a_free_name() {
        assert_eq!(unique_name("Hytale Server", &[]), "Hytale Server");
        let taken = vec!["hytale server".to_string(), "Hytale Server (2)".to_string()];
        assert_eq!(unique_name("Hytale Server", &taken), "Hytale Server (3)");
    }
}
