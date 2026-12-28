//! Turning a GIF or another picture into the frames of a cape.

use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme, Disableable, Sizable, StyledExt, WindowExt,
    button::{Button, ButtonVariants},
    checkbox::Checkbox,
    h_flex,
    notification::Notification,
    slider::{Slider, SliderEvent, SliderState, SliderValue},
    spinner::Spinner,
    v_flex,
};
use image::{RgbaImage, imageops::FilterType};
use t::capes::editor::import;

use super::{SkinEditorPage, frames_panel::to_render, panels::lit};
use crate::{
    cape::{VIEW_SIZE, WIDTH, frame_at, small_view, wings_outside},
    icon::PandoraIcon,
    skin_editor::{
        footage::{Capes, Fit, Footage, Placing, on_cape, thinned},
        frames::{CAPE, OVERLAY},
        layout::Canvas,
        picture::Picture,
        wings,
    },
};

const PREVIEW_SCALE: u32 = 2;
/// The size that both wings are shown in, next to each other.
const WINGS_SIZE: (u32, u32) = (156, 120);

struct ImportDialog {
    page: WeakEntity<SkinEditorPage>,
    footage: Arc<Footage>,
    /// Whether the frames come with wings, if they're whole capes.
    has_wings: bool,
    placing: Placing,
    scale: i32,
    /// One frame of this many is kept.
    every: usize,
    overlay: bool,
    wings: bool,
    replace: bool,
    zoom: Entity<SliderState>,
    position: [Entity<SliderState>; 2],

    /// The frame that's seen and its wings, with everything they were drawn for.
    preview: Option<(PreviewKey, Preview)>,
    since: Instant,
    next_frame: Option<Task<()>>,
    importing: bool,
    _subscriptions: Vec<Subscription>,
}

/// One frame of how many to keep, for as few as possible to be left out.
fn every_that_fits(frames: usize, room: usize) -> usize {
    frames.div_ceil(room.max(1)).max(1)
}

#[derive(PartialEq)]
struct PreviewKey {
    frame: usize,
    placing: Placing,
    scale: i32,
    overlay: bool,
    wings: bool,
}

#[derive(Clone)]
struct Preview {
    cape: Arc<RenderImage>,
    wings: Option<Arc<RenderImage>>,
}

impl Preview {
    fn drop_images(self, cx: &mut App) {
        for image in [Some(self.cape), self.wings].into_iter().flatten() {
            cx.drop_image(image, None);
        }
    }
}

impl ImportDialog {
    fn new(
        page: &SkinEditorPage,
        footage: Footage,
        may_be_cape: bool,
        cx: &mut Context<SkinEditorPage>,
    ) -> Entity<Self> {
        let mut placing = footage.placing();
        if !may_be_cape && placing.fit == Fit::Cape {
            placing.fit = Fit::Fill;
        }
        let document = page.document(cx);
        // Nothing would be lost by replacing a cape that's still blank
        let is_new = !document.has_unsaved_changes() && page.session.read(cx).source.is_none();
        let overlay = page.paint_overlay;
        let replace = is_new || overlay && !document.has_overlay();
        let scale = match placing.fit {
            _ if !is_new => document.canvas().scale(),
            Fit::Cape => footage.canvas().scale(),
            _ => 4,
        };
        let room = document.frames_that_fit(scale, if overlay { OVERLAY } else { CAPE }, replace);
        let page = cx.entity().downgrade();

        let frames = footage.frames.len();
        let dialog = cx.new(|cx| {
            let slider = |min: f32, max: f32, value: f32, cx: &mut Context<Self>| {
                cx.new(|_| SliderState::new().min(min).max(max).step(1.0).default_value(value))
            };
            let zoom = slider(100.0, 400.0, 100.0, cx);
            let position = [slider(0.0, 100.0, 50.0, cx), slider(0.0, 100.0, 50.0, cx)];
            let mut on_slide = |slider: &Entity<SliderState>, change: fn(&mut Placing, f32)| {
                cx.subscribe(slider, move |this: &mut Self, _, event, cx| {
                    if let SliderEvent::Change(SliderValue::Single(value)) = event {
                        change(&mut this.placing, *value / 100.0);
                        cx.notify();
                    }
                })
            };
            let subscriptions = vec![
                on_slide(&zoom, |placing, value| placing.zoom = value),
                on_slide(&position[0], |placing, value| placing.position.0 = value),
                on_slide(&position[1], |placing, value| placing.position.1 = value),
            ];
            Self {
                page,
                has_wings: footage.capes != Capes::No && footage.has_wings(),
                placing,
                footage: Arc::new(footage),
                scale,
                every: every_that_fits(frames, room),
                overlay,
                wings: true,
                replace,
                zoom,
                position,
                preview: None,
                since: Instant::now(),
                next_frame: None,
                importing: false,
                _subscriptions: subscriptions,
            }
        });
        cx.observe_release(&dialog, |_, dialog, cx| {
            if let Some((_, preview)) = dialog.preview.take() {
                preview.drop_images(cx);
            }
        })
        .detach();
        dialog
    }

