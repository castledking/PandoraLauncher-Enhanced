//! Horizon's instances and its servers, as cards or a list the way Minecraft's are.
use std::{path::Path, time::Duration};

use bridge::{
    horizon::{Instance, Request, Response, Server, ServerAction},
    instance::InstanceStatus,
    message::MessageToBackend,
};
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme, Disableable, Icon, IndexPath, Sizable, StyledExt, WindowExt,
    button::{Button, ButtonVariants},
    checkbox::Checkbox,
    h_flex,
    input::{Input, InputEvent, InputState},
    menu::{ContextMenuExt, DropdownMenu, PopupMenu, PopupMenuItem},
    select::{Select, SelectEvent, SelectState},
    table::{Column, ColumnSort, DataTable, TableDelegate, TableState},
    v_flex,
};
use schema::game::GameId;
use strum::IntoEnumIterator;

use crate::{
    component::{
        error_alert::ErrorAlert,
        glass::glass_card,
        instance_identity::{card_size, icon_size, managed_installation, name_button},
        instance_list::{delete_menu_item, folder_button},
        list_order::{self, ListLayout, ListOrder},
        named_dropdown::{NamedDropdown, NamedDropdownItem},
        reorderable::SimpleDragPreview,
        responsive_grid::ResponsiveGrid,
        welcome::Welcome,
    },
    entity::{DataEntities, horizon},
    icon::PandoraIcon,
    interface_config::{InterfaceConfig, ViewMode},
    modals::create_server::EULA_URL,
    pages::{
        page::Page,
        servers_page::{list_controls, status_pill},
    },
};

/// How much further the icons in the list are from the edge than from what's after them.
const ICON_INSET: Pixels = px(8.);
/// How often the servers are looked at while their page is open.
const SERVER_POLL: Duration = Duration::from_secs(3);

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ListKind {
    Instances,
    Servers,
}

impl ListKind {
    fn view(self, cx: &App) -> ViewMode {
        let config = InterfaceConfig::get(cx);
        match self {
            Self::Instances => config.horizon_instances_view_mode,
            Self::Servers => config.horizon_servers_view_mode,
        }
    }

    fn order(self, cx: &App) -> &[SharedString] {
        let config = InterfaceConfig::get(cx);
        match self {
            Self::Instances => &config.horizon_instance_order,
            Self::Servers => &config.horizon_server_order,
        }
    }

    fn order_mut(self, cx: &mut App) -> &mut Vec<SharedString> {
        let config = InterfaceConfig::get_mut(cx);
        match self {
            Self::Instances => &mut config.horizon_instance_order,
            Self::Servers => &mut config.horizon_server_order,
        }
    }

    fn set_view(self, view: ViewMode, cx: &mut App) {
        let config = InterfaceConfig::get_mut(cx);
        match self {
            Self::Instances => config.horizon_instances_view_mode = view,
            Self::Servers => config.horizon_servers_view_mode = view,
        }
    }
}

pub struct HorizonListPage {
    kind: ListKind,
    data: DataEntities,
    table: Entity<TableState<HorizonList>>,
    view_dropdown: Entity<SelectState<NamedDropdown<ViewMode>>>,
    _poll: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl HorizonListPage {
    pub fn new(kind: ListKind, data: &DataEntities, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let view_dropdown = cx.new(|cx| {
            let items: Vec<_> = ViewMode::iter()
                .map(|view| NamedDropdownItem {
                    name: view.name(),
                    item: view,
                })
                .collect();
            let row = items.iter().position(|item| item.item == kind.view(cx)).unwrap_or(0);
            SelectState::new(NamedDropdown::new(items), Some(IndexPath::new(row)), window, cx)
        });
        let mut subscriptions = super::keep_fresh(data, window, cx);
        subscriptions.push(cx.subscribe(
            &view_dropdown,
            move |_, _, event: &SelectEvent<NamedDropdown<ViewMode>>, cx| {
                if let SelectEvent::Confirm(Some(view)) = event {
                    kind.set_view(*view, cx);
                    cx.notify();
                }
            },
        ));
        // A server can be started, stopped or crash without Pandora having a hand in it
        let poll = (kind == ListKind::Servers).then(|| {
            let state = data.horizon.downgrade();
            cx.spawn(async move |_, cx| {
                loop {
                    cx.background_executor().timer(SERVER_POLL).await;
                    if state.update(cx, |state, cx| state.refresh_servers(cx)).is_err() {
                        break;
                    }
                }
            })
        });
        Self {
            kind,
            data: data.clone(),
            table: HorizonList::create_table(kind, data, window, cx),
            view_dropdown,
            _poll: poll,
            _subscriptions: subscriptions,
        }
    }

    fn create_button(&self) -> Button {
        let data = self.data.clone();
        match self.kind {
            ListKind::Instances => Button::new("horizon-create")
                .label(t::instance::create())
                .on_click(move |_, window, cx| open_create_instance(&data, window, cx)),
            ListKind::Servers => Button::new("horizon-create")
                .label(t::server::create::title())
                .on_click(move |_, window, cx| open_create_server(&data, window, cx)),
        }
        .success()
        .icon(PandoraIcon::Plus)
    }

    fn render_empty_state(&self) -> impl IntoElement {
        let icon = |icon: PandoraIcon| Icon::new(icon).size_8();
        let create = self.create_button().large();
        match self.kind {
            ListKind::Instances => Welcome::new(
                icon(PandoraIcon::Box),
                t::horizon::instances::empty_title(),
                t::horizon::instances::empty_body(),
            )
            .feature(PandoraIcon::Rocket, t::horizon::welcome::play(), t::horizon::welcome::play_desc())
            .feature(PandoraIcon::Puzzle, t::horizon::welcome::mods(), t::horizon::welcome::mods_desc())
            .feature(
                PandoraIcon::Layers,
                t::horizon::instances::separate(),
                t::horizon::instances::separate_desc(),
            )
            .action(create.label(t::horizon::instances::create_first())),
            ListKind::Servers => Welcome::new(
                icon(PandoraIcon::Server),
                t::server::list::empty_title(),
                t::horizon::servers::empty_body(),
            )
            .feature(
                PandoraIcon::ChartNoAxesCombined,
                t::horizon::servers::panel(),
                t::horizon::servers::panel_desc(),
            )
            .feature(PandoraIcon::Users, t::horizon::servers::friends(), t::horizon::servers::friends_desc())
            .feature(PandoraIcon::Archive, t::horizon::servers::backups(), t::horizon::servers::backups_desc())
            .action(create.label(t::server::list::create_first())),
        }
    }
}

impl Page for HorizonListPage {
    fn controls(&mut self, _: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if super::not_connected(&self.data, cx).is_some() {
            return None;
        }
        let open = super::launcher::menu(&self.data, cx);
        let list = self.table.read(cx).delegate();
        let summary = (self.kind == ListKind::Servers && !list.items.is_empty()).then(|| {
            let running = list.items.iter().filter(|item| item.status(&self.data, cx) == InstanceStatus::Running);
            t::server::list::summary(list.items.len(), running.count())
        });
        let buttons = [self.create_button().into_any_element(), open.into_any_element()];
        Some(list_controls(buttons, &self.view_dropdown, summary, cx).into_any_element())
    }

