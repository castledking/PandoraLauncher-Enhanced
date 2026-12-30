use std::{path::PathBuf, sync::Arc};

use bridge::{instance::InstanceStatus, message::MessageToBackend};
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme, Icon, Sizable, StyledExt,
    button::{Button, ButtonVariants},
    h_flex,
    menu::{ContextMenuExt, DropdownMenu, PopupMenu, PopupMenuItem},
    separator::Separator,
    table::{Column, ColumnSort, DataTable, TableDelegate, TableState},
    v_flex,
};
use schema::game::{GameId, InstanceKind};

use crate::{
    component::{
        clipped_element::AnimatedClippedElement,
        glass::glass_card,
        instance_groups::{Group, Row, Section, has_groups, open_create, rows, sections},
        instance_identity::{card_size, editable_icon, editable_name, select_icon},
        list_order::{self, ListLayout},
        reorderable::{CardDragInfo, Reorderable, ReorderableDragInfo, ReorderableState, SimpleDragPreview},
        responsive_grid::ResponsiveGrid,
    },
    entity::{
        DataEntities,
        instance::{InstanceAddedEvent, InstanceEntry, InstanceModifiedEvent, InstanceRemovedEvent},
    },
    icon::PandoraIcon,
    interface_config::{InterfaceConfig, ViewMode},
    modals,
    pages::servers_page,
    root, ui,
};

pub struct InstanceList {
    columns: Vec<Column>,
    kind: InstanceKind,
    view: ViewMode,
    layout: ListLayout,
    // Cards always use manual order. A column sort is only a projection of these items.
    items: Vec<InstanceEntry>,
    order: list_order::ListOrder,
    sections: Vec<Section>,
    /// What the list shows, which are its items under the headers of their groups.
    rows: Vec<Row>,
    reorderable_state: Entity<ReorderableState>,
    data: DataEntities,
    _instance_added_subscription: Subscription,
    _instance_removed_subscription: Subscription,
    _instance_modified_subscription: Subscription,
}

impl InstanceList {
    pub fn create_table(
        kind: InstanceKind,
        data: &DataEntities,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<TableState<Self>> {
        let instances = data.instances.clone();
        let items = instances
            .read(cx)
            .entries
            .values()
            .map(|i| i.read(cx))
            .filter(|item| Self::includes(kind, item))
            .cloned()
            .collect();
        cx.new(|cx| {
            list_order::remember_widths(cx, Self::column_widths_key(kind), |list: &mut Self| &mut list.columns);
            let _instance_added_subscription = cx.subscribe(&instances, |table, _, event: &InstanceAddedEvent, cx| {
                table.delegate_mut().update_item(&event.instance, cx);
            });
            let _instance_removed_subscription =
                cx.subscribe(&instances, |table, _, event: &InstanceRemovedEvent, cx| {
                    let list = table.delegate_mut();
                    if let Some(index) = list.items.iter().position(|item| item.id == event.id) {
                        list.items.remove(index);
                        list.sort_rows(cx);
                        cx.notify();
                    }
                });
            let _instance_modified_subscription =
                cx.subscribe(&instances, |table, _, event: &InstanceModifiedEvent, cx| {
                    table.delegate_mut().update_item(&event.instance, cx);
                });
            let view = Self::saved_view(kind, cx);
            let mut list = Self {
                columns: Self::columns(kind, view, cx),
                kind,
                view,
                layout: ListLayout::current(cx),
                items,
                order: Default::default(),
                sections: Vec::new(),
                rows: Vec::new(),
                reorderable_state: ReorderableState::new(window, cx),
                data: data.clone(),
                _instance_added_subscription,
                _instance_removed_subscription,
                _instance_modified_subscription,
            };
            list.apply_order(cx);
            TableState::new(list, window, cx)
        })
    }

    /// The key this list's column widths are saved under, kept apart so resizing the
    /// instances list leaves the servers list as it was, and the other way round.
    fn column_widths_key(kind: InstanceKind) -> &'static str {
        match kind {
            InstanceKind::Client => "instances",
            InstanceKind::DedicatedServer => "servers",
        }
    }