    fn sheet(&self) -> usize {
        if self.overlay { OVERLAY } else { CAPE }
    }

    /// How many frames there would be room for with these choices.
    fn room(&self, cx: &App) -> usize {
        self.page
            .read_with(cx, |page, cx| page.document(cx).frames_that_fit(self.scale, self.sheet(), self.replace))
            .unwrap_or_default()
    }

    fn count(&self) -> usize {
        self.footage.frames.len().div_ceil(self.every)
    }

    /// Leaves out as few frames as it takes for the rest to fit.
    fn keep_what_fits(&mut self, cx: &mut Context<Self>) {
        self.every = every_that_fits(self.footage.frames.len(), self.room(cx));
        cx.notify();
    }

    /// Makes a choice that there may be more or less room after.
    fn choose(&mut self, cx: &mut Context<Self>, choose: impl FnOnce(&mut Self)) {
        choose(self);
        self.keep_what_fits(cx);
    }

    fn import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.importing || self.room(cx) == 0 {
            return;
        }
        let (footage, every, placing) = (self.footage.clone(), self.every, self.placing);
        let (scale, sheet, replace) = (self.scale, self.sheet(), self.replace);
        let (overlay, wings) = (self.overlay, self.wings);
        let drawn = cx.background_executor().spawn(async move {
            let canvas = Canvas::Cape { scale };
            let frames = thinned(&footage.frames, every);
            let draw = |(picture, duration): (Arc<Picture>, u32)| {
                (on_cape(&picture, canvas, &placing, overlay, wings), duration)
            };
            frames.into_iter().map(draw).collect::<Vec<_>>()
        });
        self.importing = true;
        cx.notify();
        cx.spawn_in(window, async move |dialog, cx| {
            let pictures = drawn.await;
            _ = dialog.update_in(cx, |dialog, window, cx| {
                dialog.importing = false;
                let imported = dialog
                    .page
                    .update(cx, |page, cx| page.take_import(pictures, scale, sheet, replace, cx))
                    .unwrap_or_default();
                if imported {
                    window.close_dialog(cx);
                } else {
                    // Something was changed about the cape in the meantime
                    dialog.keep_what_fits(cx);
                }
            });
        })
        .detach();
    }

    /// The frame to show now, as it'll be on the cape.
    fn preview(&mut self, cx: &mut Context<Self>) -> Option<Preview> {
        let frames = thinned(&self.footage.frames, self.every);
        let durations: Vec<_> = frames.iter().map(|(_, duration)| *duration).collect();
        let (frame, left) = frame_at(&durations, self.since.elapsed());
        self.next_frame = left.map(|left| {
            cx.spawn(async move |dialog, cx| {
                cx.background_executor().timer(left).await;
                _ = dialog.update(cx, |_, cx| cx.notify());
            })
        });
        let key = PreviewKey {
            frame,
            placing: self.placing,
            scale: self.scale,
            overlay: self.overlay,
            wings: self.wings,
        };
        if self.preview.as_ref().is_none_or(|(drawn, _)| *drawn != key) {
            let canvas = Canvas::Cape { scale: self.scale };
            let cape = on_cape(&frames.get(frame)?.0, canvas, &self.placing, self.overlay, self.wings);
            let has_wings = wings::are_drawn(&cape, canvas);
            let cape = cape.to_image();
            // Enlarged here, as it would come out blurry otherwise
            let enlarged = |view: &RgbaImage, (width, height): (u32, u32)| {
                to_render(image::imageops::resize(view, width, height, FilterType::Nearest))
            };
            let size = (VIEW_SIZE.0 * PREVIEW_SCALE, VIEW_SIZE.1 * PREVIEW_SCALE);
            let preview = Preview {
                cape: enlarged(&small_view(&cape, false), size),
                wings: has_wings.then(|| enlarged(&wings_outside(&cape), WINGS_SIZE)),
            };
            if let Some((_, old)) = self.preview.replace((key, preview)) {
                old.drop_images(cx);
            }
        }
        self.preview.as_ref().map(|(_, preview)| preview.clone())
    }
}