    fn on_glass(&self, cx: &App) -> bool {
        !self.scrollable(cx) || crate::component::glass::has_background(cx)
    }

    fn scrollable(&self, cx: &App) -> bool {
        self.kind.view(cx) == ViewMode::Cards || self.table.read(cx).delegate().items.is_empty()
    }
}

impl Render for HorizonListPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(welcome) = super::not_connected(&self.data, cx) {
            let problem = super::connection_problem(&self.data, cx);
            return v_flex()
                .size_full()
                .when_some(problem, |page, problem| {
                    page.child(div().p_4().child(ErrorAlert::new(t::horizon::open_error().into(), problem)))
                })
                .child(welcome)
                .into_any_element();
        }
        if self.table.read(cx).delegate().items.is_empty() {
            return self.render_empty_state().into_any_element();
        }
        match self.kind.view(cx) {
            ViewMode::Cards => {
                let items = self.table.read(cx).delegate().items.clone();
                let cards: Vec<_> = items
                    .iter()
                    .enumerate()
                    .map(|(index, item)| render_card(index, self.kind, item, &self.data, &self.table, cx))
                    .collect();
                v_flex()
                    .size_full()
                    .p_4()
                    .child(ResponsiveGrid::new(card_size(cx)).size_full().gap_4().children(cards))
                    .into_any_element()
            },
            // The table brings its own scrolling and header
            view => HorizonList::show(&self.table, view, cx).into_any_element(),
        }
    }
}

#[derive(Clone)]
pub(super) enum Item {
    Instance(Instance),
    Server(Server),
}

impl Item {
    /// What it's known by in the saved order, which a rename doesn't change.
    fn key(&self) -> &str {
        match self {
            Self::Instance(instance) => &instance.id,
            Self::Server(server) => server.dir.to_str().unwrap_or(&server.name),
        }
    }

    fn name(&self) -> &str {
        match self {
            Self::Instance(instance) => &instance.name,
            Self::Server(server) => &server.name,
        }
    }

    fn folder(&self) -> &Path {
        match self {
            Self::Instance(instance) => &instance.home,
            Self::Server(server) => &server.dir,
        }
    }

    fn status(&self, data: &DataEntities, cx: &App) -> InstanceStatus {
        let state = data.horizon.read(cx);
        match self {
            Self::Instance(instance) => state.status(&instance.id),
            Self::Server(server) => state.server_status(server),
        }
    }
}

fn version_label(instance: &Instance) -> SharedString {
    match instance.version_label.as_ref().or(instance.version.as_ref()) {
        Some(version) => version.clone().into(),
        None => t::horizon::instances::newest_version().into(),
    }
}

fn playtime_label(instance: &Instance) -> SharedString {
    if instance.played_secs == 0 {
        t::horizon::instances::not_played().into()
    } else {
        t::horizon::instances::played(&crate::pages::instance::quickplay_subpage::format_playtime(instance.played_secs))
            .into()
    }
}

/// Horizon's mark on a tinted square, or a server's.
fn item_icon(item: &Item, view: ViewMode, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let size = icon_size(view, cx);
    let picture = match item {
        Item::Instance(_) if view == ViewMode::Cards => crate::ui::game_icon_at(GameId::Horizon, size * 0.6),
        Item::Instance(_) => return crate::ui::game_icon_at(GameId::Horizon, size),
        Item::Server(_) if view == ViewMode::Cards => Icon::new(PandoraIcon::Server).size_6().into_any_element(),
        Item::Server(_) => return Icon::new(PandoraIcon::Server).size(size).into_any_element(),
    };
    div()
        .size(size)
        .flex_shrink_0()
        .rounded(theme.radius)
        .bg(theme.primary.opacity(0.12))
        .text_color(theme.primary)
        .flex()
        .items_center()
        .justify_center()
        .child(picture)
        .into_any_element()
}