    fn saved_view(kind: InstanceKind, cx: &App) -> ViewMode {
        let config = InterfaceConfig::get(cx);
        match kind {
            InstanceKind::Client => config.instances_view_mode,
            InstanceKind::DedicatedServer => config.servers_view_mode,
        }
    }

    fn columns(kind: InstanceKind, view: ViewMode, cx: &App) -> Vec<Column> {
        let server = kind == InstanceKind::DedicatedServer;
        let padding = Edges {
            top: px(1.),
            bottom: px(1.),
            left: px(6.),
            right: px(6.),
        };
        let column = |key: &'static str, title: &'static str, width: f32| {
            Column::new(key, title).width(width).paddings(padding).movable(false)
        };
        let layout = ListLayout::current(cx);
        let grip = layout.edit.then(|| column("grip", "", 26.).fixed_left().resizable(false).p_0());
        let mut columns = Vec::from_iter(grip);
        columns.extend(list_order::icon_column(view, cx));
        columns.extend([
            list_order::controls_column(cx),
            column("name", t::instance::name(), 192.).sortable(),
            column(
                "version",
                if server {
                    t::server::column::version()
                } else {
                    t::instance::version()
                },
                116.,
            )
            .sortable(),
            column(
                "platform",
                if server {
                    t::server::column::platform()
                } else {
                    t::instance::modloader()
                },
                124.,
            )
            .sortable(),
        ]);
        if server {
            columns.push(column("status", t::server::column::status(), 112.));
        }
        columns.push(column("menu", "", layout.menu_width()).resizable(false));
        list_order::apply_widths(
            &mut columns,
            InterfaceConfig::get(cx).column_widths.get(Self::column_widths_key(kind)),
        );
        columns
    }

    fn includes(kind: InstanceKind, item: &InstanceEntry) -> bool {
        match kind {
            InstanceKind::Client => item.is_regular_instance(),
            InstanceKind::DedicatedServer => item.configuration.is_for(GameId::Minecraft, kind),
        }
    }

    fn update_item(&mut self, item: &InstanceEntry, cx: &mut Context<TableState<Self>>) {
        let index = self.items.iter().position(|entry| entry.id == item.id);
        match (index, Self::includes(self.kind, item)) {
            (Some(i), true) => self.items[i] = item.clone(),
            (None, true) => self.items.insert(0, item.clone()),
            (Some(i), false) => {
                self.items.remove(i);
            },
            (None, false) => return,
        }
        self.apply_order(cx);
        cx.notify();
    }

    fn apply_order(&mut self, cx: &App) {
        let saved = InterfaceConfig::get(cx).manual_order(self.kind);
        match self.kind {
            InstanceKind::Client => list_order::sort_manual(&mut self.items, saved, |item| &item.name, preset_position),
            InstanceKind::DedicatedServer => list_order::sort_manual(
                &mut self.items,
                saved,
                |item| &item.name,
                |item| (item.status == InstanceStatus::NotRunning, item.name.to_lowercase()),
            ),
        }
        self.sort_rows(cx);
    }

    fn sort_rows(&mut self, cx: &App) {
        self.order.refresh(&self.items, |item, key| match key {
            "name" => item.display_name(),
            "version" => item.configuration.minecraft_version.as_str().into(),
            "platform" => item.display_platform().to_owned().into(),
            _ => SharedString::default(),
        });
        self.group_rows(cx);
    }

    /// Sorts what's listed into its groups, which are in the config and change without the items.
    fn group_rows(&mut self, cx: &App) {
        let order = (0..self.items.len()).map(|row| self.order.index(row));
        self.sections = self.sections_of(order, cx);
        self.rows = rows(&self.sections, InterfaceConfig::get(cx).groups_closed(self.kind));
    }

    fn sections_of(&self, order: impl Iterator<Item = usize>, cx: &App) -> Vec<Section> {
        let config = InterfaceConfig::get(cx);
        let position = |order: &[Arc<str>], group: &str| order.iter().position(|name| **name == *group);
        sections(
            order.map(|index| (index, self.items[index].configuration.group.clone())),
            config.saved_groups(self.kind),
            |group| {
                position(config.group_order(self.kind), group).or_else(|| position(&config.instance_group_order, group))
            },
        )
    }

