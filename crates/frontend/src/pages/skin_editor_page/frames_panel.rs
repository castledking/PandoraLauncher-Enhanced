//! The frames of a cape and of its overlay, under the drawing, and wearing them on the player.

use std::{sync::Arc, time::Instant};

use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme, Disableable, Sizable,
    button::{Button, ButtonVariants},
    h_flex,
    input::Input,
    menu::{DropdownMenu, PopupMenuItem},
    v_flex,
};
use image::RgbaImage;
use rustc_hash::FxHashMap;
use t::capes::editor::frames;

use super::{SkinEditorPage, panels::lit};
use crate::{
    cape::{CapeTextures, DEFAULT_DURATION, VIEW_SIZE, frame_at, small_view},
    icon::PandoraIcon,
    skin_editor::{
        document::{Document, Layer},
        frames::{CAPE, OVERLAY},
        layout::Kind,
        shortcuts::Action,
    },
};

/// How large a frame is in the strip.
const FRAME_HEIGHT: f32 = 56.0;
const FRAME_WIDTH: f32 = FRAME_HEIGHT * VIEW_SIZE.0 as f32 / VIEW_SIZE.1 as f32;

/// Every frame as it looks now, drawn again only once something about it changed.
#[derive(Default)]
pub struct FrameViews {
    /// By the frame's ID, which no two have, whichever sheet they're on.
    views: FxHashMap<u32, FrameView>,
}

struct FrameView {
    layers: Vec<Layer>,
    picture: Arc<RgbaImage>,
    is_empty: bool,
    /// Small ones of the cape and of its wings, once they've been needed.
    small: [Option<Arc<RenderImage>>; 2],
}

impl FrameViews {
    pub fn new(cx: &mut App) -> Entity<Self> {
        let entity = cx.new(|_| Self::default());
        cx.observe_release(&entity, |this, cx| {
            for small in this.views.drain().flat_map(|(_, view)| view.into_small()) {
                cx.drop_image(small, None);
            }
        })
        .detach();
        entity
    }

    /// Returns what isn't shown anymore.
    fn update(&mut self, document: &Document) -> Vec<Arc<RenderImage>> {
        let mut old = std::mem::take(&mut self.views);
        let mut gone = Vec::new();
        for frame in [CAPE, OVERLAY].into_iter().flat_map(|sheet| document.frames_of(sheet)) {
            let view = match old.remove(&frame.id) {
                Some(view) if view.layers == frame.layers() => view,
                changed => {
                    gone.extend(changed.into_iter().flat_map(FrameView::into_small));
                    let picture = frame.flattened();
                    FrameView {
                        layers: frame.layers().to_vec(),
                        is_empty: picture.is_empty(),
                        picture: Arc::new(picture.to_image()),
                        small: [None, None],
                    }
                },
            };
            self.views.insert(frame.id, view);
        }
        gone.extend(old.into_values().flat_map(FrameView::into_small));
        gone
    }

    fn picture(&self, document: &Document, sheet: usize, frame: usize) -> Option<Arc<RgbaImage>> {
        let frame = document.frames_of(sheet).get(frame)?;
        self.views.get(&frame.id).map(|view| view.picture.clone())
    }

    fn is_sheet_empty(&self, document: &Document, sheet: usize) -> bool {
        let mut frames = document.frames_of(sheet).iter();
        frames.all(|frame| self.views.get(&frame.id).is_none_or(|view| view.is_empty))
    }

    fn small(&mut self, frame: u32, wings: bool) -> Option<Arc<RenderImage>> {
        let view = self.views.get_mut(&frame)?;
        let small = &mut view.small[wings as usize];
        Some(small.get_or_insert_with(|| to_render(small_view(&view.picture, wings))).clone())
    }
}

impl FrameView {
    fn into_small(self) -> impl Iterator<Item = Arc<RenderImage>> {
        self.small.into_iter().flatten()
    }
}

pub fn to_render(mut picture: RgbaImage) -> Arc<RenderImage> {
    for pixel in picture.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Arc::new(RenderImage::new([image::Frame::new(picture)]))
}

/// A frame on its way to another place.
struct DraggedFrame {
    index: usize,
    view: Option<Arc<RenderImage>>,
}

struct FramePreview(Option<Arc<RenderImage>>);

impl Render for FramePreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let border = cx.theme().list_active_border;
        div()
            .w(px(FRAME_WIDTH))
            .h(px(FRAME_HEIGHT))
            .opacity(0.8)
            .border_1()
            .border_color(border)
            .children(self.0.clone().map(|view| img(view).size_full()))
    }
}

