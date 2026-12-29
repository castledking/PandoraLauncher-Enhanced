use bridge::{handle::BackendHandle, instance::InstanceID, message::MessageToBackend};
use gpui::{prelude::*, *};
use gpui_component::{ActiveTheme, Icon, tooltip::Tooltip};

use crate::{
    entity::instance::InstanceEntry, icon::PandoraIcon, interface_config::ViewMode, modals,
    pages::servers_page::platform_icon, png_render_cache,
};

/// Marks installations that belong to the game's own launcher.
pub(crate) fn managed_installation(index: usize, cx: &App) -> impl IntoElement {
    div()
        .id(("managed-installation", index))
        .flex_shrink_0()
        .flex()
        .items_center()
        .text_color(cx.theme().muted_foreground)
        .child(Icon::new(PandoraIcon::Lock).size_3())
        .tooltip(|window, cx| Tooltip::new(t::instance::launcher_managed()).build(window, cx))
}

pub(crate) fn select_icon(id: InstanceID, backend_handle: &BackendHandle, window: &mut Window, cx: &mut App) {
    let backend_handle = backend_handle.clone();
    modals::select_icon::open_select_icon(
        Box::new(move |icon, _| {
            backend_handle.send(MessageToBackend::SetInstanceIcon { id, icon: Some(icon) });
        }),
        window,
        cx,
    );
}

pub(crate) fn editable_icon(
    item: &InstanceEntry,
    backend_handle: &BackendHandle,
    view: ViewMode,
    cx: &mut App,
) -> AnyElement {
    let id = item.id;
    let backend_handle = backend_handle.clone();
    let radius = cx.theme().radius;
    let size = icon_size(view, cx);
    let has_own = item.icon.is_some() || item.configuration.instance_fallback_icon.is_some();
    let icon = match &item.configuration.server {
        Some(server) if !has_own => {
            let primary = cx.theme().primary;
            div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .when(view == ViewMode::Cards, |this| {
                    this.rounded(radius).bg(primary.opacity(0.12)).text_color(primary)
                })
                .child(Icon::new(platform_icon(server.platform)).size(if view == ViewMode::Cards {
                    px(24.)
                } else {
                    size
                }))
                .into_any_element()
        },
        _ => instance_icon(item, size, cx),
    };

    icon_button(id.index, size, icon, cx, move |window, cx| select_icon(id, &backend_handle, window, cx))
}

/// The icon someone gave an instance or that it came with, or else the one they all have.
pub(crate) fn instance_icon(item: &InstanceEntry, size: Pixels, cx: &mut App) -> AnyElement {
    if let Some(icon) = item.icon.clone() {
        let transform = png_render_cache::ImageTransformation::Resize { width: 64, height: 64 };
        return png_render_cache::render_with_transform(icon, transform, cx)
            .rounded(cx.theme().radius)
            .size(size)
            .into_any_element();
    }
    match item.configuration.instance_fallback_icon {
        Some(path) => Icon::default().path(path.as_str()),
        None => Icon::new(PandoraIcon::Box),
    }
    .size(size)
    .into_any_element()
}

/// Supply the grid with the card's real minimum width so large fonts get fewer columns.
pub(crate) fn card_size(cx: &App) -> Size<AvailableSpace> {
    let width = (cx.theme().font_size * 16.).max(px(256.));
    Size::new(AvailableSpace::Definite(width), AvailableSpace::MinContent)
}

pub(crate) fn icon_size(view: ViewMode, cx: &App) -> Pixels {
    match view {
        ViewMode::Cards => px(64.),
        ViewMode::List => (cx.theme().font_size * 1.5).max(px(24.)),
        ViewMode::Compact => (cx.theme().font_size * 1.125).max(px(18.)),
    }
}

pub(crate) fn icon_button(
    index: usize,
    size: Pixels,
    icon: AnyElement,
    cx: &App,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    const GROUP: &str = "editable-instance-icon";
    let radius = cx.theme().radius;
    let hint_size = (size * 0.7).min(px(24.));
    div()
        .id(("select-instance-icon", index))
        .group(GROUP)
        .relative()
        .size(size)
        .flex_shrink_0()
        .cursor_pointer()
        .tooltip(|window, cx| Tooltip::new(t::instance::select_icon()).build(window, cx))
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            on_click(window, cx);
        })
        .child(icon)
        .child(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .rounded(radius)
                .bg(black().opacity(0.65))
                .invisible()
                .group_hover(GROUP, |style| style.visible())
                .child(Icon::new(PandoraIcon::Image).text_color(white()).size(hint_size)),
        )
        .into_any_element()
}

pub(crate) fn editable_name(item: &InstanceEntry, backend_handle: &BackendHandle) -> AnyElement {
    let id = item.id;
    let backend_handle = backend_handle.clone();
    // Edit the template itself, so renaming a server keeps its $p and $v placeholders.
    let name = item.name.clone();
    name_button(("rename-instance", id.index), item.display_name(), move |window, cx| {
        modals::rename_instance::open_rename_instance(id, name.clone(), backend_handle.clone(), window, cx);
    })
}

/// A name that opens a dialog to change it.
pub(crate) fn name_button(
    id: impl Into<ElementId>,
    label: SharedString,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    div()
        .id(id)
        .min_w_0()
        .truncate()
        .cursor_pointer()
        .hover(|style| style.underline())
        .tooltip(|window, cx| Tooltip::new(t::common::rename()).build(window, cx))
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            on_click(window, cx);
        })
        .child(label)
        .into_any_element()
}