    fn group(&self, section: &Section) -> Group {
        let members = section.items.iter().map(|index| &self.items[*index]);
        Group {
            kind: self.kind,
            name: section.group.clone(),
            members: members.map(|item| (item.id, item.name.clone())).collect(),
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

    fn item_at(&self, row: usize) -> Option<&InstanceEntry> {
        match self.rows.get(row)? {
            Row::Item(index) => self.items.get(*index),
            Row::Group(_) => None,
        }
    }

    fn save_order(&self, cx: &mut App) {
        *InterfaceConfig::get_mut(cx).manual_order_mut(self.kind) =
            self.order.names(&self.items, |item| item.name.clone());
    }

    /// Moves an item to where another one is, and into its group.
    fn move_item(table: &mut TableState<Self>, source: &str, target: &str, cx: &mut Context<TableState<Self>>) {
        let list = table.delegate_mut();
        let find = |name: &str| list.items.iter().find(|item| item.name == name);
        if let (Some(source), Some(target)) = (find(source), find(target))
            && source.configuration.group != target.configuration.group
        {
            let section = list.sections.iter().find(|section| section.group == target.configuration.group);
            if let Some(section) = section {
                list.group(section).take(source.id);
            }
        }

        // Where the two are compared to each other should be as it looks, across groups as well
        let shown: Vec<_> = list
            .sections_of(0..list.items.len(), cx)
            .into_iter()
            .flat_map(|section| section.items)
            .collect();
        list.items = shown.into_iter().map(|index| list.items[index].clone()).collect();
        if !list_order::move_item(&mut list.items, source, target, |item| &item.name) {
            return;
        }
        let sorted = !list.order.manual();
        list.order.clear();
        list.group_rows(cx);
        list.save_order(cx);
        if sorted {
            table.refresh(cx);
        }
        table.clear_selection(cx);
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
            *InterfaceConfig::get_mut(cx).group_order_mut(list.kind) = names;
            list.group_rows(cx);
            table.clear_selection(cx);
        }
    }

    pub fn show_empty_state(&self, cx: &App) -> bool {
        self.items.is_empty() && InterfaceConfig::get(cx).saved_groups(self.kind).is_empty()
    }

    pub fn open_create(table: &Entity<TableState<Self>>, window: &mut Window, cx: &mut App) {
        let list = table.read(cx).delegate();
        let (kind, data) = (list.kind, list.data.clone());
        open_create(kind, &data, None, window, cx);
    }

    /// Paint this layer first so cards and group headers can consume right-clicks.
    pub fn creation_background(table: &Entity<TableState<Self>>, top: Pixels) -> impl IntoElement + use<> {
        let table = table.clone();
        div()
            .id(("creation-background", table.entity_id()))
            .absolute()
            .inset_0()
            .top(top)
            .on_mouse_down(MouseButton::Right, {
                let table = table.clone();
                // Or the menu of the row that had one last would open as well
                move |_, _, cx| table.update(cx, |table, cx| table.set_right_clicked_row(None, cx))
            })
            .context_menu(move |menu, _, cx| {
                let table = table.clone();
                let list = table.read(cx).delegate();
                let kind = list.kind;
                let instances = list.data.instances.clone();
                let label = match kind {
                    InstanceKind::Client => t::instance::new(),
                    InstanceKind::DedicatedServer => t::server::create::title(),
                };
                menu.item(PopupMenuItem::new(label).icon(PandoraIcon::Plus).on_click(move |_, window, cx| {
                    Self::open_create(&table, window, cx);
                }))
                .item(
                    PopupMenuItem::new(t::instance::group::new()).icon(PandoraIcon::Folder).on_click(
                        move |_, window, cx| {
                            modals::create_group::open(kind, instances.clone(), window, cx);
                        },
                    ),
                )
            })
    }

    pub fn summary(&self) -> (usize, usize) {
        (
            self.items.len(),
            self.items.iter().filter(|item| item.status == InstanceStatus::Running).count(),
        )
    }

    pub fn render_table(table: &Entity<TableState<Self>>, view: ViewMode, cx: &mut App) -> AnyElement {
        let rows = table.update(cx, |table, cx| {
            let list = table.delegate_mut();
            list.group_rows(cx);
            let rows = list.rows.len();
            let layout = ListLayout::current(cx);
            if list.view != view || list.layout != layout {
                list.view = view;
                list.layout = layout;
                list.columns = Self::columns(list.kind, view, cx);
                table.refresh(cx);
            }
            rows
        });
        let height = view.row_height(cx);
        // The table has one header row and fills the unused space with placeholder rows.
        let top = height * (rows + 1) as f32;
        list_order::list_on_glass(Self::creation_background(table, top), cx)
            .child(DataTable::new(table).with_size(height).bordered(false).scrollbar_visible(true, true))
            .into_any_element()
    }

    pub fn render_cards(&self, cx: &mut Context<TableState<Self>>) -> AnyElement {
        // The cards are always in manual order, however the list is sorted
        let mut sections = self.sections_of(0..self.items.len(), cx);
        let size = card_size(cx);
        // Groups get headers whenever there is one at all, so a lone group can still be collapsed
        if !has_groups(&sections) {
            let cards = self.section_cards(&sections.pop().unwrap_or_default(), cx);
            return ResponsiveGrid::new(size).size_full().gap_4().children(cards).into_any_element();
        }

        let named = sections.iter().filter(|section| section.group.is_some()).count();
        if named > 1 && !cx.has_active_drag() {
            let moved = self.reorderable_state.update(cx, |state, _| state.take_reorder());
            if let Some((from, to)) = moved.filter(|&(from, to)| from < named && to < named) {
                let section = sections.remove(from);
                sections.insert(to, section);
                let order = sections.iter().filter_map(|section| section.group.clone()).collect();
                *InterfaceConfig::get_mut(cx).group_order_mut(self.kind) = order;
            }
        }

        let mut groups: Vec<_> = sections
            .iter()
            .map(|section| (self.group(section), self.section_cards(section, cx)))
            .collect();
        let ungrouped = groups.split_off(named);
        let column = v_flex().w_full().gap_2();
        let column = if named > 1 {
            let reorderable = Reorderable::new(&self.reorderable_state, named, cx, move |index, info, _, cx| {
                let Some((group, cards)) = groups.get_mut(index) else {
                    return div().into_any_element();
                };
                Self::render_card_group(group, std::mem::take(cards), Some(info), cx)
            });
            column.child(reorderable.w_full().v_flex().gap_2())
        } else {
            column.children(groups.into_iter().map(|(group, cards)| Self::render_card_group(&group, cards, None, cx)))
        };
        column
            .children(
                ungrouped
                    .into_iter()
                    .map(|(group, cards)| Self::render_card_group(&group, cards, None, cx)),
            )
            .into_any_element()
    }

    fn section_cards(&self, section: &Section, cx: &mut Context<TableState<Self>>) -> Vec<AnyElement> {
        section.items.iter().map(|index| self.render_card(&self.items[*index], cx)).collect()
    }

    fn render_card_group(
        group: &Group,
        cards: Vec<AnyElement>,
        drag_info: Option<ReorderableDragInfo>,
        cx: &mut App,
    ) -> AnyElement {
        let is_server = group.kind == InstanceKind::DedicatedServer;
        let size = card_size(cx);
        let label = group.label();
        let grip = drag_info.map(|info| {
            let preview = label.clone();
            info.create_grip(cx, move |_: &ReorderableDragInfo, _, _, cx| {
                cx.new(|_| SimpleDragPreview { name: preview.clone() })
            })
            .into_any_element()
        });
        let header = group
            .title(grip, cx)
            .id((label.clone(), 0x23B40E1C))
            .pb_1()
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .drag_over(move |style, drag: &CardDragInfo, _, cx| {
                if drag.is_server == is_server {
                    style.bg(cx.theme().primary.opacity(0.12)).rounded(cx.theme().radius)
                } else {
                    style
                }
            })
            .on_drop({
                let group = group.clone();
                move |drag: &CardDragInfo, window, _| {
                    let name = group.name.clone().map(SharedString::from);
                    if drag.is_server == is_server && drag.current_group != name {
                        group.take(drag.id);
                        window.refresh();
                    }
                }
            })
            .context_menu({
                let group = group.clone();
                move |menu, _, _| group.menu(menu)
            });

        v_flex()
            .child(header)
            .child(Separator::horizontal().pb_2())
            .child(AnimatedClippedElement::new(
                (label, 0x23B40E17).into(),
                group.is_open(cx),
                move |amount| {
                    ResponsiveGrid::new(size)
                        .in_columns()
                        .size_full()
                        .gap_4()
                        .children(cards)
                        .opacity(amount)
                        .into_any_element()
                },
            ))
            .into_any_element()
    }

    fn render_card(&self, item: &InstanceEntry, cx: &mut Context<TableState<Self>>) -> AnyElement {
        let is_server = self.kind == InstanceKind::DedicatedServer;
        let card = if is_server {
            servers_page::render_server_card(item, &self.data, cx)
        } else {
            self.render_instance_card(item, cx)
        };
        let target_id = item.id;
        let target_name = item.name.clone();
        let drag_info = CardDragInfo {
            id: item.id,
            name: item.name.clone(),
            is_server,
            current_group: item.configuration.group.clone().map(SharedString::from),
        };
        let display_name = item.display_name();
        card.cursor_grab()
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_drag(drag_info, move |_, _, _, cx| {
                cx.new(|_| SimpleDragPreview {
                    name: display_name.clone(),
                })
            })
            .drag_over(move |style, drag: &CardDragInfo, _, cx| {
                if drag.is_server == is_server && drag.id != target_id {
                    style.border_color(cx.theme().primary).bg(cx.theme().primary.opacity(0.06))
                } else {
                    style
                }
            })
            .on_drop(cx.listener(move |table, drag: &CardDragInfo, window, cx| {
                if drag.is_server == is_server && drag.id != target_id {
                    Self::move_item(table, &drag.name, &target_name, cx);
                    window.refresh();
                }
            }))
            .context_menu({
                let item = item.clone();
                let data = self.data.clone();
                move |menu, _, _| item_menu(menu, &item, &data)
            })
            .into_any_element()
    }

    fn render_instance_card(&self, item: &InstanceEntry, cx: &mut App) -> Stateful<Div> {
        let index = item.id.index;
        let loader_and_version = format!(
            "{} {}",
            item.configuration.loader.pretty_name(),
            item.configuration.minecraft_version.as_str(),
        );

        let icon = editable_icon(item, &self.data.backend_handle, ViewMode::Cards, cx);
        let play_button = render_play_button(item, index, self.data.clone());
        let theme = cx.theme();
        v_flex()
            .id(("instance-card", index))
            .relative()
            .flex_1()
            .p_2()
            .gap_2()
            .w_full()
            .min_w_0()
            .border_1()
            .border_color(theme.border)
            .rounded(theme.radius_lg)
            .child(glass_card(cx))
            .child(card_corner(item, &self.data, cx))
            .child(
                h_flex().w_full().gap_2().child(icon).child(
                    v_flex()
                        .truncate()
                        .w_full()
                        .child(editable_name(item, &self.data.backend_handle))
                        .child(loader_and_version)
                        .pr(ListLayout::current(cx).corner_width()),
                ),
            )
            .child(
                h_flex().gap_2().child(play_button.flex_1().small()).child(
                    Button::new(("view", index))
                        .flex_1()
                        .small()
                        .info()
                        .icon(PandoraIcon::Settings2)
                        .label(t::instance::view())
                        .on_click({
                            let name = item.name.clone();
                            move |_, window, cx| {
                                root::switch_page(
                                    ui::PageType::InstancePage { name: name.clone() },
                                    &[ui::PageType::Instances],
                                    window,
                                    cx,
                                );
                            }
                        }),
                ),
            )
    }

    /// The header of a group, over all of its row. The cells of that are empty.
    fn render_group_row(&self, row: usize, group: Group, cx: &mut Context<TableState<Self>>) -> Stateful<Div> {
        let table = cx.entity();
        let edit = ListLayout::current(cx).edit;
        let grip = div().w(if edit { px(26.) } else { px(8.) }).h_full().flex_shrink_0().children(
            (edit && group.name.is_some()).then(|| list_order::group_handle(cx.entity_id(), group.label(), cx)),
        );
        let title = group.title(Some(grip.into_any_element()), cx);
        let header = div().id(("group", row)).relative().bg(cx.theme().foreground.opacity(0.04));
        list_order::drop_on_group(
            header,
            cx.entity_id(),
            {
                let group = group.clone();
                let table = table.clone();
                move |source, _, cx| {
                    let source = table.read(cx).delegate().items.iter().find(|item| item.name == source);
                    if let Some(source) = source.filter(|source| source.configuration.group != group.name) {
                        group.take(source.id);
                    }
                }
            },
            {
                let target = group.name.clone();
                let table = table.clone();
                move |source, _, cx| {
                    table.update(cx, |table, cx| Self::move_group(table, source, target.as_deref(), cx));
                }
            },
        )
        .child(title.id(("group-title", row)).absolute().inset_0().gap_1p5().font_medium().on_click(
            move |_, window, cx| {
                cx.stop_propagation();
                group.toggle(window, cx);
                table.update(cx, |table, cx| table.clear_selection(cx));
            },
        ))
    }
}

impl TableDelegate for InstanceList {
    fn columns_count(&self, _cx: &App) -> usize {
        self.columns.len()
    }