/// The name, which renames an instance when it's clicked. Horizon has no way to rename a server.
fn item_name(index: usize, item: &Item, data: &DataEntities, cx: &App) -> AnyElement {
    match item {
        Item::Instance(instance) => {
            let managed = !instance.can_delete();
            let instance = instance.clone();
            let data = data.clone();
            let name = name_button(("rename-instance", index), instance.name.clone().into(), move |window, cx| {
                rename(&instance, &data, window, cx)
            });
            h_flex()
                .min_w_0()
                .gap_1p5()
                .child(name)
                .when(managed, |row| row.child(managed_installation(index, cx)))
                .into_any_element()
        },
        Item::Server(server) => div()
            .min_w_0()
            .truncate()
            .child(SharedString::from(server.name.clone()))
            .into_any_element(),
    }
}

fn rename(instance: &Instance, data: &DataEntities, window: &mut Window, cx: &mut App) {
    let id = instance.id.clone();
    let data = data.clone();
    let current = SharedString::from(instance.name.clone());
    crate::modals::rename_instance::open_rename_dialog(current, window, cx, move |name, window, cx| {
        if name.is_empty() {
            return Err(t::horizon::instances::name_empty());
        }
        let request = Request::RenameInstance {
            id: id.clone(),
            name: name.to_owned(),
        };
        horizon::change(&data, request, t::horizon::change_error(), false, window, cx, |_, _, _| {});
        Ok(())
    });
}

pub(super) fn duplicate(instance: &Instance, data: &DataEntities, window: &mut Window, cx: &mut App) {
    let (id, home) = (instance.id.clone(), instance.home.clone());
    let data = data.clone();
    let suggested = t::instance::duplicate::copy_of(&instance.name).into();
    let title = t::instance::duplicate::title();
    let confirm = t::instance::duplicate::action();
    crate::modals::rename_instance::open_name_dialog(title, confirm, suggested, window, cx, move |name, window, cx| {
        if name.is_empty() {
            return Err(t::horizon::instances::name_empty());
        }
        let request = Request::CopyInstance {
            id: id.clone(),
            name: name.to_owned(),
        };
        let home = home.clone();
        let error = t::instance::duplicate::error();
        horizon::change(&data, request, error, true, window, cx, move |answer, _, cx| {
            // What Pandora keeps of its settings goes along
            if let Response::Created { home: copy, .. } = answer {
                let saved = &mut InterfaceConfig::get_mut(cx).workspace.horizon_play;
                if let Some(options) = saved.get(&home).cloned() {
                    saved.insert(copy, options);
                }
            }
        });
        Ok(())
    });
}

/// Asks where a shortcut that plays an instance goes.
pub(super) fn create_shortcut(instance: &Instance, data: &DataEntities, cx: &mut App) {
    let user_dirs = directories::UserDirs::new();
    let desktop = user_dirs.as_ref().and_then(directories::UserDirs::desktop_dir);
    let extension = if cfg!(target_os = "windows") {
        "lnk"
    } else if cfg!(target_os = "macos") {
        "app"
    } else {
        "desktop"
    };
    let suggested = format!("{}.{extension}", instance.name);
    let receiver = cx.prompt_for_new_path(desktop.unwrap_or(std::path::Path::new(".")), Some(&suggested));
    let backend = data.backend_handle.clone();
    let (id, name) = (instance.id.clone(), instance.name.clone());
    cx.spawn(async move |_| {
        if let Ok(Ok(Some(path))) = receiver.await {
            backend.send(MessageToBackend::CreateHorizonShortcut { id, name, path });
        }
    })
    .detach();
}

fn manage(server: &Server, action: ServerAction, data: &DataEntities, window: &mut Window, cx: &mut App) {
    let request = Request::Manage {
        dir: server.dir.clone(),
        action,
    };
    let error = match action {
        ServerAction::Start => t::server::action::start_error(),
        _ => t::horizon::change_error(),
    };
    horizon::change(data, request, error, true, window, cx, move |_, window, cx| {
        if action == ServerAction::Backup {
            let message = SharedString::from(t::horizon::servers::backed_up());
            window.push_notification((gpui_component::notification::NotificationType::Success, message), cx);
        }
    });
}

/// Start, or stop when it's running.
pub(super) fn power_button(index: usize, item: &Item, data: &DataEntities, cx: &App) -> Button {
    let status = item.status(data, cx);
    let button = Button::new(("horizon-power", index));
    let data = data.clone();
    let item = item.clone();
    match (status, &item) {
        (InstanceStatus::NotRunning, _) => button
            .success()
            .icon(PandoraIcon::Play)
            .label(t::server::action::start())
            .on_click(move |_, window, cx| match &item {
                Item::Instance(instance) => horizon::play(&data, instance, window, cx),
                Item::Server(server) => manage(server, ServerAction::Start, &data, window, cx),
            }),
        (InstanceStatus::Running, Item::Instance(_)) => button
            .danger()
            .icon(PandoraIcon::Close)
            .label(t::instance::kill())
            .on_click(move |_, _, cx| {
                if let Item::Instance(instance) = &item {
                    data.horizon.update(cx, |state, cx| state.stop_game(&instance.id, cx));
                }
            }),
        (InstanceStatus::Running, Item::Server(_)) => button
            .danger()
            .icon(PandoraIcon::Close)
            .label(t::server::action::stop())
            .on_click(move |_, window, cx| {
                if let Item::Server(server) = &item {
                    manage(server, ServerAction::Stop, &data, window, cx);
                }
            }),
        (InstanceStatus::Launching, _) => button
            .warning()
            .icon(PandoraIcon::Loader)
            .label(t::server::status::starting())
            .disabled(true),
        (InstanceStatus::Stopping, _) => button
            .danger()
            .icon(PandoraIcon::Loader)
            .label(t::server::status::stopping())
            .disabled(true),
    }
}

