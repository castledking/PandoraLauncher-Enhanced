use std::sync::Arc;

use bridge::{handle::BackendHandle, instance::InstanceStatus, message::MessageToBackend};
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
use indexmap::IndexMap;
use rustc_hash::FxHashMap;
use schema::game::{GameId, InstanceKind};

use crate::{
    component::{
        clipped_element::AnimatedClippedElement,
        instance_identity::{card_size, editable_icon, editable_name, select_icon},
        list_order,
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
    // Cards always use manual order. A column sort is only a projection of these items.
    items: Vec<InstanceEntry>,
    order: list_order::ListOrder,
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
                        list.sort_rows();
                        cx.notify();
                    }
                });
            let _instance_modified_subscription =
                cx.subscribe(&instances, |table, _, event: &InstanceModifiedEvent, cx| {
                    table.delegate_mut().update_item(&event.instance, cx);
                });
            let mut list = Self {
                columns: Self::columns(kind, cx),
                kind,
                items,
                order: Default::default(),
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

    fn columns(kind: InstanceKind, cx: &App) -> Vec<Column> {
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
        let mut columns = vec![
            column("grip", "", 26.).fixed_left().resizable(false).p_0(),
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
        ];
        if server {
            columns.push(column("status", t::server::column::status(), 112.));
        }
        columns.push(column("remove", "", 44.).resizable(false));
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
        self.sort_rows();
    }

    fn sort_rows(&mut self) {
        self.order.refresh(&self.items, |item, key| match key {
            "name" => item.display_name(),
            "version" => item.configuration.minecraft_version.as_str().into(),
            "platform" => item.display_platform().to_owned().into(),
            _ => SharedString::default(),
        });
    }

    fn save_order(&self, cx: &mut App) {
        *InterfaceConfig::get_mut(cx).manual_order_mut(self.kind) =
            self.order.names(&self.items, |item| item.name.clone());
    }

    fn move_item(table: &mut TableState<Self>, source: &str, target: &str, cx: &mut Context<TableState<Self>>) {
        let list = table.delegate_mut();
        if !list_order::move_item(&mut list.items, source, target, |item| &item.name) {
            return;
        }
        let sorted = !list.order.manual();
        list.order.clear();
        list.save_order(cx);
        if sorted {
            table.refresh(cx);
        }
        table.clear_selection(cx);
    }

    pub fn show_empty_state(&self, view: ViewMode, cx: &App) -> bool {
        self.items.is_empty()
            && (view != ViewMode::Cards || InterfaceConfig::get(cx).saved_groups(self.kind).is_empty())
    }

    pub fn open_create(table: &Entity<TableState<Self>>, window: &mut Window, cx: &mut App) {
        let list = table.read(cx).delegate();
        let data = &list.data;
        let metadata = data.metadata.clone();
        let instances = data.instances.clone();
        let backend = data.backend_handle.clone();
        match list.kind {
            InstanceKind::Client => {
                modals::create_instance::open_create_instance(metadata, instances, backend, None, window, cx)
            },
            InstanceKind::DedicatedServer => {
                modals::create_server::open_create_server(metadata, instances, backend, None, window, cx)
            },
        }
    }

    /// Paint this layer first so cards and group headers can consume right-clicks.
    pub fn creation_background(table: &Entity<TableState<Self>>, top: Pixels) -> impl IntoElement + use<> {
        let table = table.clone();
        div()
            .id(("creation-background", table.entity_id()))
            .absolute()
            .inset_0()
            .top(top)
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

    pub fn render_table(table: &Entity<TableState<Self>>, view: ViewMode, cx: &App) -> AnyElement {
        let list = table.read(cx).delegate();
        let height = view.row_height(cx);
        // The table has one header row and fills the unused space with placeholder rows.
        let top = height * (list.items.len() + 1) as f32;
        div()
            .relative()
            .size_full()
            .child(Self::creation_background(table, top))
            .child(DataTable::new(table).with_size(height).bordered(false).scrollbar_visible(true, true))
            .into_any_element()
    }

    pub fn render_cards(&self, cx: &mut Context<TableState<Self>>) -> AnyElement {
        let is_server = self.kind == InstanceKind::DedicatedServer;
        let bg_opacity = InterfaceConfig::get(cx).bg_opacity();
        let mut members = IndexMap::<Option<Arc<str>>, Vec<&InstanceEntry>>::default();
        for item in &self.items {
            members.entry(item.configuration.group.clone()).or_default().push(item);
        }
        for group in InterfaceConfig::get(cx).saved_groups(self.kind) {
            members.entry(Some(group.clone())).or_default();
        }
        let mut menus = FxHashMap::default();
        let mut by_group = IndexMap::<Option<Arc<str>>, Vec<AnyElement>>::default();
        for (group, items) in members {
            if let Some(group) = &group {
                let members = items.iter().map(|item| (item.id, item.name.clone())).collect();
                menus.insert(
                    group.clone(),
                    GroupMenu {
                        kind: self.kind,
                        members,
                        backend_handle: self.data.backend_handle.clone(),
                    },
                );
            }
            let cards = items
                .into_iter()
                .map(|item| self.render_card(item, cx, bg_opacity).into_any_element())
                .collect();
            by_group.insert(group, cards);
        }

        let size = card_size(cx);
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

            let config = InterfaceConfig::get(cx);
            let ordering = if is_server {
                &config.server_group_order
            } else {
                &config.instance_group_order
            };

            by_group.sort_by_cached_key(|group_name, _| {
                if let Some(group_name) = group_name {
                    ordering
                        .iter()
                        .position(|ordering_name| ordering_name == group_name)
                        .or_else(|| config.instance_group_order.iter().position(|name| name == group_name))
                        .map(|v| v + 1)
                        .unwrap_or(0)
                } else {
                    usize::MAX
                }
            });

            if size_without_no_group == 1 {
                v_flex()
                    .w_full()
                    .gap_2()
                    .children(by_group.into_iter().map(|(group_name, children)| {
                        let menu = group_name.as_ref().and_then(|group| menus.remove(group));
                        let group_name = group_name.clone().map(SharedString::from).unwrap_or("No Group".into());
                        Self::render_card_group(
                            is_server,
                            group_name,
                            children,
                            menu,
                            self.data.backend_handle.clone(),
                            cx,
                            None,
                        )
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
                        let config = InterfaceConfig::get_mut(cx);
                        let order = if is_server {
                            &mut config.server_group_order
                        } else {
                            &mut config.instance_group_order
                        };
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
                            is_server,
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
                            is_server,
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
        is_server: bool,
        group_name: SharedString,
        children: Vec<AnyElement>,
        menu: Option<GroupMenu>,
        backend_handle: BackendHandle,
        cx: &mut App,
        drag_info: Option<ReorderableDragInfo>,
    ) -> AnyElement {
        let size = card_size(cx);

        let config = InterfaceConfig::get(cx);
        let closed = if is_server {
            &config.server_groups_closed
        } else {
            &config.instance_groups_closed
        };
        let open = !closed.contains(&group_name);
        let group_target = menu.as_ref().map(|_| Arc::<str>::from(group_name.as_str()));
        let backend = backend_handle.clone();

        v_flex()
            .child(
                h_flex()
                    .pb_1()
                    .gap_2()
                    .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                    .drag_over(move |style, drag: &CardDragInfo, _, cx| {
                        if drag.is_server == is_server {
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
                            if drag.is_server != is_server {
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
                                    Button::new((group_name.clone(), 0x23B40E19))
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
                                Button::new((group_name.clone(), 0x23B40E18))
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
                                            let config = InterfaceConfig::get_mut(cx);
                                            let closed = if is_server {
                                                &mut config.server_groups_closed
                                            } else {
                                                &mut config.instance_groups_closed
                                            };
                                            if open {
                                                closed.insert(group_name.clone());
                                            } else {
                                                closed.remove(&group_name);
                                            }
                                        }
                                    }),
                            ),
                    ),
            )
            .child(Separator::horizontal().pb_2())
            .child(AnimatedClippedElement::new((group_name, 0x23B40E17).into(), open, move |amount| {
                ResponsiveGrid::new(size)
                    .size_full()
                    .gap_4()
                    .children(children)
                    .opacity(amount)
                    .into_any_element()
            }))
            .into_any_element()
    }

    fn render_card(&self, item: &InstanceEntry, cx: &mut Context<TableState<Self>>, bg_opacity: f32) -> Stateful<Div> {
        let is_server = self.kind == InstanceKind::DedicatedServer;
        let card = if is_server {
            servers_page::render_server_card(item, &self.data, cx)
        } else {
            self.render_instance_card(item, cx, bg_opacity)
        };
        let target_id = item.id;
        let target_name = item.name.clone();
        let target_group = item.configuration.group.clone().map(SharedString::from);
        let drag_info = CardDragInfo {
            id: item.id,
            name: item.name.clone(),
            is_server,
            current_group: target_group.clone(),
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
                if drag.is_server != is_server || drag.id == target_id {
                    return;
                }
                if drag.current_group != target_group {
                    table.delegate().data.backend_handle.send(MessageToBackend::MoveInstanceToGroup {
                        instance_id: drag.id,
                        group: target_group.as_ref().map(|g| g.to_string().into()).unwrap_or_else(|| "".into()),
                    });
                }
                Self::move_item(table, &drag.name, &target_name, cx);
                window.refresh();
            }))
    }

    fn render_instance_card(&self, item: &InstanceEntry, cx: &mut App, bg_opacity: f32) -> Stateful<Div> {
        let index = item.id.index;
        let loader_and_version = format!(
            "{} {}",
            item.configuration.loader.pretty_name(),
            item.configuration.minecraft_version.as_str(),
        );

        let icon = editable_icon(item, &self.data.backend_handle, ViewMode::Cards, cx);
        let play_button = render_play_button(item, index, self.data.clone());

        let menu = Button::new(("menu", index))
            .ghost()
            .small()
            .icon(PandoraIcon::Menu)
            .dropdown_menu_with_anchor(Anchor::TopRight, {
                let instance = item.clone();
                let data = self.data.clone();
                move |this, _window, _cx| {
                    this.item(PopupMenuItem::new("Move to Group").on_click({
                        let instance_id = instance.id;
                        let instance_name = instance.name.clone();
                        let instances = data.instances.clone();
                        let backend_handle = data.backend_handle.clone();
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
                    .item(PopupMenuItem::new(t::common::rename()).on_click({
                        let instance_id = instance.id;
                        let instance_name = instance.name.clone();
                        let backend_handle = data.backend_handle.clone();
                        move |_, window, cx| {
                            modals::rename_instance::open_rename_instance(
                                instance_id,
                                instance_name.clone(),
                                backend_handle.clone(),
                                window,
                                cx,
                            );
                        }
                    }))
                    .item(PopupMenuItem::new(t::instance::select_icon()).on_click({
                        let instance_id = instance.id;
                        let backend_handle = data.backend_handle.clone();
                        move |_, window, cx| select_icon(instance_id, &backend_handle, window, cx)
                    }))
                    .separator()
                    .item(delete_menu_item(t::instance::delete()).on_click({
                        let instance_id = instance.id;
                        let instance_name = instance.name.clone();
                        let backend_handle = data.backend_handle.clone();
                        move |_, window, cx| {
                            // Menu items are handed an empty click event, so the shift state has
                            // to come from the window instead
                            delete_instance(
                                instance_id,
                                &instance_name,
                                &backend_handle,
                                window.modifiers().shift,
                                window,
                                cx,
                            );
                        }
                    }))
                }
            });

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
            .bg(theme.group_box.opacity(bg_opacity * 0.4))
            .rounded(theme.radius_lg)
            .child(div().absolute().right_2().top_2().child(menu))
            .child(
                h_flex().w_full().gap_2().child(icon).child(
                    v_flex()
                        .truncate()
                        .w_full()
                        .child(editable_name(item, &self.data.backend_handle))
                        .child(loader_and_version)
                        .pr_6(),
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
}

impl TableDelegate for InstanceList {
    fn columns_count(&self, _cx: &App) -> usize {
        self.columns.len()
    }

    fn rows_count(&self, _cx: &App) -> usize {
        self.items.len()
    }

    fn column(&self, col_ix: usize, _cx: &App) -> gpui_component::table::Column {
        self.columns[col_ix].clone()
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
        let Some(item) = self.items.get(row_ix).filter(|_| self.order.manual()) else {
            return div().id(("row", row_ix));
        };
        let table = cx.entity();
        let target = item.name.clone();
        list_order::drop_row(cx.entity_id(), row_ix, move |source, _, cx| {
            table.update(cx, |table, cx| Self::move_item(table, source, &target, cx));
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
        self.sort_rows();
    }

    fn render_td(
        &mut self,
        row_ix: usize,
        col_ix: usize,
        _window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let item = &self.items[self.order.index(row_ix)];
        let id = item.id;
        let config = InterfaceConfig::get(cx);
        let view = match self.kind {
            InstanceKind::Client => config.instances_view_mode,
            InstanceKind::DedicatedServer => config.servers_view_mode,
        };
        let compact = view == ViewMode::Compact;
        let button_size = if compact {
            gpui_component::Size::XSmall
        } else {
            gpui_component::Size::Small
        };
        let backend = &self.data.backend_handle;
        match self.columns[col_ix].key.as_ref() {
            "grip" if self.order.manual() => list_order::drag_handle(cx.entity_id(), row_ix, item.name.clone(), cx),
            "name" => h_flex()
                .size_full()
                .gap_1p5()
                .child(editable_icon(item, backend, view, cx))
                .child(editable_name(item, backend))
                .into_any_element(),
            "version" => item.configuration.minecraft_version.as_str().into_any_element(),
            "platform" => SharedString::from(item.display_platform().to_owned()).into_any_element(),
            "status" => servers_page::status_pill(item.status, cx).into_any_element(),
            "controls" => {
                let name = item.name.clone();
                let (play, page, parent, folder) = if let Some(server) = &item.configuration.server {
                    (
                        servers_page::power_button(id, item.status, backend),
                        ui::PageType::ServerPage { name },
                        ui::PageType::Servers,
                        server.platform.working_directory(&item.dot_minecraft_folder),
                    )
                } else {
                    (
                        render_play_button(item, id.index, self.data.clone()),
                        ui::PageType::InstancePage { name },
                        ui::PageType::Instances,
                        item.dot_minecraft_folder.to_path_buf(),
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
            "remove" => {
                let backend = backend.clone();
                let name = item.name.clone();
                h_flex()
                    .size_full()
                    .child(
                        Button::new(("remove", id.index))
                            .danger()
                            .with_size(button_size)
                            .compact()
                            .icon(PandoraIcon::Trash2)
                            .on_click(move |click: &ClickEvent, window, cx| {
                                cx.stop_propagation();
                                window.prevent_default();
                                delete_instance(id, &name, &backend, click.modifiers().shift, window, cx);
                            }),
                    )
                    .into_any_element()
            },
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

/// The actions on a group's header menu, over the instances in it.
#[derive(Clone)]
struct GroupMenu {
    kind: InstanceKind,
    members: Vec<(bridge::instance::InstanceID, SharedString)>,
    backend_handle: bridge::handle::BackendHandle,
}

impl GroupMenu {
    fn build(&self, menu: PopupMenu, group_name: SharedString) -> PopupMenu {
        let kind = self.kind;
        if self.members.is_empty() {
            return menu.item(delete_menu_item(t::instance::group::delete()).on_click(move |_, window, cx| {
                InterfaceConfig::get_mut(cx).forget_group(kind, &group_name);
                window.refresh();
            }));
        }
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
                InterfaceConfig::get_mut(cx).forget_group(kind, &group_name);
            }
        }))
        .separator()
        .item(delete_menu_item(t::instance::group::delete()).on_click({
            let menu = self.clone();
            move |_, window, cx| {
                modals::delete_group::open_delete_group(
                    kind,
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

/// Shift-clicking skips the confirmation when the user has enabled quick deletion.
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
