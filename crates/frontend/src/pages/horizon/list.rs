//! Horizon's instances and its servers, as cards or a list the way Minecraft's are.
use std::{path::Path, sync::Arc, time::Duration};

use bridge::{
    horizon::{GAME_VERSION, Instance, Request, Response, Server, ServerAction},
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
use schema::game::{GameId, InstanceKind};
use strum::IntoEnumIterator;

use crate::{
    component::{
        error_alert::ErrorAlert,
        glass::glass_card,
        instance_groups::{
            Group, Member, Row, Section, card_groups, creation_background, group_row, has_groups, put_in_group, rows,
            sections,
        },
        instance_identity::{card_size, icon_button, icon_size, managed_installation, name_button},
        instance_list::{delete_menu_item, folder_button},
        list_order::{self, ListLayout, ListOrder},
        named_dropdown::{NamedDropdown, NamedDropdownItem},
        reorderable::{CardDragInfo, ReorderableState, SimpleDragPreview},
        responsive_grid::ResponsiveGrid,
        welcome::Welcome,
    },
    entity::{DataEntities, horizon},
    icon::PandoraIcon,
    interface_config::{GroupsOf, InterfaceConfig, ViewMode},
    modals::{self, create_server::EULA_URL},
    pages::{
        page::Page,
        servers_page::{list_controls, status_pill},
    },
};

use super::icon;

/// How much further the icons in the list are from the edge than from what's after them.
const ICON_INSET: Pixels = px(8.);
/// How often the servers are looked at while their page is open.
pub(super) const SERVER_POLL: Duration = Duration::from_secs(3);

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ListKind {
    Instances,
    Servers,
}

impl From<InstanceKind> for ListKind {
    fn from(kind: InstanceKind) -> Self {
        match kind {
            InstanceKind::Client => Self::Instances,
            InstanceKind::DedicatedServer => Self::Servers,
        }
    }
}

impl ListKind {
    fn instances(self) -> InstanceKind {
        match self {
            Self::Instances => InstanceKind::Client,
            Self::Servers => InstanceKind::DedicatedServer,
        }
    }

    fn groups(self) -> GroupsOf {
        GroupsOf::Horizon(self.instances())
    }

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
        self.kind.view(cx) == ViewMode::Cards || self.table.read(cx).delegate().is_empty(cx)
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
        if self.table.read(cx).delegate().is_empty(cx) {
            return self.render_empty_state().into_any_element();
        }
        match self.kind.view(cx) {
            ViewMode::Cards => {
                let cards = HorizonList::render_cards(&self.table, cx);
                v_flex()
                    .relative()
                    .w_full()
                    .min_h_full()
                    .flex_shrink_0()
                    .p_4()
                    .child(creation_background(self.kind.groups(), &self.data, &self.table, px(0.)))
                    .child(cards)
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
    fn kind(&self) -> InstanceKind {
        match self {
            Self::Instance(_) => InstanceKind::Client,
            Self::Server(_) => InstanceKind::DedicatedServer,
        }
    }

    fn customization_key(&self) -> String {
        horizon::customization_key(self.kind(), self.key(), self.folder())
    }

    fn member(&self) -> Member {
        Member::Horizon(self.kind(), self.customization_key())
    }

    fn group(&self, cx: &App) -> Option<Arc<str>> {
        InterfaceConfig::get(cx)
            .horizon_groups(self.kind())
            .members
            .get(&self.customization_key())
            .cloned()
    }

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

/// The version a server runs, by the name instances on it have for it.
fn server_version(server: &Server, instances: &[Instance]) -> SharedString {
    let place = server.place();
    let named = |instance: &&Instance| instance.version_label.is_some() && instance.version == place.version;
    version_label(instances.iter().find(named).filter(|_| place.version.is_some()).unwrap_or(&place))
}

/// The icon it was given, or else Horizon's mark on a tinted square, or a server's. Clicking it
/// gives it another.
fn item_icon(index: usize, item: &Item, view: ViewMode, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let size = icon_size(view, cx);
    let cards = view == ViewMode::Cards;
    let plain = || {
        let picture = match item {
            Item::Instance(_) => crate::ui::game_icon_at(GameId::Horizon, if cards { size * 0.6 } else { size }),
            Item::Server(_) => {
                Icon::new(PandoraIcon::Server).size(if cards { px(24.) } else { size }).into_any_element()
            },
        };
        if !cards {
            return picture;
        }
        div()
            .size(size)
            .rounded(theme.radius)
            .bg(theme.primary.opacity(0.12))
            .text_color(theme.primary)
            .flex()
            .items_center()
            .justify_center()
            .child(picture)
            .into_any_element()
    };
    let (key, folder) = (item.customization_key(), item.folder().to_path_buf());
    let shown = icon::own_icon(&key, &folder, size, cx).unwrap_or_else(plain);
    icon_button(index, size, shown, cx, move |window, cx| {
        icon::select(key.clone(), folder.clone(), window, cx)
    })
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
        let (original, home) = (id.clone(), home.clone());
        let error = t::instance::duplicate::error();
        horizon::change(&data, request, error, true, window, cx, move |answer, _, cx| {
            // What Pandora keeps of its settings goes along
            if let Response::Created {
                id: copy,
                home: copy_home,
            } = answer
            {
                let original = horizon::customization_key(InstanceKind::Client, &original, &home);
                let copy = horizon::customization_key(InstanceKind::Client, &copy, &copy_home);
                let config = InterfaceConfig::get_mut(cx);
                if let Some(icon) = config.horizon_icons.get(&original).cloned() {
                    config.horizon_icons.insert(copy.clone(), icon);
                }
                let members = &mut config.horizon_groups_mut(InstanceKind::Client).members;
                if let Some(group) = members.get(&original).cloned() {
                    members.insert(copy, group);
                }
                let saved = &mut config.workspace.horizon_play;
                if let Some(options) = saved.get(&home).cloned() {
                    saved.insert(copy_home, options);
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

pub(super) fn manage(server: &Server, action: ServerAction, data: &DataEntities, window: &mut Window, cx: &mut App) {
    let request = horizon::manage_request(&server.dir, action, cx);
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

/// What an instance or a server runs.
fn platform(place: &Instance, cx: &App) -> &'static str {
    if InterfaceConfig::get(cx).workspace.skyline() && place.plays_skyline() {
        "Skyline"
    } else {
        "Horizon"
    }
}

pub(super) fn server_details(server: &Server, cx: &App) -> String {
    format!("{} {GAME_VERSION}", platform(&server.place(), cx))
}

/// Opens a running server's web panel, signed in.
fn open_panel(data: &DataEntities, dir: std::path::PathBuf, window: &mut Window, cx: &mut App) {
    let request = Request::Panel(dir);
    horizon::change(data, request, t::horizon::change_error(), false, window, cx, |answer, _, cx| {
        if let Response::Link(link) = answer {
            cx.open_url(&link);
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
fn second_button(index: usize, item: &Item) -> (PandoraIcon, Button) {
    let button = Button::new(("horizon-second", index)).info();
    match item {
        Item::Instance(instance) => {
            let id = instance.id.clone();
            let button = button
                .label(t::instance::view())
                .on_click(move |_, window, cx| super::instance::open(&id, window, cx));
            (PandoraIcon::Settings2, button)
        },
        Item::Server(server) => {
            let server = server.clone();
            let button = button
                .label(t::instance::view())
                .on_click(move |_, window, cx| super::server::open(&server, window, cx));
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
    let select_icon = {
        let (key, folder) = (item.customization_key(), item.folder().to_path_buf());
        PopupMenuItem::new(t::instance::select_icon())
            .icon(PandoraIcon::Image)
            .on_click(move |_, window, cx| icon::select(key.clone(), folder.clone(), window, cx))
    };
    let move_to_group = {
        let (member, name, data) = (item.member(), SharedString::from(item.name().to_owned()), data.clone());
        let Member::Horizon(kind, _) = member else {
            return menu;
        };
        PopupMenuItem::new("Move to Group")
            .icon(PandoraIcon::Folder)
            .on_click(move |_, window, cx| {
                let of = GroupsOf::Horizon(kind);
                modals::move_instance_to_group::open(member.clone(), of, name.clone(), data.clone(), window, cx);
            })
    };
    let menu = menu.item(move_to_group);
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
            .item(select_icon)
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
            let panel = {
                let (data, dir) = (data.clone(), server.dir.clone());
                PopupMenuItem::new(t::horizon::servers::panel())
                    .disabled(status != InstanceStatus::Running)
                    .on_click(move |_, window, cx| open_panel(&data, dir.clone(), window, cx))
            };
            menu.item(select_icon)
                .item(panel)
                .item(action(t::horizon::servers::back_up(), ServerAction::Backup).disabled(working))
                .item(
                    action(t::server::action::restart(), ServerAction::Restart)
                        .disabled(status != InstanceStatus::Running),
                )
                .separator()
                .item(remove_item(
                    t::horizon::servers::forget(),
                    data.horizon.read(cx).can_forget_server(&server.dir),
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

/// Delete only the exact members confirmed in the dialog, one at a time. Keep the
/// group if a request fails or an instance becomes unavailable during the operation.
pub(crate) fn delete_all(
    mut keys: Vec<String>,
    group: SharedString,
    data: &DataEntities,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(key) = keys.pop() else {
        InterfaceConfig::get_mut(cx).forget_group(ListKind::Instances.groups(), &group);
        window.refresh();
        return;
    };
    let instance = data.horizon.read(cx).deletable_member(&key);
    let members = &InterfaceConfig::get(cx).horizon_groups(InstanceKind::Client).members;
    let Some(instance) = instance.filter(|_| members.get(&key).map(AsRef::as_ref) == Some(group.as_str())) else {
        window.push_notification(
            (
                gpui_component::notification::NotificationType::Warning,
                t::horizon::instances::group_changed(),
            ),
            cx,
        );
        return;
    };
    let rest = data.clone();
    remove_then(&Item::Instance(instance.clone()), data, window, cx, move |window, cx| {
        delete_all(keys, group, &rest, window, cx)
    });
}

fn remove(item: &Item, data: &DataEntities, window: &mut Window, cx: &mut App) {
    remove_then(item, data, window, cx, |_, _| {});
}

fn remove_then(
    item: &Item,
    data: &DataEntities,
    window: &mut Window,
    cx: &mut App,
    then: impl FnOnce(&mut Window, &mut App) + 'static,
) {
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
        Item::Server(server) => {
            if !data.horizon.read(cx).can_forget_server(&server.dir) {
                return;
            }
            Request::ForgetServer(server.dir.clone())
        },
    };
    let key = item.customization_key();
    let kind = item.kind();
    let home = match &request {
        Request::DeleteInstance { home, .. } => Some(home.clone()),
        _ => None,
    };
    let forgotten = match &request {
        Request::ForgetServer(dir) => Some(dir.clone()),
        _ => None,
    };
    horizon::change(data, request, t::horizon::change_error(), false, window, cx, move |_, window, cx| {
        let config = InterfaceConfig::get_mut(cx);
        if let Some(dir) = forgotten {
            config.workspace.horizon_servers.remove(&dir);
        }
        config.horizon_icons.remove(&key);
        config.horizon_groups_mut(kind).members.remove(&key);
        if let Some(home) = home {
            config.workspace.horizon_play.remove(&home);
        }
        then(window, cx);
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

fn render_card(
    index: usize,
    kind: ListKind,
    item: &Item,
    data: &DataEntities,
    table: &Entity<TableState<HorizonList>>,
    cx: &mut App,
) -> AnyElement {
    let of = kind.groups();
    let drag = CardDragInfo {
        member: item.member(),
        key: item.key().to_owned().into(),
        of,
        current_group: item.group(cx).map(SharedString::from),
    };
    let target = drag.key.clone();
    let over = target.clone();
    let name = SharedString::from(item.name().to_owned());
    let table = table.clone();
    let status = item.status(data, cx);
    let theme = cx.theme();
    let line = |text: SharedString| div().truncate().text_xs().text_color(theme.muted_foreground).child(text);
    let (second_icon, second) = second_button(index, item);
    let details = match item {
        Item::Instance(instance) => vec![line(version_label(instance))],
        Item::Server(server) => vec![
            line(server_version(server, &data.horizon.read(cx).instances)),
            line(server.dir.to_string_lossy().into_owned().into()),
        ],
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
            h_flex().w_full().gap_2().child(item_icon(index, item, ViewMode::Cards, cx)).child(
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
        .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
        .on_drag(drag, move |_, _, _, cx| cx.new(|_| SimpleDragPreview { name: name.clone() }))
        .drag_over(move |style, drag: &CardDragInfo, _, cx| {
            if drag.of == of && drag.key != over {
                style.border_color(cx.theme().primary).bg(cx.theme().primary.opacity(0.06))
            } else {
                style
            }
        })
        .on_drop(move |drag: &CardDragInfo, window, cx| {
            if drag.of == of && drag.key != target {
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
    sections: Vec<Section>,
    /// What the list shows, which are its items under the headers of their groups.
    rows: Vec<Row>,
    reorderable_state: Entity<ReorderableState>,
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
                sections: Vec::new(),
                rows: Vec::new(),
                reorderable_state: ReorderableState::new(window, cx),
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
            column("name", t::instance::name(), 220.).sortable(),
        ]);
        match kind {
            ListKind::Instances => columns.push(column("version", t::instance::version(), 220.).sortable()),
            ListKind::Servers => columns.extend([
                column("version", t::server::column::version(), 220.).sortable(),
                column("status", t::server::column::status(), 130.),
                column("folder", t::horizon::folder(), 320.).sortable(),
            ]),
        }
        columns.push(column("menu", "", layout.menu_width()).resizable(false));
        list_order::apply_widths(&mut columns, InterfaceConfig::get(cx).column_widths.get(Self::widths_key(kind)));
        columns
    }

    /// The list as one of its densities, which don't have the same columns.
    fn show(table: &Entity<TableState<Self>>, view: ViewMode, cx: &mut App) -> impl IntoElement {
        let (kind, data, rows) = table.update(cx, |table, cx| {
            let list = table.delegate_mut();
            // Its groups are in the config, and change without the items
            list.group_rows(cx);
            let shown = (list.kind, list.data.clone(), list.rows.len());
            let layout = ListLayout::current(cx);
            if list.view != view || list.layout != layout {
                list.view = view;
                list.layout = layout;
                list.columns = Self::columns(list.kind, view, cx);
                table.refresh(cx);
            }
            shown
        });
        let height = view.row_height(cx);
        // Below the header and the rows
        let background = creation_background(kind.groups(), &data, table, height * (rows + 1) as f32);
        let table = DataTable::new(table).with_size(height).bordered(false).scrollbar_visible(true, true);
        list_order::list_on_glass(background, cx).child(table)
    }

    fn render_cards(table: &Entity<TableState<Self>>, cx: &mut App) -> AnyElement {
        let list = table.read(cx).delegate();
        let (kind, data, items) = (list.kind, list.data.clone(), list.items.clone());
        let reorder = list.reorderable_state.clone();
        // The cards are always in manual order, however the list is sorted
        let sections = list.sections_of(0..items.len(), cx);
        let groups: Vec<_> = sections.iter().map(|section| list.group(section)).collect();
        let grouped = has_groups(&sections);
        let mut cards = |section: &Section| -> Vec<AnyElement> {
            let card = |index: &usize| render_card(*index, kind, &items[*index], &data, table, cx);
            section.items.iter().map(card).collect()
        };
        if !grouped {
            let cards: Vec<_> = sections.iter().flat_map(&mut cards).collect();
            return ResponsiveGrid::new(card_size(cx)).size_full().gap_4().children(cards).into_any_element();
        }
        let groups = groups
            .into_iter()
            .zip(&sections)
            .map(|(group, section)| (group, cards(section)))
            .collect();
        card_groups(groups, &reorder, cx)
    }

    fn is_empty(&self, cx: &App) -> bool {
        self.items.is_empty() && InterfaceConfig::get(cx).saved_groups(self.kind.groups()).is_empty()
    }

    fn sections_of(&self, order: impl Iterator<Item = usize>, cx: &App) -> Vec<Section> {
        let config = InterfaceConfig::get(cx);
        let of = self.kind.groups();
        sections(
            order.map(|index| (index, self.items[index].group(cx))),
            config.saved_groups(of),
            |group| config.group_order(of).iter().position(|name| **name == *group),
        )
    }

    fn group_rows(&mut self, cx: &App) {
        let order = (0..self.items.len()).map(|row| self.order.index(row));
        self.sections = self.sections_of(order, cx);
        self.rows = rows(&self.sections, InterfaceConfig::get(cx).groups_closed(self.kind.groups()));
    }

    fn group(&self, section: &Section) -> Group {
        let members = section.items.iter().map(|index| &self.items[*index]);
        Group {
            of: self.kind.groups(),
            name: section.group.clone(),
            members: members.map(|item| (item.member(), item.name().to_owned().into())).collect(),
            data: self.data.clone(),
        }
    }

    /// The group whose header is in this row of the list.
    fn group_at(&self, row: usize) -> Option<Group> {
        match self.rows.get(row)? {
            Row::Group(section) => self.sections.get(*section).map(|section| self.group(section)),
            Row::Item(_) => None,
        }
    }

    /// The item in this row of the list, and where it is among all of them.
    fn item_at(&self, row: usize) -> Option<(usize, &Item)> {
        match self.rows.get(row)? {
            Row::Item(index) => self.items.get(*index).map(|item| (*index, item)),
            Row::Group(_) => None,
        }
    }

    fn render_group_row(&self, row: usize, group: Group, cx: &mut Context<TableState<Self>>) -> Stateful<Div> {
        let table = cx.entity();
        let on_row = {
            let (group, table) = (group.clone(), table.clone());
            move |source: &str, _: &mut Window, cx: &mut App| {
                let source = table.read(cx).delegate().items.iter().find(|item| item.key() == source);
                if let Some(member) = source.filter(|source| source.group(cx) != group.name).map(Item::member) {
                    group.take(&member, cx);
                }
            }
        };
        let target = group.name.clone();
        let on_group = move |source: &str, _: &mut Window, cx: &mut App| {
            table.update(cx, |table, cx| Self::move_group(table, source, target.as_deref(), cx));
        };
        group_row(row, group, on_row, on_group, cx)
    }

    /// Moves a group to where another one is, or after all of them.
    fn move_group(
        table: &mut TableState<Self>,
        source: &str,
        target: Option<&str>,
        cx: &mut Context<TableState<Self>>,
    ) {
        let list = table.delegate_mut();
        let mut names: Vec<_> = list.sections.iter().filter_map(|section| section.group.clone()).collect();
        let last = names.last().cloned();
        let Some(target) = target.or(last.as_deref()) else {
            return;
        };
        if list_order::move_item(&mut names, source, target, |name| name) {
            *InterfaceConfig::get_mut(cx).group_order_mut(list.kind.groups()) = names;
            list.group_rows(cx);
            table.clear_selection(cx);
        }
    }

    fn update(&mut self, cx: &App) {
        let state = self.data.horizon.read(cx);
        self.items = match self.kind {
            ListKind::Instances => state.instances.iter().cloned().map(Item::Instance).collect(),
            ListKind::Servers => state.servers.iter().cloned().map(Item::Server).collect(),
        };
        // What hasn't been moved stays the way Horizon has it, after the rest
        list_order::sort_manual(&mut self.items, self.kind.order(cx), Item::key, |_| ());
        self.apply_sort(cx);
    }

    /// Moves an item to where another one is, and into its group.
    fn move_item(table: &mut TableState<Self>, source: &str, target: &str, cx: &mut Context<TableState<Self>>) {
        let list = table.delegate_mut();
        // Capture the visible order before changing membership. Otherwise converting
        // groups can reverse the direction of a drop when the saved order is interleaved.
        let shown = list.sections_of(0..list.items.len(), cx).into_iter().flat_map(|section| section.items);
        let mut items: Vec<_> = shown.map(|index| list.items[index].clone()).collect();
        if !list_order::move_item(&mut items, source, target, Item::key) {
            return;
        }
        let find = |key: &str| items.iter().find(|item| item.key() == key);
        if let (Some(source), Some(target)) = (find(source), find(target)) {
            let group = target.group(cx);
            if source.group(cx) != group {
                put_in_group(&source.member(), group.as_deref(), &list.data, cx);
            }
        }
        list.items = items;
        // A card drag can replace a sort that was active in the list view.
        let sorted = !list.order.manual();
        list.order.clear();
        list.group_rows(cx);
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

    fn apply_sort(&mut self, cx: &App) {
        self.order.refresh(&self.items, |item, key| match (key, item) {
            ("version", Item::Instance(instance)) => version_label(instance),
            ("version", Item::Server(server)) => server_version(server, &self.data.horizon.read(cx).instances),
            ("folder", _) => item.folder().to_string_lossy().into_owned().into(),
            _ => item.name().to_owned().into(),
        });
        self.group_rows(cx);
    }
}

impl TableDelegate for HorizonList {
    fn columns_count(&self, _: &App) -> usize {
        self.columns.len()
    }

    fn rows_count(&self, _: &App) -> usize {
        self.rows.len()
    }

    fn has_columns(&self, row: usize, _: &App) -> bool {
        !matches!(self.rows.get(row), Some(Row::Group(_)))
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
        if let Some(group) = self.group_at(row) {
            return self.render_group_row(row, group, cx);
        }
        let Some((_, item)) = self.item_at(row).filter(|_| self.order.manual()) else {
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
        if let Some(group) = self.group_at(row) {
            group.menu(menu)
        } else if let Some((_, item)) = self.item_at(row) {
            menu_items(menu, item, &self.data, cx)
        } else {
            menu
        }
    }

    fn perform_sort(&mut self, index: usize, sort: ColumnSort, _: &mut Window, cx: &mut Context<TableState<Self>>) {
        self.order.sort_by(&self.columns[index], sort);
        self.apply_sort(cx);
    }

    fn render_td(
        &mut self,
        row: usize,
        column: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let (Some((index, item)), Some(column)) = (self.item_at(row), self.columns.get(column)) else {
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
                    .child(power_button(index, item, &self.data, cx).flex_1().with_size(size))
                    .child(second_button(index, item).1.flex_1().with_size(size))
                    .child(
                        Button::new(("horizon-folder", index))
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
                .child(item_icon(index, item, view, cx))
                .into_any_element(),
            ("name", _) => cell().gap_2().child(item_name(index, item, &self.data, cx)).into_any_element(),
            ("version", Item::Instance(instance)) => text(version_label(instance)),
            ("version", Item::Server(server)) => {
                text(server_version(server, &self.data.horizon.read(cx).instances))
            },
            ("grip", _) if self.order.manual() => {
                let (key, name) = (item.key().to_owned().into(), item.name().to_owned().into());
                list_order::drag_handle_for(cx.entity_id(), row, key, name, cx)
            },
            ("status", _) => cell().child(status_pill(item.status(&self.data, cx), cx)).into_any_element(),
            ("folder", _) => text(item.folder().to_string_lossy().into_owned().into()),
            ("menu", _) => cell()
                .justify_center()
                .child(menu_button(index, item, &self.data, size))
                .children(delete_button_for(index, item, &self.data, cx).map(|button| button.with_size(size)))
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
    open_create(ListKind::Instances, data, None, window, cx);
}

fn open_create_server(data: &DataEntities, window: &mut Window, cx: &mut App) {
    open_create(ListKind::Servers, data, None, window, cx);
}

/// Asks for an instance or server to make, and puts it in a group.
pub(crate) fn open_create(
    kind: ListKind,
    data: &DataEntities,
    group: Option<SharedString>,
    window: &mut Window,
    cx: &mut App,
) {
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
            version: (!data.horizon.read(cx).versions.is_empty()).then(|| {
                // Horizon would take its own newest version for a server, which isn't Skyline
                let skyline = InterfaceConfig::get(cx).workspace.skyline();
                let state = data.horizon.read(cx);
                let played = state.latest_instance().into_iter().chain(&state.instances);
                let version = played
                    .filter(|instance| instance.plays_skyline())
                    .filter_map(|instance| instance.version.clone())
                    .next();
                let version = version.filter(|_| skyline && kind == ListKind::Servers);
                super::launcher::versions(data, version, true, window, cx)
            }),
            _subscriptions: vec![cx.subscribe(&name, repaint), cx.subscribe(&operator, repaint)],
            name,
            operator,
            accept_eula: false,
        }
    });
    let focus = state.read(cx).name.clone();
    window.open_dialog(cx, move |dialog, _, cx| {
        let page = state.clone();
        let group = group.clone();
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
                            let group = group.clone();
                            let put_in = data.clone();
                            horizon::change(&data, request, error, server, window, cx, move |answer, _, cx| {
                                if let (Some(group), Response::Created { id, home }) = (group, answer) {
                                    let key = horizon::customization_key(kind.instances(), &id, &home);
                                    put_in_group(&Member::Horizon(kind.instances(), key), Some(&group), &put_in, cx);
                                }
                            });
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
                version: self.version.as_ref().and_then(|v| v.read(cx).selected_value().cloned()).flatten(),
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
            .when_some(self.version.as_ref(), |body, version| {
                body.child(
                    v_flex()
                        .gap_1()
                        .child(div().text_sm().font_medium().child(t::horizon::version()))
                        .child(Select::new(version).w_full()),
                )
            })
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
