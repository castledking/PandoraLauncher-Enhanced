//! The groups instances and servers are sorted into, which cards and lists show the same way.

use std::sync::Arc;

use bridge::{instance::InstanceID, message::MessageToBackend};
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme, Sizable, StyledExt,
    button::{Button, ButtonVariants},
    h_flex,
    menu::{ContextMenuExt, DropdownMenu, PopupMenu, PopupMenuItem},
    separator::Separator,
    table::{TableDelegate, TableState},
    v_flex,
};
use indexmap::IndexMap;
use rustc_hash::FxHashSet;
use schema::game::InstanceKind;

use crate::{
    component::{
        clipped_element::AnimatedClippedElement,
        instance_identity::{card_size, name_button},
        instance_list::delete_menu_item,
        list_order,
        reorderable::{CardDragInfo, Reorderable, ReorderableDragInfo, ReorderableState, SimpleDragPreview},
        responsive_grid::ResponsiveGrid,
    },
    entity::DataEntities,
    icon::PandoraIcon,
    interface_config::{GroupsOf, InterfaceConfig},
    modals,
};

/// What those that aren't in a group are under.
const NO_GROUP: SharedString = SharedString::new_static("No Group");

/// The members of a group, or everything that isn't in one, as indices in the order they're shown.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Section {
    pub group: Option<Arc<str>>,
    pub items: Vec<usize>,
}

/// A row of a list that has groups in it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Row {
    /// The header of a section.
    Group(usize),
    Item(usize),
}

/// Sorts items into their groups. Groups without members only show if they were `saved`. The ones
/// that `order` doesn't know come first, and whatever isn't in a group last.
pub(crate) fn sections(
    items: impl Iterator<Item = (usize, Option<Arc<str>>)>,
    saved: &[Arc<str>],
    order: impl Fn(&str) -> Option<usize>,
) -> Vec<Section> {
    let mut sections = IndexMap::<Option<Arc<str>>, Vec<usize>>::default();
    for (index, group) in items {
        sections.entry(group).or_default().push(index);
    }
    for group in saved {
        sections.entry(Some(group.clone())).or_default();
    }
    sections.sort_by_cached_key(|group, _| match group {
        Some(group) => (false, order(group)),
        None => (true, None),
    });
    sections.into_iter().map(|(group, items)| Section { group, items }).collect()
}

/// Whether there's a group at all. Without any, there's nothing to put headers over.
pub(crate) fn has_groups(sections: &[Section]) -> bool {
    sections.iter().any(|section| section.group.is_some())
}

/// The rows of a list with these sections in it, without the members of those that are `closed`.
pub(crate) fn rows(sections: &[Section], closed: &FxHashSet<SharedString>) -> Vec<Row> {
    let headers = has_groups(sections);
    let mut rows = Vec::new();
    for (index, section) in sections.iter().enumerate() {
        if headers {
            rows.push(Row::Group(index));
            if closed.contains(label(section.group.as_ref()).as_ref()) {
                continue;
            }
        }
        rows.extend(section.items.iter().copied().map(Row::Item));
    }
    rows
}

fn label(group: Option<&Arc<str>>) -> SharedString {
    group.map_or(NO_GROUP, |group| group.clone().into())
}

/// What can be in a group.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Member {
    Minecraft(InstanceID),
    /// By the instance's ID and home, or a server's folder.
    Horizon(InstanceKind, String),
}

/// Puts something in a group, or takes it out of the one it's in.
pub(crate) fn put_in_group(member: &Member, group: Option<&str>, data: &DataEntities, cx: &mut App) {
    match member {
        Member::Minecraft(id) => data.backend_handle.send(MessageToBackend::MoveInstanceToGroup {
            instance_id: *id,
            group: group.unwrap_or_default().into(),
        }),
        Member::Horizon(kind, key) => {
            let members = &mut InterfaceConfig::get_mut(cx).horizon_groups_mut(*kind).members;
            match group.map(str::trim).filter(|group| !group.is_empty()) {
                Some(group) => _ = members.insert(key.clone(), group.into()),
                None => _ = members.remove(key),
            }
            cx.refresh_windows();
        },
    }
}