impl SkinEditorPage {
    /// Brings the frames up to date with the drawing.
    pub(super) fn refresh_frames(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let session = self.session.clone();
        self.paint_overlay = self.document(cx).sheet() == OVERLAY;
        self.frame_views.update(cx, |views, cx| {
            for gone in views.update(&session.read(cx).document) {
                cx.drop_image(gone, None);
            }
        });
        self.show_duration(window, cx);
    }

    /// What the player wears now: the frames being drawn, those that are next while they're
    /// playing, or how it was while comparing.
    pub(super) fn wear_cape(&mut self, cx: &mut Context<Self>) {
        let views = self.frame_views.read(cx);
        let document = self.document(cx);
        let mut until_next = None;
        let mut frame = |sheet: usize| match self.playing {
            Some(since) => {
                let durations: Vec<_> = document.frames_of(sheet).iter().map(|frame| frame.duration).collect();
                let (frame, left) = frame_at(&durations, since.elapsed());
                until_next = until_next.into_iter().chain(left).min();
                frame
            },
            None => document.current_frame_of(sheet),
        };
        let (cape, overlay) = (frame(CAPE), frame(OVERLAY));
        let Some(mut cape) = views.picture(document, CAPE, cape) else {
            return;
        };
        // While it's being drawn on it's there with nothing on it as well, for the grid to show
        let has_overlay = document.sheet() == OVERLAY || !views.is_sheet_empty(document, OVERLAY);
        let mut overlay = views.picture(document, OVERLAY, overlay).filter(|_| has_overlay);
        if let Some(before) = &self.shown.before {
            match document.sheet() {
                OVERLAY => overlay = Some(before.clone()),
                _ => cape = before.clone(),
            }
        }
        let worn = Some(CapeTextures {
            cape,
            overlay,
            see_through: true,
        });
        self.model.update(cx, |model, cx| {
            if model.drawn_cape != worn {
                model.drawn_cape = worn;
                cx.notify();
            }
        });
        self.next_frame = until_next.map(|until_next| {
            cx.spawn(async move |page, cx| {
                cx.background_executor().timer(until_next).await;
                _ = page.update(cx, |_, cx| cx.notify());
            })
        });
    }

    pub(super) fn is_animated(&self, cx: &App) -> bool {
        let document = self.document(cx);
        [CAPE, OVERLAY].into_iter().any(|sheet| document.frames_of(sheet).len() > 1)
    }

    pub(super) fn toggle_playing(&mut self, cx: &mut Context<Self>) {
        if self.playing.is_some() {
            self.stop_playing(cx);
        } else if self.is_animated(cx) {
            self.playing = Some(Instant::now());
            self.hover = None;
        }
        cx.notify();
    }

    pub(super) fn stop_playing(&mut self, cx: &mut Context<Self>) {
        self.playing = None;
        self.next_frame = None;
        cx.notify();
    }

    /// Goes to the frame before or after this one, from the last on to the first.
    pub(super) fn step_frame(&mut self, forwards: bool, cx: &mut Context<Self>) {
        let (count, current) = (self.document(cx).frames().len().max(1), self.document(cx).current_frame());
        let next = if forwards { current + 1 } else { current + count - 1 };
        self.go_to_frame(next % count, cx);
    }

    fn go_to_frame(&mut self, frame: usize, cx: &mut Context<Self>) {
        self.act(cx, |document| document.select_frame(frame));
        self.stop_playing(cx);
        self.frames_scroll.scroll_to_item(frame);
    }

    pub(super) fn duplicate_frame(&mut self, cx: &mut Context<Self>) {
        self.change_frames(cx, Document::duplicate_frame);
    }

