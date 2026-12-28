//! The groups instances and servers are sorted into, which cards and lists show the same way.

use std::sync::Arc;

use bridge::{instance::InstanceID, message::MessageToBackend};
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme, Sizable,
    button::{Button, ButtonVariants},
    h_flex,
    menu::{DropdownMenu, PopupMenu, PopupMenuItem},
};
use indexmap::IndexMap;
use rustc_hash::FxHashSet;
use schema::game::InstanceKind;

use crate::{
    component::{instance_identity::name_button, instance_list::delete_menu_item},
    entity::DataEntities,
    icon::PandoraIcon,
    interface_config::InterfaceConfig,
    modals,
};

/// What those that aren't in a group are under.
const NO_GROUP: SharedString = SharedString::new_static("No Group");

/// The members of a group, or everything that isn't in one, as indices in the order they're shown.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Section {
    pub group: Option<Arc<str>>,
    pub items: Vec<usize>,
}

/// A row of a list that has groups in it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Row {
    /// The header of a section.
    Group(usize),
    Item(usize),
}

/// Sorts items into their groups. Groups without members only show if they were `saved`. The ones
/// that `order` doesn't know come first, and whatever isn't in a group last.
pub(super) fn sections(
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
pub(super) fn has_groups(sections: &[Section]) -> bool {
    sections.iter().any(|section| section.group.is_some())
}

/// The rows of a list with these sections in it, without the members of those that are `closed`.
pub(super) fn rows(sections: &[Section], closed: &FxHashSet<SharedString>) -> Vec<Row> {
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

/// A group with what it takes to change it, for its header and the menu on that.
#[derive(Clone)]
pub(super) struct Group {
    pub kind: InstanceKind,
    /// There's none for whatever isn't in a group.
    pub name: Option<Arc<str>>,
    pub members: Vec<(InstanceID, SharedString)>,
    pub data: DataEntities,
}

impl Group {
    pub fn label(&self) -> SharedString {
        label(self.name.as_ref())
    }

    pub fn is_open(&self, cx: &App) -> bool {
        !InterfaceConfig::get(cx).groups_closed(self.kind).contains(&self.label())
    }

    pub fn toggle(&self, window: &mut Window, cx: &mut App) {
        let label = self.label();
        let closed = InterfaceConfig::get_mut(cx).groups_closed_mut(self.kind);
        if !closed.remove(&label) {
            closed.insert(label);
        }
        window.refresh();
    }

    /// Puts an instance in this group, or takes it out of the one it's in.
    pub fn take(&self, instance: InstanceID) {
        self.data.backend_handle.send(MessageToBackend::MoveInstanceToGroup {
            instance_id: instance,
            group: self.name.clone().unwrap_or_default(),
        });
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
            .label(match self.kind {
                InstanceKind::Client => t::instance::new(),
                InstanceKind::DedicatedServer => t::server::create::title(),
            });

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
        let kind = self.kind;
        if self.members.is_empty() {
            return menu.separator().item(delete_menu_item(t::instance::group::delete()).on_click(
                move |_, window, cx| {
                    InterfaceConfig::get_mut(cx).forget_group(kind, &name);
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
                for (instance, _) in &group.members {
                    ungrouped.take(*instance);
                }
                InterfaceConfig::get_mut(cx).forget_group(kind, &name);
                window.refresh();
            }
        }))
        .separator()
        .item(delete_menu_item(t::instance::group::delete()).on_click({
            let group = self.clone();
            move |_, window, cx| {
                modals::delete_group::open_delete_group(
                    kind,
                    name.clone(),
                    group.members.clone(),
                    group.data.backend_handle.clone(),
                    window,
                    cx,
                );
            }
        }))
    }

    fn rename(&self, window: &mut Window, cx: &mut App) {
        if let Some(name) = &self.name {
            modals::rename_group::open(self.kind, name.clone().into(), self.data.clone(), window, cx);
        }
    }

    /// Asks for what to make, which goes in this group.
    fn create_in(&self, window: &mut Window, cx: &mut App) {
        open_create(self.kind, &self.data, self.name.clone().map(SharedString::from), window, cx);
    }
}

/// Asks for the instance or server to make.
pub(super) fn open_create(
    kind: InstanceKind,
    data: &DataEntities,
    group: Option<SharedString>,
    window: &mut Window,
    cx: &mut App,
) {
    let instances = data.instances.clone();
    let backend = data.backend_handle.clone();
    match kind {
        InstanceKind::Client => {
            let metadata = data.metadata.clone();
            modals::create_instance::open_create_instance(metadata, instances, backend, group, window, cx)
        },
        InstanceKind::DedicatedServer => {
            modals::create_server::open_create_server(instances, backend, None, group, window, cx)
        },
    }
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