    fn rows_count(&self, _cx: &App) -> usize {
        self.rows.len()
    }

    fn column(&self, col_ix: usize, _cx: &App) -> gpui_component::table::Column {
        self.order.column(&self.columns[col_ix])
    }

    fn has_columns(&self, row_ix: usize, _cx: &App) -> bool {
        !matches!(self.rows.get(row_ix), Some(Row::Group(_)))
    }

    fn render_th(
        &mut self,
        col_ix: usize,
        _window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let table = cx.entity();
        list_order::order_header(
            &self.columns[col_ix],
            self.order.manual(),
            move |save, _, cx| {
                table.update(cx, |table, cx| {
                    let list = table.delegate_mut();
                    if save {
                        list.save_order(cx);
                    }
                    list.order.clear();
                    list.apply_order(cx);
                    table.refresh(cx);
                    table.clear_selection(cx);
                });
            },
            cx,
        )
    }

    fn render_tr(&mut self, row_ix: usize, _window: &mut Window, cx: &mut Context<TableState<Self>>) -> Stateful<Div> {
        if let Some(group) = self.group_at(row_ix) {
            return self.render_group_row(row_ix, group, cx);
        }
        let Some(item) = self.item_at(row_ix).filter(|_| self.order.manual()) else {
            return div().id(("row", row_ix));
        };
        let table = cx.entity();
        let target = item.name.clone();
        list_order::drop_row(cx.entity_id(), row_ix, move |source, _, cx| {
            table.update(cx, |table, cx| Self::move_item(table, source, &target, cx));
        })
    }