impl Render for ImportDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (cape, wings) = self.preview(cx).map(|preview| (preview.cape, preview.wings)).unzip();
        let wings = wings.flatten();
        let (muted, warning, background, border) = {
            let theme = cx.theme();
            (theme.muted_foreground, theme.warning, theme.muted, theme.border)
        };
        let (count, all, room) = (self.count(), self.footage.frames.len(), self.room(cx));
        let is_whole_cape = self.placing.fit == Fit::Cape;
        // Those that a whole cape has are left as they are
        let can_add_wings = !is_whole_cape || !self.has_wings;
        let found = match self.placing {
            Placing { fit: Fit::Cape, .. } if self.footage.capes == Capes::Surely => Some(import::found_cape()),
            Placing { fit, content, .. } if fit != Fit::Cape && content.is_some() => Some(import::found_content()),
            _ => None,
        };
        let is_cropped = self.placing.fit != Fit::Stretch || self.placing.zoom > 1.0;
        let title = |title: &'static str| div().font_medium().child(title);
        let row =
            |title: Div, choices: Vec<Button>| v_flex().gap_1().child(title).child(h_flex().gap_1().children(choices));
        let slider = |name: &'static str, slider: &Entity<SliderState>| {
            h_flex()
                .gap_2()
                .child(div().w(px(72.0)).text_color(muted).child(name))
                .child(Slider::new(slider).flex_1())
        };

        let fits = [
            (Fit::Fill, "fit-fill", import::fill()),
            (Fit::Whole, "fit-whole", import::whole()),
            (Fit::Stretch, "fit-stretch", import::stretch()),
            (Fit::Cape, "fit-cape", import::is_cape()),
        ]
        .into_iter()
        .filter(|(fit, ..)| *fit != Fit::Cape || self.footage.capes != Capes::No)
        .map(|(fit, id, label)| {
            lit(Button::new(id).label(label).small().flex_1(), self.placing.fit == fit, cx).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.placing.fit = fit;
                    cx.notify();
                },
            ))
        });
        let sizes = Canvas::SCALES.map(|scale| {
            let width = scale * WIDTH as i32;
            let label = format!("{width}×{}", width / 2);
            lit(
                Button::new(("size", scale as usize)).label(label).small().flex_1(),
                self.scale == scale,
                cx,
            )
            .on_click(cx.listener(move |this, _, _, cx| this.choose(cx, |this| this.scale = scale)))
        });
        let sheets = [
            (false, "onto-cape", import::onto_cape()),
            (true, "onto-overlay", import::onto_overlay()),
        ]
        .map(|(overlay, id, label)| {
            lit(Button::new(id).label(label).small().flex_1(), self.overlay == overlay, cx)
                .on_click(cx.listener(move |this, _, _, cx| this.choose(cx, |this| this.overlay = overlay)))
        });
        let places = [
            (true, "replace-frames", import::replace()),
            (false, "add-frames", import::add()),
        ]
        .map(|(replace, id, label)| {
            lit(Button::new(id).label(label).small().flex_1(), self.replace == replace, cx)
                .on_click(cx.listener(move |this, _, _, cx| this.choose(cx, |this| this.replace = replace)))
        });

        let options = v_flex()
            .flex_1()
            .min_w_0()
            .gap_3()
            .children(found.map(|found| div().text_color(muted).child(found)))
            .child(row(title(import::fit()), fits.collect()))
            .when(!is_whole_cape, |this| {
                this.child(v_flex().gap_2().child(slider(import::zoom(), &self.zoom)).when(is_cropped, |this| {
                    this.child(slider(import::across(), &self.position[0]))
                        .child(slider(import::down(), &self.position[1]))
                }))
            })
            .child(row(title(import::size()), sizes.into()))
            .child(row(title(import::onto()), sheets.into()))
            .when(can_add_wings, |this| {
                this.child(Checkbox::new("import-wings").label(import::wings()).checked(self.wings).on_click(
                    cx.listener(|this, wings: &bool, _, cx| {
                        this.wings = *wings;
                        cx.notify();
                    }),
                ))
            })
            .child(row(title(import::frames()), places.into()))
            .when(all > 1, |this| {
                let length: u32 = self.footage.frames.iter().map(|(_, duration)| duration).sum();
                this.child(
                    h_flex()
                        .gap_2()
                        .child(
                            Button::new("fewer-frames")
                                .icon(PandoraIcon::Minus)
                                .small()
                                .disabled(count < 3)
                                .tooltip(import::fewer())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.every += 1;
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("more-frames")
                                .icon(PandoraIcon::Plus)
                                .small()
                                .disabled(self.every == 1 || all.div_ceil(self.every - 1) > room)
                                .tooltip(import::more())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.every -= 1;
                                    cx.notify();
                                })),
                        )
                        .child(import::count(count, all, &format!("{:.1}", length as f32 / 1000.0))),
                )
            })
            .when(room == 0, |this| this.child(div().text_color(warning).child(import::no_room())))
            .when(room > 0 && self.every > 1, |this| {
                this.child(div().text_xs().text_color(muted).child(import::room(room)))
            });

        v_flex()
            .gap_4()
            .text_sm()
            .child(
                h_flex()
                    .gap_4()
                    .items_start()
                    .child(
                        v_flex()
                            .flex_shrink_0()
                            .gap_2()
                            .child(
                                div()
                                    .h(px((VIEW_SIZE.1 * PREVIEW_SCALE) as f32))
                                    .w(px((VIEW_SIZE.0 * PREVIEW_SCALE) as f32))
                                    .border_1()
                                    .border_color(border)
                                    .bg(background)
                                    .children(cape.map(|cape| img(cape).size_full())),
                            )
                            .children(wings.map(|wings| {
                                let (width, height) = WINGS_SIZE;
                                img(wings).w(px(width as f32)).h(px(height as f32))
                            })),
                    )
                    .child(options),
            )
            .child(
                h_flex()
                    .gap_2()
                    .justify_end()
                    .child(
                        Button::new("cancel-import")
                            .label(t::common::cancel())
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("import")
                            .label(import::confirm())
                            .success()
                            .loading(self.importing)
                            .disabled(self.importing || room == 0)
                            .on_click(cx.listener(|this, _, window, cx| this.import(window, cx))),
                    ),
            )
    }
}

