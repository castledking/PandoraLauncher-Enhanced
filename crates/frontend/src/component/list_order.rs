use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme, Icon, Selectable, Sizable,
    button::{Button, ButtonVariants},
    h_flex,
    table::{Column, ColumnSort, TableDelegate, TableEvent, TableState},
    tooltip::Tooltip,
};

use std::collections::BTreeMap;

use crate::{
    component::{glass::glass, instance_identity::icon_size, reorderable::SimpleDragPreview},
    icon::PandoraIcon,
    interface_config::{InterfaceConfig, ViewMode},
};

#[derive(Clone)]
struct RowDrag {
    table: EntityId,
    index: usize,
    name: SharedString,
}

pub(crate) fn drag_handle(table: EntityId, index: usize, name: SharedString, cx: &App) -> AnyElement {
    drag_handle_for(table, index, name.clone(), name, cx)
}

/// The same for a row that's known by something else than the name it shows.
pub(crate) fn drag_handle_for(
    table: EntityId,
    index: usize,
    key: SharedString,
    name: SharedString,
    cx: &App,
) -> AnyElement {
    h_flex()
        .id(("drag-row", index))
        .size_full()
        .justify_center()
        .text_color(cx.theme().muted_foreground)
        .hover(|style| style.text_color(cx.theme().foreground))
        .cursor_grab()
        .tooltip(|window, cx| Tooltip::new(t::instance::order::drag()).build(window, cx))
        .child(Icon::new(PandoraIcon::GripVertical).size_4())
        .on_drag(
            RowDrag {
                table,
                index,
                name: key,
            },
            move |_, _, _, cx| cx.new(|_| SimpleDragPreview { name: name.clone() }),
        )
        .into_any_element()
}

/// A group being dragged to another place among the others, by its header.
#[derive(Clone)]
struct GroupDrag {
    table: EntityId,
    name: SharedString,
}

pub(crate) fn group_handle(table: EntityId, name: SharedString, cx: &App) -> AnyElement {
    h_flex()
        .id((name.clone(), 0x23B40E1D))
        .size_full()
        .justify_center()
        .text_color(cx.theme().muted_foreground)
        .hover(|style| style.text_color(cx.theme().foreground))
        .cursor_grab()
        .tooltip(|window, cx| Tooltip::new(t::instance::order::drag()).build(window, cx))
        .child(Icon::new(PandoraIcon::GripVertical).size_4())
        .on_drag(GroupDrag { table, name }, |drag, _, _, cx| {
            cx.new(|_| SimpleDragPreview {
                name: drag.name.clone(),
            })
        })
        .into_any_element()
}