    fn context_menu(
        &mut self,
        row_ix: usize,
        menu: PopupMenu,
        _window: &mut Window,
        _cx: &mut Context<TableState<Self>>,
    ) -> PopupMenu {
        if let Some(group) = self.group_at(row_ix) {
            group.menu(menu)
        } else if let Some(item) = self.item_at(row_ix) {
            item_menu(menu, item, &self.data)
        } else {
            menu
        }
    }

    fn perform_sort(
        &mut self,
        col_ix: usize,
        sort: ColumnSort,
        _window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) {
        self.order.sort_by(&self.columns[col_ix], sort);
        self.sort_rows(cx);
    }

    fn render_td(
        &mut self,
        row_ix: usize,
        col_ix: usize,
        _window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let Some(item) = self.item_at(row_ix) else {
            return div().into_any_element();
        };
        let id = item.id;
        let view = self.view;
        let compact = view == ViewMode::Compact;
        let cell = || h_flex().size_full().min_w_0();
        let button_size = if compact {
            gpui_component::Size::XSmall
        } else {
            gpui_component::Size::Small
        };
        let backend = &self.data.backend_handle;
        match self.columns[col_ix].key.as_ref() {
            "grip" if self.order.manual() => list_order::drag_handle(cx.entity_id(), row_ix, item.name.clone(), cx),
            "icon" => cell().justify_center().child(editable_icon(item, backend, view, cx)).into_any_element(),
            "name" => cell().gap_1p5().child(editable_name(item, backend)).into_any_element(),
            "version" => {
                let version = item.configuration.minecraft_version.as_str();
                cell().child(div().truncate().child(version)).into_any_element()
            },
            "platform" => {
                let platform = SharedString::from(item.display_platform().to_owned());
                cell().child(div().truncate().child(platform)).into_any_element()
            },
            "status" => cell().child(servers_page::status_pill(item.status, cx)).into_any_element(),
            "controls" => {
                let name = item.name.clone();
                let folder = item_folder(item);
                let (play, page, parent) = if item.configuration.server.is_some() {
                    (
                        servers_page::power_button(id, item.status, backend),
                        ui::PageType::ServerPage { name },
                        ui::PageType::Servers,
                    )
                } else {
                    (
                        render_play_button(item, id.index, self.data.clone()),
                        ui::PageType::InstancePage { name },
                        ui::PageType::Instances,
                    )
                };
                h_flex()
                    .size_full()
                    .gap_1p5()
                    .child(play.flex_1().with_size(button_size))
                    .child(
                        Button::new(("view", id.index))
                            .flex_1()
                            .with_size(button_size)
                            .info()
                            .label(t::instance::view())
                            .on_click(move |_, window, cx| {
                                root::switch_page(page.clone(), std::slice::from_ref(&parent), window, cx)
                            }),
                    )
                    .child(
                        Button::new(("open-folder", id.index))
                            .compact()
                            .with_size(button_size)
                            .icon(PandoraIcon::FolderOpen)
                            .on_click(move |_, window, cx| {
                                cx.stop_propagation();
                                window.prevent_default();
                                crate::open_folder(&folder, window, cx);
                            }),
                    )
                    .into_any_element()
            },
            "menu" => cell()
                .justify_center()
                .child(menu_button(item, &self.data, button_size))
                .children(delete_button_for(item, &self.data, cx).map(|button| button.with_size(button_size)))
                .into_any_element(),
            _ => div().into_any_element(),
        }
    }
}

/// Where an instance sits in its group ahead of the rest: the presets keep their own order in
/// their group, whichever of them was played last.
fn preset_position(item: &InstanceEntry) -> usize {
    match (&item.configuration.group, item.configuration.preset) {
        (Some(group), Some(preset)) if &**group == schema::quickplay::GROUP_NAME => preset.order(),
        _ => usize::MAX,
    }
}

/// Where the files of an instance or server are.
pub(crate) fn item_folder(item: &InstanceEntry) -> PathBuf {
    match &item.configuration.server {
        Some(server) => server.platform.working_directory(&item.dot_minecraft_folder),
        None => item.dot_minecraft_folder.to_path_buf(),
    }
}

/// What there is to do with an instance or server, wherever it's asked for.
fn item_menu(menu: PopupMenu, item: &InstanceEntry, data: &DataEntities) -> PopupMenu {
    let id = item.id;
    let name = item.name.clone();
    let (open_folder, delete) = if item.configuration.server.is_some() {
        (t::server::action::open_folder(), t::server::action::delete())
    } else {
        (t::instance::open_folder(), t::instance::delete())
    };
    menu.item(PopupMenuItem::new(open_folder).on_click({
        let folder = item_folder(item);
        move |_, window, cx| crate::open_folder(&folder, window, cx)
    }))
    .item(PopupMenuItem::new("Move to Group").on_click({
        let name = name.clone();
        let data = data.clone();
        move |_, window, cx| {
            modals::move_instance_to_group::open_move_instance_to_group_modal(
                id,
                name.clone(),
                data.instances.clone(),
                data.backend_handle.clone(),
                window,
                cx,
            );
        }
    }))
    .item(PopupMenuItem::new(t::common::rename()).on_click({
        let name = name.clone();
        let backend = data.backend_handle.clone();
        move |_, window, cx| {
            modals::rename_instance::open_rename_instance(id, name.clone(), backend.clone(), window, cx);
        }
    }))
    .item(PopupMenuItem::new(t::instance::select_icon()).on_click({
        let backend = data.backend_handle.clone();
        move |_, window, cx| select_icon(id, &backend, window, cx)
    }))
    .separator()
    .item(delete_menu_item(delete).on_click({
        let backend = data.backend_handle.clone();
        // Menu items are handed an empty click event, so the shift state has to come from the
        // window instead
        move |_, window, cx| delete_instance(id, &name, &backend, window.modifiers().shift, window, cx)
    }))
}

fn menu_button(item: &InstanceEntry, data: &DataEntities, size: gpui_component::Size) -> impl IntoElement {
    let item = item.clone();
    let data = data.clone();
    Button::new(("menu", item.id.index))
        .ghost()
        .with_size(size)
        .icon(PandoraIcon::Menu)
        .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| item_menu(menu, &item, &data))
}