/// What there is to do with it besides starting it: an instance's own page, and for a server
/// its panel, which only answers while the server runs. The icon comes separately, as the list
/// has no room for it.
fn second_button(index: usize, item: &Item, data: &DataEntities, cx: &App) -> (PandoraIcon, Button) {
    let running = item.status(data, cx) == InstanceStatus::Running;
    let button = Button::new(("horizon-second", index)).info();
    let data = data.clone();
    match item {
        Item::Instance(instance) => {
            let id = instance.id.clone();
            let button = button
                .label(t::instance::view())
                .on_click(move |_, window, cx| super::instance::open(&id, window, cx));
            (PandoraIcon::Settings2, button)
        },
        Item::Server(server) => {
            let dir = server.dir.clone();
            let button = button
                .label(t::horizon::servers::manage())
                .disabled(!running)
                .when(!running, |button| button.tooltip(t::horizon::servers::manage_stopped()))
                .on_click(move |_, window, cx| {
                    let request = Request::Panel(dir.clone());
                    horizon::change(&data, request, t::horizon::change_error(), false, window, cx, |answer, _, cx| {
                        if let Response::Link(link) = answer {
                            cx.open_url(&link);
                        }
                    });
                });
            (PandoraIcon::Settings2, button)
        },
    }
}

fn menu_items(menu: PopupMenu, item: &Item, data: &DataEntities, cx: &App) -> PopupMenu {
    let status = item.status(data, cx);
    let folder = item.folder().to_path_buf();
    let open_folder = PopupMenuItem::new(match item {
        Item::Instance(_) => t::horizon::open_folder(),
        Item::Server(_) => t::server::action::open_folder(),
    })
    .icon(PandoraIcon::FolderOpen)
    .on_click(move |_, window, cx| crate::open_folder(&folder, window, cx));
    let menu = menu.item(open_folder);
    match item {
        Item::Instance(instance) => menu
            .item(PopupMenuItem::new(t::common::rename()).icon(PandoraIcon::Pencil).on_click({
                let instance = instance.clone();
                let data = data.clone();
                move |_, window, cx| rename(&instance, &data, window, cx)
            }))
            .item(PopupMenuItem::new(t::horizon::launch_options()).icon(PandoraIcon::Settings2).on_click({
                let id = instance.id.clone();
                move |_, window, cx| super::instance::open_settings(&id, window, cx)
            }))
            .when(instance.takes_content() && !data.horizon.read(cx).versions.is_empty(), |menu| {
                let instance = instance.clone();
                let data = data.clone();
                menu.item(
                    PopupMenuItem::new(t::horizon::change_version())
                        .icon(PandoraIcon::Layers)
                        .disabled(status != InstanceStatus::NotRunning)
                        .on_click(move |_, window, cx| super::launcher::change_version(&data, &instance, window, cx)),
                )
            })
            .when(instance.can_delete(), |menu| {
                let label = t::instance::delete();
                menu.separator()
                    .item(remove_item(label, status == InstanceStatus::NotRunning, item, data))
            }),
        Item::Server(server) => {
            let action = |label: &'static str, action: ServerAction| {
                let server = server.clone();
                let data = data.clone();
                PopupMenuItem::new(label).on_click(move |_, window, cx| manage(&server, action, &data, window, cx))
            };
            let working = data.horizon.read(cx).working_on(server);
            menu.item(action(t::horizon::servers::back_up(), ServerAction::Backup).disabled(working))
                .item(
                    action(t::server::action::restart(), ServerAction::Restart)
                        .disabled(status != InstanceStatus::Running),
                )
                .separator()
                .item(remove_item(
                    t::horizon::servers::forget(),
                    status == InstanceStatus::NotRunning && !working,
                    item,
                    data,
                ))
        },
    }
}

/// In red like other games' delete, or greyed out while it can't be done.
fn remove_item(label: &'static str, possible: bool, item: &Item, data: &DataEntities) -> PopupMenuItem {
    if !possible {
        return PopupMenuItem::new(label).icon(PandoraIcon::Trash2).disabled(true);
    }
    let item = item.clone();
    let data = data.clone();
    delete_menu_item(label).on_click(move |_, window, cx| {
        if window.modifiers().shift && InterfaceConfig::get(cx).quick_delete_instance {
            remove(&item, &data, window, cx);
        } else {
            open_remove_dialog(&item, &data, window, cx);
        }
    })
}

fn remove(item: &Item, data: &DataEntities, window: &mut Window, cx: &mut App) {
    let request = match item {
        Item::Instance(instance) => {
            if !instance.can_delete() || item.status(data, cx) != InstanceStatus::NotRunning {
                return;
            }
            Request::DeleteInstance {
                id: instance.id.clone(),
                home: instance.home.clone(),
            }
        },
        Item::Server(server) => Request::ForgetServer(server.dir.clone()),
    };
    let home = match &request {
        Request::DeleteInstance { home, .. } => Some(home.clone()),
        _ => None,
    };
    horizon::change(data, request, t::horizon::change_error(), false, window, cx, move |_, _, cx| {
        if let Some(home) = home {
            InterfaceConfig::get_mut(cx).workspace.horizon_play.remove(&home);
        }
    });
}