    /// Makes a change to the frames themselves, and keeps the one being drawn in sight.
    fn change_frames(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Document)) {
        self.act(cx, change);
        self.stop_playing(cx);
        self.frames_scroll.scroll_to_item(self.document(cx).current_frame());
    }

    /// Writes how long the frame takes where that's set, unless that's being typed in.
    fn show_duration(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let duration = self.document(cx).frame().duration.to_string();
        self.duration_input.update(cx, |input, cx| {
            if *input.value() != *duration && !input.focus_handle(cx).is_focused(window) {
                input.set_value(duration, window, cx);
            }
        });
    }

    pub(super) fn apply_duration(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.duration_input.read(cx).value().trim().parse::<u32>().ok();
        if let Some(duration) = typed.filter(|duration| *duration != self.document(cx).frame().duration) {
            self.act(cx, |document| document.set_duration(duration, false));
        }
        let duration = self.document(cx).frame().duration.to_string();
        self.duration_input.update(cx, |input, cx| input.set_value(duration, window, cx));
    }

    /// What shows through faintly where nothing's drawn: the cape under its overlay, or the frame
    /// before this one.
    pub(super) fn under_texture(&self, cx: &App) -> Option<Arc<RgbaImage>> {
        let (document, views) = (self.document(cx), self.frame_views.read(cx));
        if self.kind == Kind::Skin || self.comparing {
            return None;
        }
        if document.sheet() == OVERLAY {
            return views.picture(document, CAPE, document.current_frame_of(CAPE));
        }
        let before = document.current_frame().checked_sub(1).filter(|_| self.prefs.show_previous_frame)?;
        views.picture(document, CAPE, before)
    }

    pub(super) fn render_frames(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let document = self.document(cx);
        let (current, count) = (document.current_frame(), document.frames().len());
        let room = document.room_for_frames();
        let ids: Vec<_> = document.frames().iter().map(|frame| frame.id).collect();
        let counts = [CAPE, OVERLAY].map(|sheet| document.frames_of(sheet).len());
        let playing = self.playing.is_some();
        let animated = self.is_animated(cx);
        let wings = self.model.read(cx).wings;
        let shortcuts = self.prefs.shortcuts.clone();
        let page = cx.entity().downgrade();
        let views: Vec<_> = self
            .frame_views
            .update(cx, |views, _| ids.iter().map(|id| views.small(*id, wings)).collect());

        let theme = cx.theme();
        let (border, accent, muted, background) =
            (theme.border, theme.list_active_border, theme.muted_foreground, theme.muted);
        let action = |id: &'static str, icon: PandoraIcon, tooltip: String, enabled: bool| {
            Button::new(id).icon(icon).ghost().small().tooltip(tooltip).disabled(!enabled)
        };
        let sheet = |sheet: usize, id: &'static str, name: &'static str| {
            let count = counts[sheet];
            let label = if count > 1 {
                format!("{name} ({count})")
            } else {
                name.to_owned()
            };
            lit(Button::new(id).label(label).small(), self.paint_overlay == (sheet == OVERLAY), cx)
                .tooltip(shortcuts.hint(frames::other_sheet(), Action::OtherLayer))
                .on_click(Self::on_click(cx, move |this, _, cx| this.paint_on(sheet == OVERLAY, cx)))
        };

        let bar = h_flex()
            .w_full()
            .gap_x_3()
            .gap_y_1()
            .flex_wrap()
            .child(h_flex().gap_1().child(sheet(CAPE, "cape-frames", frames::cape())).child(sheet(
                OVERLAY,
                "overlay-frames",
                frames::overlay(),
            )))
            .child(
                h_flex()
                    .child(
                        action(
                            "play-frames",
                            PandoraIcon::pause_play(playing),
                            shortcuts.hint(if playing { frames::pause() } else { frames::play() }, Action::PlayFrames),
                            animated,
                        )
                        .on_click(Self::on_click(cx, |this, _, cx| this.toggle_playing(cx))),
                    )
                    .child(
                        action(
                            "previous-frame",
                            PandoraIcon::ChevronLeft,
                            shortcuts.hint(frames::previous(), Action::PreviousFrame),
                            count > 1,
                        )
                        .on_click(Self::on_click(cx, |this, _, cx| this.step_frame(false, cx))),
                    )
                    .child(
                        div()
                            .min_w(px(48.0))
                            .text_center()
                            .text_color(muted)
                            .child(format!("{} / {count}", current + 1)),
                    )
                    .child(
                        action(
                            "next-frame",
                            PandoraIcon::ChevronRight,
                            shortcuts.hint(frames::next(), Action::NextFrame),
                            count > 1,
                        )
                        .on_click(Self::on_click(cx, |this, _, cx| this.step_frame(true, cx))),
                    ),
            )
            .child(
                h_flex()
                    .child(
                        action("add-frame", PandoraIcon::Plus, frames::add().into(), room > 0)
                            .on_click(Self::on_click(cx, |this, _, cx| this.change_frames(cx, Document::add_frame))),
                    )
                    .child(
                        action(
                            "copy-frame",
                            PandoraIcon::Copy,
                            shortcuts.hint(frames::duplicate(), Action::DuplicateFrame),
                            room > 0,
                        )
                        .on_click(Self::on_click(cx, |this, _, cx| this.duplicate_frame(cx))),
                    )
                    .child(
                        action("delete-frame", PandoraIcon::Trash2, frames::delete().into(), count > 1)
                            .on_click(Self::on_click(cx, |this, _, cx| this.change_frames(cx, Document::delete_frame))),
                    ),
            )
            .when(count > 1, |this| {
                this.child(
                    h_flex()
                        .gap_1p5()
                        .child(div().text_color(muted).child(frames::duration()))
                        .child(div().w(px(64.0)).child(Input::new(&self.duration_input).small()))
                        .child(div().text_color(muted).child(frames::milliseconds())),
                )
            })
            .when(count > 1 && !self.paint_overlay, |this| {
                let shown = self.prefs.show_previous_frame;
                this.child(
                    lit(Button::new("previous-under").icon(PandoraIcon::GalleryVerticalEnd).small(), shown, cx)
                        .tooltip(frames::show_previous())
                        .on_click(Self::on_click(cx, |this, _, cx| {
                            this.change_prefs(cx, |prefs| prefs.show_previous_frame ^= true)
                        })),
                )
            })
            .child(div().flex_1())
            .child(
                Button::new("import-frames")
                    .icon(PandoraIcon::Film)
                    .label(frames::import())
                    .small()
                    .tooltip(frames::import_hint())
                    .on_click(Self::on_click(cx, Self::choose_import)),
            )
            .child(
                Button::new("more-frames")
                    .icon(PandoraIcon::Ellipsis)
                    .small()
                    .tooltip(t::skins::editor::more())
                    .dropdown_menu(move |menu, _, _| {
                        let item = |name: &'static str, enabled: bool, change: fn(&mut Document)| {
                            let page = page.clone();
                            PopupMenuItem::new(name).disabled(!enabled).on_click(move |_, _, cx| {
                                _ = page.update(cx, |page, cx| page.change_frames(cx, change));
                            })
                        };
                        let rate = |name: &'static str, duration: u32| {
                            let page = page.clone();
                            PopupMenuItem::new(name).disabled(count < 2).on_click(move |_, _, cx| {
                                _ = page.update(cx, |page, cx| {
                                    page.act(cx, |document| document.set_duration(duration, true));
                                });
                            })
                        };
                        menu.item(item(frames::same_duration(), count > 1, |document| {
                            document.set_duration(document.frame().duration, true)
                        }))
                        .item(rate(frames::ten_a_second(), DEFAULT_DURATION))
                        .item(rate(frames::twenty_a_second(), 50))
                        .separator()
                        .item(item(frames::reverse(), count > 1, Document::reverse_frames))
                        .item(item(
                            frames::copy_layer(),
                            count > 1,
                            Document::copy_layer_to_frames,
                        ))
                    }),
            );

        let strip = views.into_iter().enumerate().map(|(index, view)| {
            let is_current = index == current;
            let dragged = view.clone();
            v_flex()
                .id(("frame", index))
                .flex_shrink_0()
                .items_center()
                .gap_0p5()
                .cursor_pointer()
                .child(
                    div()
                        .w(px(FRAME_WIDTH + 4.0))
                        .h(px(FRAME_HEIGHT + 4.0))
                        .p(px(1.0))
                        .border_1()
                        .rounded_sm()
                        .bg(background)
                        .border_color(if is_current { accent } else { border })
                        .children(view.map(|view| img(view).size_full())),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(if is_current { accent } else { muted })
                        .child(format!("{}", index + 1)),
                )
                .on_click(Self::on_click(cx, move |this, _, cx| this.go_to_frame(index, cx)))
                .on_drag(DraggedFrame { index, view: dragged }, |dragged, _, _, cx| {
                    cx.new(|_| FramePreview(dragged.view.clone()))
                })
                .drag_over::<DraggedFrame>(move |style, _, _, _| style.bg(accent.opacity(0.3)))
                .on_drop(cx.listener(move |this, dragged: &DraggedFrame, _, cx| {
                    let from = dragged.index;
                    this.change_frames(cx, |document| document.move_frame(from, index));
                }))
        });

        v_flex()
            .w_full()
            .flex_shrink_0()
            .px_3()
            .py_2()
            .gap_2()
            .text_sm()
            .border_t_1()
            .border_color(border)
            .child(bar)
            .child(
                h_flex()
                    .id("frames")
                    .w_full()
                    .gap_1()
                    .overflow_x_scroll()
                    .track_scroll(&self.frames_scroll)
                    .children(strip),
            )
    }
}