/// Deletes an instance or server, when the settings have that beside the menu.
fn delete_button_for(item: &InstanceEntry, data: &DataEntities, cx: &App) -> Option<Button> {
    let label = if item.configuration.server.is_some() {
        t::server::action::delete()
    } else {
        t::instance::delete()
    };
    let (id, name) = (item.id, item.name.clone());
    let backend = data.backend_handle.clone();
    ListLayout::current(cx).delete.then(|| {
        list_order::delete_button(("delete-instance", id.index), label).on_click(move |click, window, cx| {
            cx.stop_propagation();
            delete_instance(id, &name, &backend, click.modifiers().shift, window, cx);
        })
    })
}

/// The menu in the corner of a card, and a way to its folder below that.
pub(crate) fn card_corner(item: &InstanceEntry, data: &DataEntities, cx: &App) -> impl IntoElement + use<> {
    let folder = item_folder(item);
    v_flex()
        .absolute()
        .right_2()
        .top_2()
        .gap_1()
        .child(
            h_flex()
                .child(menu_button(item, data, gpui_component::Size::Small))
                .children(delete_button_for(item, data, cx).map(|button| button.small())),
        )
        .child(folder_button(("card-folder", item.id.index), folder))
}

pub(crate) fn folder_button(id: impl Into<ElementId>, folder: impl Into<PathBuf>) -> Button {
    let folder = folder.into();
    Button::new(id)
        .ghost()
        .small()
        .icon(PandoraIcon::FolderOpen)
        .tooltip(t::instance::open_folder())
        .on_click(move |_, window, cx| crate::open_folder(&folder, window, cx))
}

