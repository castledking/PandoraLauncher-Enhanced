//! A picture beside the skin, to paint from.

use std::path::PathBuf;

use gpui::{prelude::*, *};
use gpui_component::{ActiveTheme, Sizable, WindowExt, button::Button, h_flex, notification::Notification, v_flex};
use t::skins::editor;

use super::{Drag, Hover, Panel, SkinEditorPage, scrolled};
use crate::{
    icon::PandoraIcon,
    skin_editor::{self, Reference, Tool, color::Rgba},
};

const ZOOM: std::ops::RangeInclusive<f32> = 1.0..=40.0;

/// How the picture is moved within its panel. At a zoom of 1 all of it fits.
#[derive(Clone, Copy)]
pub struct ReferenceView {
    zoom: f32,
    pub(super) pan: Point<Pixels>,
}

impl Default for ReferenceView {
    fn default() -> Self {
        Self {
            zoom: 1.0,
            pan: Default::default(),
        }
    }
}

impl ReferenceView {
    fn place(&self, bounds: Bounds<Pixels>, (width, height): (u32, u32)) -> Bounds<Pixels> {
        let (width, height) = (width.max(1) as f32, height.max(1) as f32);
        let fitting = (bounds.size.width.as_f32() / width).min(bounds.size.height.as_f32() / height);
        let size = size(px(width * fitting * self.zoom), px(height * fitting * self.zoom));
        let middle = bounds.center() + self.pan;
        Bounds::new(point(middle.x - size.width / 2.0, middle.y - size.height / 2.0), size)
    }
}

impl SkinEditorPage {
    fn show_reference(&mut self, reference: Reference, cx: &mut Context<Self>) {
        skin_editor::set_reference(Some(reference), cx);
        self.reference = Default::default();
        self.change_prefs(cx, |prefs| prefs.show_reference = true);
    }

    fn load_reference(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let decoded = cx
            .background_executor()
            .spawn(async move { std::fs::read(path).ok().and_then(|bytes| Reference::decode(&bytes)) });
        cx.spawn_in(window, async move |page, cx| {
            let reference = decoded.await;
            _ = page.update_in(cx, |page, window, cx| match reference {
                Some(reference) => page.show_reference(reference, cx),
                None => window.push_notification(Notification::error(editor::reference::not_an_image()), cx),
            });
        })
        .detach();
    }