/// The groups there are, in order.
pub(crate) fn group_names(of: GroupsOf, data: &DataEntities, cx: &App) -> Vec<SharedString> {
    match of {
        GroupsOf::Minecraft(kind) => data.instances.read(cx).group_names(kind, cx),
        GroupsOf::Horizon(kind) => {
            let config = InterfaceConfig::get(cx);
            let members = &config.horizon_groups(kind).members;
            // Not those of what's gone since
            let there = data.horizon.read(cx).keys(kind).into_iter();
            let used = there.filter_map(|key| members.get(&key).cloned());
            let names: indexmap::IndexSet<_> = used.chain(config.saved_groups(of).iter().cloned()).collect();
            let mut names: Vec<_> = names.into_iter().collect();
            names.sort_by_cached_key(|name| config.group_order(of).iter().position(|group| group == name));
            names.into_iter().map(SharedString::from).collect()
        },
    }
}

pub(crate) fn group_members(of: GroupsOf, group: &str, data: &DataEntities, cx: &App) -> Vec<Member> {
    match of {
        GroupsOf::Minecraft(kind) => {
            let members = data.instances.read(cx).group_members(kind, group, cx);
            members.into_iter().map(Member::Minecraft).collect()
        },
        GroupsOf::Horizon(kind) => {
            let members = &InterfaceConfig::get(cx).horizon_groups(kind).members;
            let inside = members.iter().filter(|(_, name)| ***name == *group);
            inside.map(|(key, _)| Member::Horizon(kind, key.clone())).collect()
        },
    }
}

/// A group with what it takes to change it, for its header and the menu on that.
#[derive(Clone)]
pub(crate) struct Group {
    pub of: GroupsOf,
    /// There's none for whatever isn't in a group.
    pub name: Option<Arc<str>>,
    pub members: Vec<(Member, SharedString)>,
    pub data: DataEntities,
}

impl Group {
    pub fn label(&self) -> SharedString {
        label(self.name.as_ref())
    }

    pub fn is_open(&self, cx: &App) -> bool {
        !InterfaceConfig::get(cx).groups_closed(self.of).contains(&self.label())
    }

    pub fn toggle(&self, window: &mut Window, cx: &mut App) {
        let label = self.label();
        let closed = InterfaceConfig::get_mut(cx).groups_closed_mut(self.of);
        if !closed.remove(&label) {
            closed.insert(label);
        }
        window.refresh();
    }

    pub fn take(&self, member: &Member, cx: &mut App) {
        put_in_group(member, self.name.as_deref(), &self.data, cx);
    }

    /// The name of the group with everything there is to do with it.
    pub fn title(&self, grip: Option<AnyElement>, cx: &App) -> Div {
        let label = self.label();
        let muted = cx.theme().muted_foreground;
        let id = |part: usize| ElementId::from((label.clone(), part));
        let name = if self.name.is_some() {
            let group = self.clone();
            name_button(id(0x23B40E1A), label.clone(), move |window, cx| group.rename(window, cx))
        } else {
            div().truncate().child(label.clone()).into_any_element()
        };
        let menu = self.name.is_some().then(|| {
            let group = self.clone();
            Button::new(id(0x23B40E19))
                .ghost()
                .small()
                .icon(PandoraIcon::Menu)
                .dropdown_menu_with_anchor(Anchor::TopLeft, move |menu, _, _| group.menu(menu))
        });
        let chevron = Button::new(id(0x23B40E18)).ghost().small().icon(if self.is_open(cx) {
            PandoraIcon::ChevronDown
        } else {
            PandoraIcon::ChevronLeft
        });
        let create = Button::new(id(0x23B40E1B))
            .ghost()
            .small()
            .text_color(muted)
            .icon(PandoraIcon::Plus)
            .label(create_label(self.of));

        h_flex()
            .min_w_0()
            .gap_2()
            .children(grip)
            .child(name)
            .child(div().flex_shrink_0().text_sm().text_color(muted).child(self.members.len().to_string()))
            .child(
                h_flex()
                    .flex_shrink_0()
                    .children(menu)
                    .child(chevron.on_click({
                        let group = self.clone();
                        move |_, window, cx| {
                            cx.stop_propagation();
                            group.toggle(window, cx);
                        }
                    }))
                    .child(create.on_click({
                        let group = self.clone();
                        move |_, window, cx| {
                            cx.stop_propagation();
                            group.create_in(window, cx);
                        }
                    })),
            )
    }