/// A destructive popup menu entry, drawn in the theme's danger colour so it stands apart from the
/// harmless actions above it.
pub fn delete_menu_item(label: &'static str) -> PopupMenuItem {
    PopupMenuItem::element(move |_, cx| {
        let danger = cx.theme().danger;
        h_flex()
            .gap_2()
            .text_color(danger)
            .child(Icon::new(PandoraIcon::Trash2).size_4().text_color(danger))
            .child(label)
    })
}

/// Shift-clicking skips the confirmation when the user has enabled quick deletion.
pub fn delete_instance(
    id: bridge::instance::InstanceID,
    name: &SharedString,
    backend_handle: &bridge::handle::BackendHandle,
    shift: bool,
    window: &mut Window,
    cx: &mut App,
) {
    if shift && InterfaceConfig::get(cx).quick_delete_instance {
        backend_handle.send(MessageToBackend::DeleteInstance { id });
    } else {
        modals::delete_instance::open_delete_instance(id, name.clone(), backend_handle.clone(), window, cx);
    }
}

fn render_play_button(item: &InstanceEntry, index: usize, data: DataEntities) -> Button {
    let name = item.name.clone();
    let id = item.id;
    match item.status {
        InstanceStatus::NotRunning => Button::new(("start_instance", index))
            .success()
            .icon(PandoraIcon::Play)
            .label(t::instance::start::label())
            .on_click(move |_, window, cx| {
                root::start_instance(id, name.clone(), None, &data, window, cx);
            }),
        InstanceStatus::Launching => Button::new(("launching", index)).warning().label("..."),
        InstanceStatus::Stopping => Button::new(("launching", index)).danger().label("..."),
        InstanceStatus::Running => Button::new(("kill_instance", index))
            .danger()
            .icon(PandoraIcon::Close)
            .label(t::instance::kill())
            .on_click({
                let backend_handle = data.backend_handle.clone();
                move |_, _, _| {
                    backend_handle.send(MessageToBackend::KillInstance { id });
                }
            }),
    }
}