pub(super) fn menu_button(
    index: usize,
    item: &Item,
    data: &DataEntities,
    size: gpui_component::Size,
) -> impl IntoElement {
    let item = item.clone();
    let data = data.clone();
    Button::new(("horizon-menu", index))
        .ghost()
        .with_size(size)
        .icon(PandoraIcon::Menu)
        .tooltip(match item {
            Item::Instance(_) => t::horizon::instance_actions(),
            Item::Server(_) => t::horizon::server_actions(),
        })
        .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, cx| menu_items(menu, &item, &data, cx))
}

/// Deletes an instance or takes a server off the list, when the settings have that beside the menu.
fn delete_button_for(index: usize, item: &Item, data: &DataEntities, cx: &App) -> Option<Button> {
    let (label, possible) = match item {
        Item::Instance(instance) => (t::instance::delete(), instance.can_delete()),
        Item::Server(_) => (t::horizon::servers::forget(), true),
    };
    if !possible || !ListLayout::current(cx).delete {
        return None;
    }
    let working = matches!(item, Item::Server(server) if data.horizon.read(cx).working_on(server));
    let stopped = item.status(data, cx) == InstanceStatus::NotRunning;
    let (item, data) = (item.clone(), data.clone());
    let button = list_order::delete_button(("horizon-delete", index), label).disabled(!stopped || working);
    Some(button.on_click(move |click, window, cx| {
        cx.stop_propagation();
        if click.modifiers().shift && InterfaceConfig::get(cx).quick_delete_instance {
            remove(&item, &data, window, cx);
        } else {
            open_remove_dialog(&item, &data, window, cx);
        }
    }))
}

pub(super) fn open_remove_dialog(item: &Item, data: &DataEntities, window: &mut Window, cx: &mut App) {
    let (title, description, label) = match item {
        Item::Instance(instance) => (
            t::instance::delete_dialog::title(&instance.name),
            t::horizon::instances::delete_desc(),
            t::instance::delete(),
        ),
        Item::Server(server) => (
            t::horizon::servers::forget_title(&server.name),
            t::horizon::servers::forget_desc(),
            t::horizon::servers::forget(),
        ),
    };
    let item = item.clone();
    let data = data.clone();
    window.open_dialog(cx, move |dialog, _, cx| {
        let item = item.clone();
        let data = data.clone();
        dialog
            .title(SharedString::from(title.clone()))
            .child(
                v_flex()
                    .gap_2()
                    .child(
                        h_flex()
                            .gap_2()
                            .text_sm()
                            .child(Icon::new(PandoraIcon::FolderOpen).size_4().flex_shrink_0())
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_ellipsis_start()
                                    .child(item.folder().display().to_string()),
                            ),
                    )
                    .child(div().text_sm().text_color(cx.theme().muted_foreground).child(description)),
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
                    .child(Button::new("remove").flex_1().danger().icon(PandoraIcon::Trash2).label(label).on_click(
                        move |_, window, cx| {
                            window.close_dialog(cx);
                            remove(&item, &data, window, cx);
                        },
                    )),
            )
    });
}

/// A card being dragged to where another one is.
#[derive(Clone)]
struct CardDrag {
    kind: ListKind,
    key: SharedString,
    name: SharedString,
}

fn render_card(
    index: usize,
    kind: ListKind,
    item: &Item,
    data: &DataEntities,
    table: &Entity<TableState<HorizonList>>,
    cx: &mut App,
) -> AnyElement {
    let drag = CardDrag {
        kind,
        key: item.key().to_owned().into(),
        name: item.name().to_owned().into(),
    };
    let target = drag.key.clone();
    let over = target.clone();
    let table = table.clone();
    let status = item.status(data, cx);
    let theme = cx.theme();
    let line = |text: SharedString| div().truncate().text_xs().text_color(theme.muted_foreground).child(text);
    let (second_icon, second) = second_button(index, item, data, cx);
    let details = match item {
        Item::Instance(instance) => vec![line(version_label(instance)), line(playtime_label(instance))],
        Item::Server(server) => vec![line(server.dir.to_string_lossy().into_owned().into())],
    };

    v_flex()
        .id(("horizon-card", index))
        .relative()
        .flex_1()
        .p_2()
        .gap_2()
        .w_full()
        .min_w_0()
        .border_1()
        .border_color(if status == InstanceStatus::Running {
            theme.success.opacity(0.5)
        } else {
            theme.border
        })
        .rounded(theme.radius_lg)
        .child(glass_card(cx))
        .child(
            v_flex()
                .absolute()
                .right_2()
                .top_2()
                .gap_1()
                .child(
                    h_flex()
                        .child(menu_button(index, item, data, gpui_component::Size::Small))
                        .children(delete_button_for(index, item, data, cx).map(|button| button.small())),
                )
                .child(folder_button(("horizon-card-folder", index), item.folder().to_path_buf())),
        )
        .child(
            h_flex().w_full().gap_2().child(item_icon(item, ViewMode::Cards, cx)).child(
                v_flex()
                    .truncate()
                    .w_full()
                    .gap_0p5()
                    .pr(ListLayout::current(cx).corner_width())
                    .child(div().min_w_0().font_semibold().child(item_name(index, item, data, cx)))
                    .children(details),
            ),
        )
        .when(matches!(item, Item::Server(_)), |card| {
            card.child(h_flex().child(status_pill(status, cx)))
        })
        .child(
            h_flex()
                .gap_2()
                .child(power_button(index, item, data, cx).flex_1().small())
                .child(second.icon(second_icon).flex_1().small()),
        )
        .cursor_grab()
        .on_drag(drag, |drag, _, _, cx| {
            cx.new(|_| SimpleDragPreview {
                name: drag.name.clone(),
            })
        })
        .drag_over(move |style, drag: &CardDrag, _, cx| {
            if drag.kind == kind && drag.key != over {
                style.border_color(cx.theme().primary).bg(cx.theme().primary.opacity(0.06))
            } else {
                style
            }
        })
        .on_drop(move |drag: &CardDrag, window, cx| {
            if drag.kind == kind {
                table.update(cx, |table, cx| HorizonList::move_item(table, &drag.key, &target, cx));
                window.refresh();
            }
        })
        .context_menu({
            let item = item.clone();
            let data = data.clone();
            move |menu, _, cx| menu_items(menu, &item, &data, cx)
        })
        .into_any_element()
}

