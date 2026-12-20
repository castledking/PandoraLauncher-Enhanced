use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme, Icon, Sizable,
    button::{Button, ButtonVariants},
    h_flex,
    table::{Column, ColumnSort, TableDelegate, TableEvent, TableState},
    tooltip::Tooltip,
};

use crate::{component::reorderable::SimpleDragPreview, icon::PandoraIcon};

#[derive(Clone)]
struct RowDrag {
    table: EntityId,
    index: usize,
    name: SharedString,
}

pub(crate) fn drag_handle(table: EntityId, index: usize, name: SharedString, cx: &App) -> AnyElement {
    h_flex()
        .id(("drag-row", index))
        .size_full()
        .justify_center()
        .text_color(cx.theme().muted_foreground)
        .hover(|style| style.text_color(cx.theme().foreground))
        .cursor_grab()
        .tooltip(|window, cx| Tooltip::new(t::instance::order::drag()).build(window, cx))
        .child(Icon::new(PandoraIcon::GripVertical).size_4())
        .on_drag(RowDrag { table, index, name }, |drag, _, _, cx| {
            cx.new(|_| SimpleDragPreview {
                name: drag.name.clone(),
            })
        })
        .into_any_element()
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

/// Refreshing the table to clear the sort indicator rebuilds the columns from the delegate.
pub(crate) fn remember_widths<T: TableDelegate + 'static>(
    cx: &mut Context<TableState<T>>,
    columns: fn(&mut T) -> &mut [Column],
) {
    cx.subscribe(&cx.entity(), move |table, _, event: &TableEvent, _| {
        if let TableEvent::ColumnWidthsChanged(widths) = event {
            for (column, width) in columns(table.delegate_mut()).iter_mut().zip(widths) {
                column.width = *width;
            }
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::{Column, ColumnSort, ListOrder, SharedString, move_item, sort_manual, update_order_key};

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