/// Says how far along reading a file is.
struct ReadingDialog {
    read: Arc<AtomicUsize>,
    cancelled: Arc<AtomicBool>,
    _refresh: Task<()>,
}

impl Render for ReadingDialog {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let read = self.read.load(Ordering::Relaxed);
        h_flex().gap_3().text_sm().child(Spinner::new()).child(import::reading(read))
    }
}

impl Drop for ReadingDialog {
    fn drop(&mut self) {
        // Closing it is what stops the reading
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

impl SkinEditorPage {
    /// Reads a GIF or another picture, and then asks how it should go on the cape. It may be a whole
    /// cape, unless it's known not to be.
    pub(super) fn import(&mut self, bytes: Vec<u8>, may_be_cape: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.settle(cx);
        let (read, cancelled) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicBool::new(false)));
        let footage = cx.background_executor().spawn({
            let (read, cancelled) = (read.clone(), cancelled.clone());
            async move { Footage::read(&bytes, &read, &cancelled) }
        });
        cx.spawn_in(window, async move |page, cx| {
            // Most are read sooner than a dialog could be of use
            let mut footage = footage;
            let soon = cx.background_executor().timer(Duration::from_millis(300));
            let footage = match futures::future::select(&mut footage, Box::pin(soon)).await {
                futures::future::Either::Left((footage, _)) => footage,
                futures::future::Either::Right(_) => {
                    let shown = page.update_in(cx, |_, window, cx| {
                        let dialog = cx.new(|cx| ReadingDialog {
                            read,
                            cancelled: cancelled.clone(),
                            _refresh: cx.spawn(async |dialog, cx| {
                                loop {
                                    cx.background_executor().timer(Duration::from_millis(100)).await;
                                    if dialog.update(cx, |_, cx| cx.notify()).is_err() {
                                        break;
                                    }
                                }
                            }),
                        });
                        window.open_dialog(cx, move |this, _, _| {
                            this.title(import::title()).w(px(360.0)).child(dialog.clone()).on_ok(|_, _, _| false)
                        });
                    });
                    if shown.is_err() {
                        return;
                    }
                    let footage = footage.await;
                    if cancelled.load(Ordering::Relaxed) {
                        return;
                    }
                    _ = page.update_in(cx, |_, window, cx| window.close_dialog(cx));
                    footage
                },
            };
            _ = page.update_in(cx, |page, window, cx| match footage {
                Some(footage) => {
                    let dialog = ImportDialog::new(page, footage, may_be_cape, cx);
                    window.open_dialog(cx, move |this, _, _| {
                        let import = dialog.clone();
                        this.title(import::title())
                            .w(px(620.0))
                            .child(dialog.clone())
                            .on_ok(move |_, window, cx| {
                                import.update(cx, |dialog, cx| dialog.import(window, cx));
                                false
                            })
                    });
                },
                None => {
                    let error = Notification::error(import::not_a_picture()).autohide(false);
                    window.push_notification(error, cx);
                },
            });
        })
        .detach();
    }

    pub(super) fn choose_import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(import::title().into()),
        });
        cx.spawn_in(window, async move |page, cx| {
            if let Ok(Ok(Some(paths))) = picked.await
                && let Some(path) = paths.into_iter().next()
            {
                _ = page.update_in(cx, |page, window, cx| page.import_file(path, window, cx));
            }
        })
        .detach();
    }

    fn import_file(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        // One that can't be read isn't a picture either
        self.import(std::fs::read(path).unwrap_or_default(), true, window, cx);
    }

    /// Puts what was imported on the cape, and says whether there was room for it.
    fn take_import(
        &mut self,
        pictures: Vec<(Picture, u32)>,
        scale: i32,
        sheet: usize,
        replace: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        self.settle(cx);
        let several = pictures.len() > 1;
        let imported = self.edit(cx, |document| document.import(pictures, scale, sheet, replace));
        if imported {
            self.fit_texture(cx);
            self.selection = None;
            self.stop_playing(cx);
            if several {
                self.toggle_playing(cx);
            }
        }
        imported
    }
}