    pub fn menu(&self, menu: PopupMenu) -> PopupMenu {
        let Some(name) = self.name.clone().map(SharedString::from) else {
            return menu;
        };
        let group = self.clone();
        let menu =
            menu.item(PopupMenuItem::new(t::common::rename()).on_click(move |_, window, cx| group.rename(window, cx)));
        let of = self.of;
        if self.members.is_empty() {
            return menu.separator().item(delete_menu_item(t::instance::group::delete()).on_click(
                move |_, window, cx| {
                    InterfaceConfig::get_mut(cx).forget_group(of, &name);
                    window.refresh();
                },
            ));
        }
        menu.item(PopupMenuItem::new(t::instance::group::ungroup()).on_click({
            let group = self.clone();
            let name = name.clone();
            move |_, window, cx| {
                let ungrouped = Group {
                    name: None,
                    ..group.clone()
                };
                for (member, _) in &group.members {
                    ungrouped.take(member, cx);
                }
                InterfaceConfig::get_mut(cx).forget_group(of, &name);
                window.refresh();
            }
        }))
        // Horizon's servers aren't deleted from here, only taken off the list
        .when(self.of != GroupsOf::Horizon(InstanceKind::DedicatedServer), |menu| {
            let group = self.clone();
            menu.separator().item(
                delete_menu_item(t::instance::group::delete()).on_click({
                    move |_, window, cx| modals::delete_group::open_delete_group(group.clone(), window, cx)
                }),
            )
        })
    }

    fn rename(&self, window: &mut Window, cx: &mut App) {
        if let Some(name) = &self.name {
            modals::rename_group::open(self.of, name.clone().into(), self.data.clone(), window, cx);
        }
    }

    /// Asks for what to make, which goes in this group.
    fn create_in(&self, window: &mut Window, cx: &mut App) {
        open_create(self.of, &self.data, self.name.clone().map(SharedString::from), window, cx);
    }
}

fn create_label(of: GroupsOf) -> &'static str {
    let (GroupsOf::Minecraft(kind) | GroupsOf::Horizon(kind)) = of;
    match kind {
        InstanceKind::Client => t::instance::new(),
        InstanceKind::DedicatedServer => t::server::create::title(),
    }
}

/// Asks for the instance or server to make.
pub(crate) fn open_create(
    of: impl Into<GroupsOf>,
    data: &DataEntities,
    group: Option<SharedString>,
    window: &mut Window,
    cx: &mut App,
) {
    let instances = data.instances.clone();
    let backend = data.backend_handle.clone();
    match of.into() {
        GroupsOf::Horizon(kind) => crate::pages::horizon::list::open_create(kind.into(), data, group, window, cx),
        GroupsOf::Minecraft(InstanceKind::Client) => {
            let metadata = data.metadata.clone();
            modals::create_instance::open_create_instance(metadata, instances, backend, group, window, cx)
        },
        GroupsOf::Minecraft(InstanceKind::DedicatedServer) => {
            modals::create_server::open_create_server(instances, backend, None, group, window, cx)
        },
    }
}

/// The cards of each group under its header. What isn't in one comes last. The headers can be
/// dragged, and take cards.
pub(crate) fn card_groups(
    mut groups: Vec<(Group, Vec<AnyElement>)>,
    reorder: &Entity<ReorderableState>,
    cx: &mut App,
) -> AnyElement {
    let named = groups.iter().filter(|(group, _)| group.name.is_some()).count();
    if named > 1 && !cx.has_active_drag() {
        let moved = reorder.update(cx, |state, _| state.take_reorder());
        if let Some((from, to)) = moved.filter(|&(from, to)| from < named && to < named) {
            let of = groups[from].0.of;
            let group = groups.remove(from);
            groups.insert(to, group);
            let order = groups.iter().filter_map(|(group, _)| group.name.clone()).collect();
            *InterfaceConfig::get_mut(cx).group_order_mut(of) = order;
        }
    }

    let ungrouped = groups.split_off(named);
    let column = v_flex().w_full().gap_2();
    let column = if named > 1 {
        let reorderable = Reorderable::new(reorder, named, cx, move |index, info, _, cx| {
            let Some((group, cards)) = groups.get_mut(index) else {
                return div().into_any_element();
            };
            card_group(group, std::mem::take(cards), Some(info), cx)
        });
        column.child(reorderable.w_full().v_flex().gap_2())
    } else {
        column.children(groups.into_iter().map(|(group, cards)| card_group(&group, cards, None, cx)))
    };
    column
        .children(ungrouped.into_iter().map(|(group, cards)| card_group(&group, cards, None, cx)))
        .into_any_element()
}