/// The rows of the list view, and the items of the cards.
struct HorizonList {
    kind: ListKind,
    view: ViewMode,
    layout: ListLayout,
    columns: Vec<Column>,
    items: Vec<Item>,
    data: DataEntities,
    order: ListOrder,
    _observe: Subscription,
}

impl HorizonList {
    fn create_table(
        kind: ListKind,
        data: &DataEntities,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<TableState<Self>> {
        cx.new(|cx| {
            list_order::remember_widths(cx, Self::widths_key(kind), |list: &mut Self| &mut list.columns);
            let _observe = cx.observe(&data.horizon, |table: &mut TableState<Self>, _, cx| {
                table.delegate_mut().update(cx);
                cx.notify();
            });
            let view = kind.view(cx);
            let mut list = Self {
                kind,
                view,
                layout: ListLayout::current(cx),
                columns: Self::columns(kind, view, cx),
                items: Vec::new(),
                data: data.clone(),
                order: Default::default(),
                _observe,
            };
            list.update(cx);
            TableState::new(list, window, cx)
        })
    }

    fn widths_key(kind: ListKind) -> &'static str {
        match kind {
            ListKind::Instances => "horizon_instances",
            ListKind::Servers => "horizon_servers",
        }
    }

    fn columns(kind: ListKind, view: ViewMode, cx: &App) -> Vec<Column> {
        let column = |key: &'static str, title: &'static str, width: f32| {
            Column::new(key, title).width(width).movable(false).paddings(Edges {
                top: px(1.),
                bottom: px(1.),
                left: px(8.),
                right: px(8.),
            })
        };
        let layout = ListLayout::current(cx);
        let grip = layout.edit.then(|| column("grip", "", 26.).fixed_left().resizable(false).p_0());
        let mut columns = Vec::from_iter(grip);
        columns.extend(list_order::icon_column(view, cx).map(|column| {
            // Without a handle before them they'd be right at the edge
            let width = column.width + if layout.edit { px(0.) } else { ICON_INSET };
            column.width(width)
        }));
        columns.extend([
            list_order::controls_column(cx),
            // Keep actions visible while scrolling through the metadata.
            column("menu", "", layout.menu_width()).fixed_left().resizable(false).selectable(false).p_0(),
            column("name", t::instance::name(), 220.).sortable(),
        ]);
        match kind {
            ListKind::Instances => columns.extend([
                column("version", t::instance::version(), 220.).sortable(),
                column("playtime", t::horizon::instances::playtime(), 170.),
            ]),
            ListKind::Servers => columns.extend([
                column("status", t::server::column::status(), 130.),
                column("folder", t::horizon::folder(), 320.).sortable(),
            ]),
        }
        list_order::apply_widths(&mut columns, InterfaceConfig::get(cx).column_widths.get(Self::widths_key(kind)));
        columns
    }

    /// The list as one of its densities, which don't have the same columns.
    fn show(table: &Entity<TableState<Self>>, view: ViewMode, cx: &mut App) -> impl IntoElement {
        table.update(cx, |table, cx| {
            let list = table.delegate_mut();
            let layout = ListLayout::current(cx);
            if list.view != view || list.layout != layout {
                list.view = view;
                list.layout = layout;
                list.columns = Self::columns(list.kind, view, cx);
                table.refresh(cx);
            }
        });
        let table = DataTable::new(table)
            .with_size(view.row_height(cx))
            .bordered(false)
            .scrollbar_visible(true, true);
        list_order::list_on_glass(table, cx)
    }

    fn update(&mut self, cx: &App) {
        let state = self.data.horizon.read(cx);
        self.items = match self.kind {
            ListKind::Instances => state.instances.iter().cloned().map(Item::Instance).collect(),
            ListKind::Servers => state.servers.iter().cloned().map(Item::Server).collect(),
        };
        // What hasn't been moved stays the way Horizon has it, after the rest
        list_order::sort_manual(&mut self.items, self.kind.order(cx), Item::key, |_| ());
        self.apply_sort();
    }

    /// Moves an item to where another one is.
    fn move_item(table: &mut TableState<Self>, source: &str, target: &str, cx: &mut Context<TableState<Self>>) {
        let list = table.delegate_mut();
        if !list_order::move_item(&mut list.items, source, target, Item::key) {
            return;
        }
        // A card drag can replace a sort that was active in the list view.
        let sorted = !list.order.manual();
        list.order.clear();
        list.save_order(cx);
        if sorted {
            table.refresh(cx);
        }
        table.clear_selection(cx);
        cx.notify();
    }