/// Lets the header of a group take rows, which go in the group, and other groups, which go in its
/// place.
pub(crate) fn drop_on_group(
    header: Stateful<Div>,
    table: EntityId,
    on_row: impl Fn(&str, &mut Window, &mut App) + 'static,
    on_group: impl Fn(&str, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let highlight = move |style: StyleRefinement, from: EntityId, cx: &App| {
        if from == table {
            style.bg(cx.theme().primary.opacity(0.12))
        } else {
            style
        }
    };
    header
        .drag_over(move |style, drag: &RowDrag, _, cx| highlight(style, drag.table, cx))
        .drag_over(move |style, drag: &GroupDrag, _, cx| highlight(style, drag.table, cx))
        .on_drop(move |drag: &RowDrag, window, cx| {
            if drag.table == table {
                on_row(&drag.name, window, cx);
            }
        })
        .on_drop(move |drag: &GroupDrag, window, cx| {
            if drag.table == table {
                on_group(&drag.name, window, cx);
            }
        })
}

pub(crate) fn drop_row(
    table: EntityId,
    index: usize,
    on_drop: impl Fn(&str, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    div()
        .id(("row", index))
        .drag_over(move |style, drag: &RowDrag, _, cx| {
            if drag.table != table || drag.index == index {
                return style;
            }
            let style = style.border_color(cx.theme().primary).bg(cx.theme().primary.opacity(0.08));
            if drag.index < index {
                style.border_b_2()
            } else {
                style.border_t_2()
            }
        })
        .on_drop(move |drag: &RowDrag, window, cx| {
            if drag.table == table {
                on_drop(&drag.name, window, cx);
            }
        })
}

/// What the settings say about the columns of a list, which has them made again when it changes.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct ListLayout {
    /// Rows have a handle to drag them by.
    pub edit: bool,
    /// There's a button to delete beside the menu.
    pub delete: bool,
}

impl ListLayout {
    pub fn current(cx: &App) -> Self {
        let config = InterfaceConfig::get(cx);
        Self {
            edit: config.edit_lists,
            delete: config.show_delete_button,
        }
    }

    /// Allow space for the optional delete button beside the menu.
    pub fn menu_width(self) -> f32 {
        if self.delete { 76. } else { 44. }
    }

    /// What the name on a card leaves free for them in its corner.
    pub fn corner_width(self) -> Pixels {
        if self.delete { px(48.) } else { px(24.) }
    }
}

/// Turns the handles on and off.
pub(crate) fn edit_button(cx: &App) -> Button {
    let edit = InterfaceConfig::get(cx).edit_lists;
    Button::new("edit-lists")
        .outline()
        .icon(PandoraIcon::Pencil)
        .label(t::instance::order::edit())
        .tooltip(t::instance::order::edit_hint())
        .selected(edit)
        .on_click(move |_, window, cx| {
            InterfaceConfig::get_mut(cx).edit_lists = !edit;
            window.refresh();
        })
}

pub(crate) fn delete_button(id: impl Into<ElementId>, tooltip: &'static str) -> Button {
    Button::new(id).ghost().danger().icon(PandoraIcon::Trash2).tooltip(tooltip)
}

/// The icons have a column of their own. The compact list goes without them.
pub(crate) fn icon_column(view: ViewMode, cx: &App) -> Option<Column> {
    (view != ViewMode::Compact).then(|| {
        Column::new("icon", "")
            .width(icon_size(view, cx) + px(14.))
            .fixed_left()
            .resizable(false)
            .movable(false)
            .selectable(false)
            .p_0()
    })
}

/// A list that fills its page, as a pane of glass.
pub(crate) fn list_on_glass(list: impl IntoElement, cx: &App) -> Div {
    div().relative().size_full().child(glass(cx.theme().background)).child(list)
}

pub(crate) fn controls_column(cx: &App) -> Column {
    Column::new("controls", "")
        .width((cx.theme().font_size * 10.75).max(px(190.)))
        .fixed_left()
        .resizable(false)
        .movable(false)
        .selectable(false)
        .paddings(Edges {
            top: px(1.),
            bottom: px(1.),
            left: px(6.),
            right: px(6.),
        })
}

pub(crate) fn order_header(
    column: &Column,
    manual: bool,
    on_pick: impl Fn(bool, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    use t::instance::order;

    if column.key.as_str() != "controls" {
        return h_flex()
            .size_full()
            .text_color(cx.theme().muted_foreground)
            .child(div().truncate().child(column.name.clone()))
            .into_any_element();
    }
    if manual {
        return h_flex()
            .id("manual-order")
            .h_full()
            .text_sm()
            .text_color(cx.theme().muted_foreground)
            .tooltip(|window, cx| Tooltip::new(order::drag()).build(window, cx))
            .child(order::manual())
            .into_any_element();
    }

    let on_pick = std::rc::Rc::new(on_pick);
    let restore = on_pick.clone();
    h_flex()
        .size_full()
        .gap_1()
        .child(
            Button::new("restore-order")
                .xsmall()
                .ghost()
                .label(order::restore())
                .tooltip(order::restore_hint())
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    restore(false, window, cx);
                }),
        )
        .child(
            Button::new("save-order")
                .xsmall()
                .info()
                .label(order::save())
                .tooltip(order::save_hint())
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    on_pick(true, window, cx);
                }),
        )
        .into_any_element()
}

/// Keep the backing slice in manual order. A column sort only changes which item a row shows.
#[derive(Default)]
pub(crate) struct ListOrder {
    sort: Option<(SharedString, ColumnSort)>,
    rows: Vec<usize>,
}