fn card_group(
    group: &Group,
    cards: Vec<AnyElement>,
    drag_info: Option<ReorderableDragInfo>,
    cx: &mut App,
) -> AnyElement {
    let of = group.of;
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
            if drag.of == of {
                style.bg(cx.theme().primary.opacity(0.12)).rounded(cx.theme().radius)
            } else {
                style
            }
        })
        .on_drop({
            let group = group.clone();
            move |drag: &CardDragInfo, window, cx| {
                let name = group.name.clone().map(SharedString::from);
                if drag.of == of && drag.current_group != name {
                    group.take(&drag.member, cx);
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

/// The header of a group in a list, over all of its row. The cells of that are empty. Rows and
/// other groups can be dropped on it.
pub(crate) fn group_row<D: TableDelegate>(
    row: usize,
    group: Group,
    on_row: impl Fn(&str, &mut Window, &mut App) + 'static,
    on_group: impl Fn(&str, &mut Window, &mut App) + 'static,
    cx: &mut Context<TableState<D>>,
) -> Stateful<Div> {
    let table = cx.entity();
    let edit = list_order::ListLayout::current(cx).edit;
    let grip =
        div().w(if edit { px(26.) } else { px(8.) }).h_full().flex_shrink_0().children(
            (edit && group.name.is_some()).then(|| list_order::group_handle(cx.entity_id(), group.label(), cx)),
        );
    let title = group.title(Some(grip.into_any_element()), cx);
    let header = div().id(("group", row)).relative().bg(cx.theme().foreground.opacity(0.04));
    list_order::drop_on_group(header, cx.entity_id(), on_row, on_group).child(
        title
            .id(("group-title", row))
            .absolute()
            .inset_0()
            .gap_1p5()
            .font_medium()
            .on_click(move |_, window, cx| {
                cx.stop_propagation();
                group.toggle(window, cx);
                table.update(cx, |table, cx| table.clear_selection(cx));
            }),
    )
}

/// What's behind cards or a list, with a menu to make something. Paint this layer first so cards
/// and group headers can consume right-clicks.
pub(crate) fn creation_background<D: TableDelegate>(
    of: GroupsOf,
    data: &DataEntities,
    table: &Entity<TableState<D>>,
    top: Pixels,
) -> impl IntoElement + use<D> {
    let table = table.clone();
    let data = data.clone();
    div()
        .id(("creation-background", table.entity_id()))
        .absolute()
        .inset_0()
        .top(top)
        .on_mouse_down(MouseButton::Right, move |_, _, cx| {
            // Or the menu of the row that had one last would open as well
            table.update(cx, |table, cx| table.set_right_clicked_row(None, cx))
        })
        .context_menu(move |menu, _, _| {
            let (create, group) = (data.clone(), data.clone());
            menu.item(
                PopupMenuItem::new(create_label(of))
                    .icon(PandoraIcon::Plus)
                    .on_click(move |_, window, cx| open_create(of, &create, None, window, cx)),
            )
            .item(
                PopupMenuItem::new(t::instance::group::new())
                    .icon(PandoraIcon::Folder)
                    .on_click(move |_, window, cx| modals::create_group::open(of, group.clone(), window, cx)),
            )
        })
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::{Row, Section, has_groups, rows, sections};

    fn group(name: &str) -> Option<Arc<str>> {
        Some(name.into())
    }

    #[test]
    fn lists_have_a_header_over_each_group_and_leave_out_what_is_closed() {
        let order = ["b", "a"];
        let position = |name: &str| order.iter().position(|group| *group == name);
        let items = [group("a"), None, group("new"), group("b"), group("a")];
        let grouped = sections(items.into_iter().enumerate(), &["a".into(), "empty".into()], position);
        let names: Vec<_> = grouped.iter().map(|section| section.group.as_deref()).collect();
        assert_eq!(names, [Some("new"), Some("empty"), Some("b"), Some("a"), None]);
        assert_eq!(grouped[3].items, [0, 4]);

        let closed = ["b".into(), "No Group".into()].into_iter().collect();
        let expected = [
            Row::Group(0),
            Row::Item(2),
            Row::Group(1),
            Row::Group(2),
            Row::Group(3),
            Row::Item(0),
            Row::Item(4),
            Row::Group(4),
        ];
        assert_eq!(rows(&grouped, &closed), expected);
    }

    #[test]
    fn without_groups_there_are_no_headers() {
        let all = sections([(1, None), (0, None)].into_iter(), &[], |_| None);
        let everything = Section {
            group: None,
            items: vec![1, 0],
        };
        assert_eq!(all, [everything]);
        assert!(!has_groups(&all));
        // It's nowhere to be opened again
        let closed = ["No Group".into()].into_iter().collect();
        assert_eq!(rows(&all, &closed), [Row::Item(1), Row::Item(0)]);
    }
}