    fn save_order(&self, cx: &mut App) {
        *self.kind.order_mut(cx) = self.order.names(&self.items, |item| item.key().to_owned().into());
    }

    fn apply_sort(&mut self) {
        self.order.refresh(&self.items, |item, key| match (key, item) {
            ("version", Item::Instance(instance)) => version_label(instance),
            ("folder", _) => item.folder().to_string_lossy().into_owned().into(),
            _ => item.name().to_owned().into(),
        });
    }
}

impl TableDelegate for HorizonList {
    fn columns_count(&self, _: &App) -> usize {
        self.columns.len()
    }

    fn rows_count(&self, _: &App) -> usize {
        self.items.len()
    }

    fn column(&self, index: usize, _: &App) -> Column {
        self.order.column(&self.columns[index])
    }

    fn render_th(&mut self, index: usize, _: &mut Window, cx: &mut Context<TableState<Self>>) -> impl IntoElement {
        let table = cx.entity();
        list_order::order_header(
            &self.columns[index],
            self.order.manual(),
            move |save, _, cx| {
                table.update(cx, |table, cx| {
                    let list = table.delegate_mut();
                    if save {
                        list.save_order(cx);
                    }
                    list.order.clear();
                    list.update(cx);
                    table.refresh(cx);
                    table.clear_selection(cx);
                });
            },
            cx,
        )
    }

    fn render_tr(&mut self, row: usize, _: &mut Window, cx: &mut Context<TableState<Self>>) -> Stateful<Div> {
        let Some(item) = self.items.get(row).filter(|_| self.order.manual()) else {
            return div().id(("row", row));
        };
        let table = cx.entity();
        let target = item.key().to_owned();
        list_order::drop_row(cx.entity_id(), row, move |source, _, cx| {
            table.update(cx, |table, cx| Self::move_item(table, source, &target, cx));
        })
    }

    fn context_menu(
        &mut self,
        row: usize,
        menu: PopupMenu,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> PopupMenu {
        match self.items.get(self.order.index(row)) {
            Some(item) => menu_items(menu, item, &self.data, cx),
            None => menu,
        }
    }

    fn perform_sort(&mut self, index: usize, sort: ColumnSort, _: &mut Window, _: &mut Context<TableState<Self>>) {
        self.order.sort_by(&self.columns[index], sort);
        self.apply_sort();
    }

    fn render_td(
        &mut self,
        row: usize,
        column: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let row = self.order.index(row);
        let (Some(item), Some(column)) = (self.items.get(row), self.columns.get(column)) else {
            return div().into_any_element();
        };
        let view = self.view;
        let size = if view == ViewMode::Compact {
            gpui_component::Size::XSmall
        } else {
            gpui_component::Size::Small
        };
        let cell = || h_flex().size_full().min_w_0();
        let text = |text: SharedString| {
            let text = div().truncate().text_sm().text_color(cx.theme().muted_foreground).child(text);
            cell().child(text).into_any_element()
        };
        match (column.key.as_ref(), item) {
            ("controls", _) => {
                let folder = item.folder().to_path_buf();
                cell()
                    .gap_1p5()
                    .child(power_button(row, item, &self.data, cx).flex_1().with_size(size))
                    .child(second_button(row, item, &self.data, cx).1.flex_1().with_size(size))
                    .child(
                        Button::new(("horizon-folder", row))
                            .compact()
                            .with_size(size)
                            .icon(PandoraIcon::FolderOpen)
                            .tooltip(t::horizon::open_folder())
                            .on_click(move |_, window, cx| crate::open_folder(&folder, window, cx)),
                    )
                    .into_any_element()
            },
            ("icon", _) => cell()
                .when(!self.layout.edit, |cell| cell.pl(ICON_INSET))
                .justify_center()
                .child(item_icon(item, view, cx))
                .into_any_element(),
            ("name", _) => cell().gap_2().child(item_name(row, item, &self.data, cx)).into_any_element(),
            ("version", Item::Instance(instance)) => text(version_label(instance)),
            ("playtime", Item::Instance(instance)) => text(playtime_label(instance)),
            ("grip", _) if self.order.manual() => {
                let (key, name) = (item.key().to_owned().into(), item.name().to_owned().into());
                list_order::drag_handle_for(cx.entity_id(), row, key, name, cx)
            },
            ("status", _) => cell().child(status_pill(item.status(&self.data, cx), cx)).into_any_element(),
            ("folder", _) => text(item.folder().to_string_lossy().into_owned().into()),
            ("menu", _) => cell()
                .justify_center()
                .child(menu_button(row, item, &self.data, size))
                .children(delete_button_for(row, item, &self.data, cx).map(|button| button.with_size(size)))
                .into_any_element(),
            _ => div().into_any_element(),
        }
    }
}

struct CreateState {
    data: DataEntities,
    kind: ListKind,
    name: Entity<InputState>,
    version: Option<super::launcher::VersionSelect>,
    operator: Entity<InputState>,
    accept_eula: bool,
    _subscriptions: Vec<Subscription>,
}

fn open_create_instance(data: &DataEntities, window: &mut Window, cx: &mut App) {
    open_create(ListKind::Instances, data, window, cx);
}

fn open_create_server(data: &DataEntities, window: &mut Window, cx: &mut App) {
    open_create(ListKind::Servers, data, window, cx);
}

fn open_create(kind: ListKind, data: &DataEntities, window: &mut Window, cx: &mut App) {
    // Whoever is signed in is most likely who'll run it
    let account = data.accounts.read(cx).selected_account.clone();
    let hide_names = InterfaceConfig::get(cx).hide_usernames;
    let player = account
        .filter(|account| !account.offline && !hide_names)
        .map(|account| account.username.to_string());
    let state = cx.new(|cx| {
        let name = cx.new(|cx| {
            InputState::new(window, cx).placeholder(match kind {
                ListKind::Instances => t::horizon::instances::name_example(),
                ListKind::Servers => t::horizon::servers::name_example(),
            })
        });
        let operator = cx.new(|cx| InputState::new(window, cx).default_value(player.unwrap_or_default()));
        let repaint = |_: &mut CreateState, _: Entity<InputState>, _: &InputEvent, cx: &mut Context<CreateState>| {
            cx.notify();
        };
        CreateState {
            data: data.clone(),
            kind,
            version: (kind == ListKind::Instances && !data.horizon.read(cx).versions.is_empty())
                .then(|| super::launcher::versions(data, None, true, window, cx)),
            _subscriptions: vec![cx.subscribe(&name, repaint), cx.subscribe(&operator, repaint)],
            name,
            operator,
            accept_eula: false,
        }
    });
    let focus = state.read(cx).name.clone();
    window.open_dialog(cx, move |dialog, _, cx| {
        let page = state.clone();
        let (title, label, ready, body) = state.update(cx, |state, cx| state.render_form(cx));
        dialog.title(title).child(body).footer(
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
                    Button::new("create")
                        .flex_1()
                        .success()
                        .icon(PandoraIcon::Plus)
                        .label(label)
                        .disabled(!ready)
                        .on_click(move |_, window, cx| {
                            let (data, request) = page.read(cx).request(cx);
                            window.close_dialog(cx);
                            // A first server has the game to install and prepare
                            let server = matches!(request, Request::CreateServer { .. });
                            let error = match server {
                                true => t::server::create::error(),
                                false if matches!(request, Request::CreateInstance { version: Some(_), .. }) => {
                                    t::horizon::change_error()
                                },
                                false => t::horizon::instances::create_error(),
                            };
                            horizon::change(&data, request, error, server, window, cx, |_, _, _| {});
                        }),
                ),
        )
    });
    focus.update(cx, |state, cx| state.focus(window, cx));
}