impl ListOrder {
    pub fn manual(&self) -> bool {
        self.sort.is_none()
    }

    pub fn sort_by(&mut self, column: &Column, direction: ColumnSort) {
        self.sort = (direction != ColumnSort::Default).then(|| (column.key.clone(), direction));
    }

    /// Table refreshes rebuild the headers. Restore the indicator by key even
    /// when toggling the drag handles or icons shifts the column indices.
    pub fn column(&self, column: &Column) -> Column {
        let mut column = column.clone();
        if let Some((key, direction)) = &self.sort
            && column.key == *key
        {
            column.sort = Some(*direction);
        }
        column
    }

    pub fn clear(&mut self) {
        self.sort = None;
        self.rows.clear();
    }

    pub fn refresh<T>(&mut self, items: &[T], value: impl Fn(&T, &str) -> SharedString) {
        self.rows.clear();
        let Some((column, direction)) = &self.sort else {
            return;
        };
        let keys: Vec<_> = items.iter().map(|item| value(item, column)).collect();
        self.rows.extend(0..items.len());
        self.rows.sort_by(|&a, &b| {
            let order = lexical_sort::natural_lexical_cmp(&keys[a], &keys[b]);
            if *direction == ColumnSort::Descending {
                order.reverse()
            } else {
                order
            }
        });
    }

    pub fn index(&self, row: usize) -> usize {
        self.rows.get(row).copied().unwrap_or(row)
    }

    pub fn names<T>(&self, items: &[T], name: impl Fn(&T) -> SharedString) -> Vec<SharedString> {
        (0..items.len()).map(|row| name(&items[self.index(row)])).collect()
    }
}

/// New items keep the page's original ordering after any already placed by the user.
/// Don't prune missing keys here. Instances arrive individually during startup.
pub(crate) fn sort_manual<T, K: Ord>(
    items: &mut [T],
    saved: &[SharedString],
    name: impl Fn(&T) -> &str,
    fallback: impl Fn(&T) -> K,
) {
    let positions = saved
        .iter()
        .enumerate()
        .map(|(i, key)| (key.as_str(), i))
        .collect::<rustc_hash::FxHashMap<_, _>>();
    items.sort_by_cached_key(|item| {
        let rank = positions.get(name(item)).copied().unwrap_or(usize::MAX);
        (rank, fallback(item))
    });
}

/// Resolve both names at drop time in case a row disappeared or moved during the drag.
pub(crate) fn move_item<T>(items: &mut [T], source: &str, target: &str, name: impl Fn(&T) -> &str) -> bool {
    let index = |key: &str| items.iter().position(|item| name(item) == key);
    let (Some(from), Some(to)) = (index(source), index(target)) else {
        return false;
    };
    if from < to {
        items[from..=to].rotate_left(1);
    } else if from > to {
        items[to..=from].rotate_right(1);
    }
    from != to
}

/// Order keys are the names on disk. Follow confirmed renames and remove deleted entries.
pub(crate) fn update_order_key(order: &mut Vec<SharedString>, old: &str, new: Option<SharedString>) {
    if let Some(new) = new {
        if old == new.as_str() || !order.iter().any(|name| name == old) {
            return;
        }
        order.retain(|name| *name != new);
        if let Some(name) = order.iter_mut().find(|name| name.as_ref() == old) {
            *name = new;
        }
    } else {
        order.retain(|name| name != old);
    }
}

/// The widths worth saving for a list: its resizable columns only, by key, so later column
/// changes cannot shift a width onto another column. Fixed columns keep the size they are
/// built with, such as the controls column's font-derived one.
pub(crate) fn width_map(columns: &[Column], widths: &[Pixels]) -> BTreeMap<String, f32> {
    columns
        .iter()
        .zip(widths)
        .filter(|(column, _)| column.resizable)
        .map(|(column, width)| (column.key.to_string(), width.as_f32()))
        .collect()
}