    fn open_reference(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(editor::reference::open().into()),
        });
        cx.spawn_in(window, async move |page, cx| {
            if let Ok(Ok(Some(paths))) = picked.await
                && let Some(path) = paths.into_iter().next()
            {
                _ = page.update_in(cx, |page, window, cx| page.load_reference(path, window, cx));
            }
        })
        .detach();
    }

    /// Takes a picture that was copied in another app.
    pub(super) fn paste_reference(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let entries = cx.read_from_clipboard().map(|item| item.entries().to_vec()).unwrap_or_default();
        for entry in entries {
            match entry {
                ClipboardEntry::Image(image) => {
                    if let Some(reference) = Reference::decode(&image.bytes) {
                        self.show_reference(reference, cx);
                        return;
                    }
                },
                ClipboardEntry::ExternalPaths(paths) => {
                    if let Some(path) = paths.paths().first() {
                        self.load_reference(path.clone(), window, cx);
                        return;
                    }
                },
                ClipboardEntry::String(_) => {},
            }
        }
        window.push_notification(Notification::info(editor::reference::nothing_copied()), cx);
    }

    pub(super) fn reference_color_at(&self, position: Point<Pixels>, cx: &mut App) -> Option<Rgba> {
        let bounds = self.reference_bounds.get();
        let pixels = skin_editor::reference(cx)?.pixels;
        let area = self.reference.place(bounds, pixels.dimensions());
        if !bounds.contains(&position) || !area.contains(&position) {
            return None;
        }
        let at = position - area.origin;
        let x = at.x.as_f32() / area.size.width.as_f32() * pixels.width() as f32;
        let y = at.y.as_f32() / area.size.height.as_f32() * pixels.height() as f32;
        pixels.get_pixel_checked(x as u32, y as u32).map(|pixel| pixel.0)
    }

    pub(super) fn pick_from_reference(&mut self, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(color) = self.reference_color_at(position, cx)
            && color[3] > 0
        {
            self.take_color(color, window, cx);
        }
    }

    fn reference_mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
        cx.notify();
        if self.prefs.tool == Tool::Camera || self.is_panning(event) {
            self.start_panning(Panel::Reference, event, None);
            return;
        }
        self.pick_from_reference(event.position, window, cx);
        self.drag = Some(Drag::PickReference);
    }

    fn zoom_reference(&mut self, event: &ScrollWheelEvent, cx: &mut Context<Self>) {
        let up = scrolled(event);
        if up == 0.0 {
            return;
        }
        let zoom = self.reference.zoom;
        let next = (zoom * if up > 0.0 { 1.2 } else { 1.0 / 1.2 }).clamp(*ZOOM.start(), *ZOOM.end());
        let from_middle = event.position - self.reference_bounds.get().center();
        self.reference.pan = from_middle - (from_middle - self.reference.pan) * (next / zoom);
        if next == *ZOOM.start() {
            self.reference.pan = Default::default();
        }
        self.reference.zoom = next;
        cx.notify();
    }

    pub(super) fn render_reference(&self, cx: &mut Context<Self>) -> AnyElement {
        let accent = cx.theme().accent;
        let panel = div()
            .id("skin-reference")
            .relative()
            .size_full()
            .overflow_hidden()
            .drag_over(move |style, _: &ExternalPaths, _, _| style.bg(accent))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                if let Some(path) = paths.paths().first() {
                    this.load_reference(path.clone(), window, cx);
                }
            }));

        let Some(reference) = skin_editor::reference(cx) else {
            return panel
                .child(
                    v_flex()
                        .size_full()
                        .p_4()
                        .gap_3()
                        .items_center()
                        .justify_center()
                        .text_sm()
                        .text_center()
                        .child(editor::reference::empty())
                        .child(
                            h_flex()
                                .gap_2()
                                .child(
                                    Button::new("open-reference")
                                        .label(editor::reference::open())
                                        .icon(PandoraIcon::FolderOpen)
                                        .small()
                                        .on_click(Self::on_click(cx, Self::open_reference)),
                                )
                                .child(
                                    Button::new("paste-reference")
                                        .label(editor::reference::paste())
                                        .icon(PandoraIcon::ClipboardPaste)
                                        .small()
                                        .on_click(Self::on_click(cx, Self::paste_reference)),
                                ),
                        ),
                )
                .into_any_element();
        };

        let (view, bounds) = (self.reference, self.reference_bounds.clone());
        let dimensions = reference.pixels.dimensions();
        let panning = self.space_held || self.prefs.tool == Tool::Camera || matches!(self.drag, Some(Drag::Pan { .. }));
        panel
            .cursor(if panning {
                CursorStyle::OpenHand
            } else {
                CursorStyle::Crosshair
            })
            .child(
                canvas(
                    move |area, _, _| bounds.set(area),
                    move |area, _, window, _| {
                        let image = view.place(area, dimensions);
                        _ = window.paint_image(image, image, Default::default(), reference.image.clone(), 0, false);
                    },
                )
                .absolute()
                .inset_0()
                .size_full(),
            )
            .on_mouse_down(MouseButton::Left, cx.listener(Self::reference_mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::reference_mouse_down))
            .on_mouse_down(MouseButton::Middle, cx.listener(Self::reference_mouse_down))
            .on_scroll_wheel(cx.listener(|this, event: &ScrollWheelEvent, _, cx| this.zoom_reference(event, cx)))
            .child(
                h_flex()
                    .id("reference-actions")
                    .absolute()
                    .top_2()
                    .right_2()
                    .gap_1()
                    .block_mouse_except_scroll()
                    .cursor_default()
                    .child(
                        Button::new("open-reference")
                            .icon(PandoraIcon::FolderOpen)
                            .small()
                            .tooltip(editor::reference::open())
                            .on_click(Self::on_click(cx, Self::open_reference)),
                    )
                    .child(
                        Button::new("remove-reference")
                            .icon(PandoraIcon::Trash2)
                            .small()
                            .tooltip(editor::reference::remove())
                            .on_click(Self::on_click(cx, |this, _, cx| {
                                if matches!(this.hover, Some(Hover::Reference(_))) {
                                    this.hover = None;
                                }
                                skin_editor::set_reference(None, cx);
                            })),
                    ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::ReferenceView;
    use gpui::{Bounds, point, px, size};

    #[test]
    fn the_whole_picture_fits_in_the_middle() {
        let panel = Bounds::new(point(px(10.0), px(20.0)), size(px(200.0), px(100.0)));
        let placed = ReferenceView::default().place(panel, (400, 400));
        assert_eq!(placed.size, size(px(100.0), px(100.0)));
        assert_eq!(placed.center(), panel.center());

        let closer = ReferenceView {
            zoom: 3.0,
            pan: point(px(5.0), px(-5.0)),
        };
        let placed = closer.place(panel, (100, 50));
        assert_eq!(placed.size, size(px(600.0), px(300.0)));
        assert_eq!(placed.center(), panel.center() + closer.pan);
    }
}