impl CreateState {
    fn request(&self, cx: &App) -> (DataEntities, Request) {
        let name = self.name.read(cx).value().trim().to_owned();
        let request = match self.kind {
            ListKind::Instances => Request::CreateInstance {
                name,
                version: self.version.as_ref().and_then(|v| v.read(cx).selected_value().cloned()).flatten(),
            },
            ListKind::Servers => Request::CreateServer {
                name,
                operator: self.operator.read(cx).value().trim().to_owned(),
                accept_eula: self.accept_eula,
            },
        };
        (self.data.clone(), request)
    }

    fn render_form(&self, cx: &mut Context<Self>) -> (&'static str, &'static str, bool, AnyElement) {
        let theme = cx.theme();
        let field = |label: &'static str, input: &Entity<InputState>, hint: Option<&'static str>| {
            v_flex()
                .gap_1()
                .child(div().text_sm().font_medium().child(label))
                .child(Input::new(input))
                .children(hint.map(|hint| div().text_xs().text_color(theme.muted_foreground).child(hint)))
        };
        let named = !self.name.read(cx).value().trim().is_empty();
        let name = field(t::instance::name(), &self.name, None);
        if self.kind == ListKind::Instances {
            let body = v_flex().gap_4().child(name).when_some(self.version.as_ref(), |body, version| {
                body.child(
                    v_flex()
                        .gap_1()
                        .child(div().text_sm().font_medium().child(t::horizon::version()))
                        .child(Select::new(version).w_full()),
                )
            });
            return (t::instance::create(), t::instance::create(), named, body.into_any_element());
        }

        let eula = h_flex()
            .gap_3()
            .items_start()
            .p_3()
            .rounded(theme.radius)
            .border_1()
            .border_color(if self.accept_eula { theme.success } else { theme.border })
            .child(Checkbox::new("horizon-eula").checked(self.accept_eula).on_click(cx.listener(
                |state, value, _, cx| {
                    state.accept_eula = *value;
                    cx.notify();
                },
            )))
            .child(
                v_flex().text_sm().child(t::server::eula::agree()).child(
                    div()
                        .id("horizon-eula-link")
                        .text_color(theme.link)
                        .cursor_pointer()
                        .hover(|style| style.underline())
                        .child(t::server::eula::read())
                        .on_click(|_, _, cx| cx.open_url(EULA_URL)),
                ),
            );
        let operator_named = !self.operator.read(cx).value().trim().is_empty();
        let body = v_flex()
            .gap_4()
            .child(name)
            .child(field(
                t::horizon::servers::operator(),
                &self.operator,
                Some(t::horizon::servers::operator_desc()),
            ))
            .child(eula)
            .into_any_element();
        let ready = named && operator_named && self.accept_eula;
        (t::server::create::title(), t::server::create::action(), ready, body)
    }
}

#[cfg(test)]
mod tests {
    use super::{Instance, version_label};

    #[test]
    fn shows_the_pinned_tag_even_without_a_display_label() {
        let mut instance: Instance = serde_json::from_str(
            r#"{"id":"test","name":"Test","home":"test","version":"0.2.98","version_label":null}"#,
        )
        .unwrap();
        assert_eq!(version_label(&instance).as_ref(), "0.2.98");
        instance.version_label = Some("Skyline".into());
        assert_eq!(version_label(&instance).as_ref(), "Skyline");
    }
}