/// Put saved widths back on the columns they belong to. Columns with no saved width, and
/// saved widths for columns that no longer exist, keep the built-in width.
pub(crate) fn apply_widths(columns: &mut [Column], saved: Option<&BTreeMap<String, f32>>) {
    let Some(saved) = saved else {
        return;
    };
    for column in columns.iter_mut().filter(|column| column.resizable) {
        if let Some(width) = saved.get(column.key.as_str()) {
            column.width = restored_width(column, *width);
        }
    }
}

/// A dragged resize stops at the column's own minimum and maximum, so a restored width
/// does the same. One that is not a usable number leaves the built-in width alone.
fn restored_width(column: &Column, saved: f32) -> Pixels {
    if saved.is_finite() {
        px(saved.clamp(column.min_width.as_f32(), column.max_width.as_f32()))
    } else {
        column.width
    }
}

/// Refreshing the table to clear the sort indicator rebuilds the columns from the delegate,
/// and a restart rebuilds them from the defaults, so remember resized widths in both.
/// `list` is the key the widths are saved under in the interface config.
pub(crate) fn remember_widths<T: TableDelegate + 'static>(
    cx: &mut Context<TableState<T>>,
    list: &'static str,
    columns: fn(&mut T) -> &mut [Column],
) {
    cx.subscribe(&cx.entity(), move |table, _, event: &TableEvent, cx| {
        if let TableEvent::ColumnWidthsChanged(widths) = event {
            let saved = {
                let columns = columns(table.delegate_mut());
                for (column, width) in columns.iter_mut().zip(widths) {
                    column.width = *width;
                }
                width_map(columns, widths)
            };
            let current = InterfaceConfig::get(cx).column_widths.get(list);
            if current == Some(&saved) || (current.is_none() && saved.is_empty()) {
                return;
            }
            let widths = &mut InterfaceConfig::get_mut(cx).column_widths;
            if saved.is_empty() {
                widths.remove(list);
            } else {
                widths.insert(list.to_owned(), saved);
            }
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use gpui::px;

    use super::{
        Column, ColumnSort, ListOrder, SharedString, apply_widths, move_item, sort_manual, update_order_key, width_map,
    };

    fn instance_columns() -> Vec<Column> {
        vec![
            Column::new("grip", "").width(26.).resizable(false),
            Column::new("controls", "").width(190.).resizable(false),
            Column::new("name", "Name").width(192.),
            Column::new("version", "Version").width(116.),
            Column::new("platform", "Modloader").width(124.),
            Column::new("remove", "").width(44.).resizable(false),
        ]
    }

    #[test]
    fn saved_widths_restore_by_key_and_leave_the_rest_at_their_defaults() {
        let mut columns = instance_columns();
        let saved = BTreeMap::from([
            ("name".into(), 300.),
            ("platform".into(), 150.5),
            ("grip".into(), 99.),
            ("controls".into(), 99.),
            ("gone".into(), 500.),
        ]);
        apply_widths(&mut columns, Some(&saved));
        let widths: Vec<_> = columns.iter().map(|column| column.width.as_f32()).collect();
        assert_eq!(widths, [26., 190., 300., 116., 150.5, 44.]);

        let mut columns = instance_columns();
        apply_widths(&mut columns, None);
        let widths: Vec<_> = columns.iter().map(|column| column.width.as_f32()).collect();
        assert_eq!(widths, [26., 190., 192., 116., 124., 44.]);
    }

    #[test]
    fn unusable_saved_widths_fall_back_or_clamp_like_a_dragged_resize() {
        let mut columns = instance_columns();
        let saved = BTreeMap::from([
            ("name".into(), f32::NAN),
            ("version".into(), f32::INFINITY),
            ("platform".into(), 1.),
        ]);
        apply_widths(&mut columns, Some(&saved));
        let widths: Vec<_> = columns.iter().map(|column| column.width.as_f32()).collect();
        // Below the column's minimum, a dragged resize stops at that minimum too.
        assert_eq!(widths, [26., 190., 192., 116., 20., 44.]);
    }

    #[test]
    fn only_resizable_columns_are_worth_saving() {
        let columns = instance_columns();
        let saved = width_map(&columns, &[px(26.), px(190.), px(300.), px(90.5), px(150.), px(44.)]);
        assert_eq!(
            saved,
            BTreeMap::from([
                ("name".into(), 300.),
                ("platform".into(), 150.),
                ("version".into(), 90.5)
            ])
        );
    }

    #[test]
    fn drag_reaches_both_ends_preserving_the_other_positions() {
        let mut items = ["A", "B", "C", "D"];
        assert!(move_item(&mut items, "A", "D", |item| item));
        assert_eq!(items, ["B", "C", "D", "A"]);
        assert!(move_item(&mut items, "D", "B", |item| item));
        assert_eq!(items, ["D", "B", "C", "A"]);
        assert!(!move_item(&mut items, "C", "C", |item| item));
        assert!(!move_item(&mut items, "A", "deleted", |item| item));
        assert!(!move_item(&mut items, "gone", "D", |item| item));
        assert_eq!(items, ["D", "B", "C", "A"]);
    }

    #[test]
    fn refreshed_headers_follow_the_sorted_key_when_the_grip_disappears() {
        let mut order = ListOrder::default();
        let name = Column::new("name", "Name").sortable();
        let version = Column::new("version", "Version").sortable();
        order.sort_by(&name, ColumnSort::Ascending);
        let columns = [name, version];
        assert_eq!(order.column(&columns[0]).sort, Some(ColumnSort::Ascending));
        assert_eq!(order.column(&columns[1]).sort, Some(ColumnSort::Default));
        order.clear();
        assert_eq!(order.column(&columns[0]).sort, Some(ColumnSort::Default));
    }

    #[test]
    fn sort_is_temporary_until_saved_and_uses_stable_natural_order() {
        let mut items = [("Z", "1.10"), ("B", "1.2"), ("A", "1.2")];
        let mut order = ListOrder::default();
        let name = |item: &(&'static str, &'static str)| SharedString::from(item.0);
        let key = |item: &(&'static str, &'static str), column: &str| {
            if column == "version" {
                SharedString::from(item.1)
            } else {
                name(item)
            }
        };
        let version = Column::new("version", "Version");
        order.sort_by(&version, ColumnSort::Ascending);
        order.refresh(&items, key);
        assert_eq!(order.names(&items, name), ["B", "A", "Z"]);
        order.clear();
        assert_eq!(order.names(&items, name), ["Z", "B", "A"]);
        order.sort_by(&Column::new("name", "Name"), ColumnSort::Descending);
        order.refresh(&items, key);
        assert_eq!(order.names(&items, name), ["Z", "B", "A"]);
        items[1].1 = "1.12";
        order.sort_by(&version, ColumnSort::Ascending);
        order.refresh(&items, key);
        let saved = order.names(&items, name);
        order.clear();
        sort_manual(&mut items, &saved, |item| item.0, |_| ());
        assert_eq!(order.names(&items, name), ["A", "Z", "B"]);
        order.sort_by(&version, ColumnSort::Default);
        order.refresh(&items, key);
        assert!(order.manual());
        assert_eq!(order.names(&items, name), saved);
    }

    #[test]
    fn partial_loads_keep_saved_positions_and_unlisted_items_keep_their_fallback() {
        let saved = ["C".into(), "A".into(), "B".into()];
        let mut items = vec!["X", "A", "D", "C"];
        sort_manual(&mut items, &saved, |item| item, |item| *item);
        assert_eq!(items, ["C", "A", "D", "X"]);
        items.push("B");
        sort_manual(&mut items, &saved, |item| item, |_| ());
        assert_eq!(items, ["C", "A", "B", "D", "X"]);
    }

    #[test]
    fn rename_follows_the_raw_name_and_deletion_frees_that_position() {
        let mut order = vec!["A".into(), "$p $v".into(), "B".into(), "New".into()];
        update_order_key(&mut order, "$p $v", Some("New".into()));
        update_order_key(&mut order, "B", Some("B".into()));
        assert_eq!(order, ["A", "New", "B"]);
        update_order_key(&mut order, "New", None);
        assert_eq!(order, ["A", "B"]);
    }
}
