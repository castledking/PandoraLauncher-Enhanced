//! A small picture of a cape's outside, which plays while it's told to.

use std::{sync::Arc, time::Instant};

use gpui::{prelude::*, *};
use rustc_hash::FxHashMap;

use crate::cape::CapePreview;

pub struct CapeView {
    preview: Arc<CapePreview>,
    /// Since when it's been playing, if it is.
    playing: Option<Instant>,
    /// What's been drawn so far, by the frames it's of.
    drawn: FxHashMap<(usize, usize), Arc<RenderImage>>,
    next_frame: Option<Task<()>>,
}

impl CapeView {
    pub fn new(preview: Arc<CapePreview>, cx: &mut App) -> Entity<Self> {
        let entity = cx.new(|_| Self {
            preview,
            playing: None,
            drawn: FxHashMap::default(),
            next_frame: None,
        });
        cx.observe_release(&entity, |this, cx| {
            for (_, image) in this.drawn.drain() {
                cx.drop_image(image, None);
            }
        })
        .detach();
        entity
    }

    pub fn preview(&self) -> &Arc<CapePreview> {
        &self.preview
    }

    /// Plays the cape from its start, or goes back to showing only that.
    pub fn play(&mut self, playing: bool, cx: &mut Context<Self>) {
        let playing = playing && self.preview.is_animated();
        if self.playing.is_some() != playing {
            self.playing = playing.then(Instant::now);
            cx.notify();
        }
    }
}

impl Render for CapeView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let elapsed = self.playing.map(|since| since.elapsed()).unwrap_or_default();
        let (frames, left) = self.preview.at(elapsed);
        self.next_frame = left.filter(|_| self.playing.is_some()).map(|left| {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(left).await;
                _ = this.update(cx, |_, cx| cx.notify());
            })
        });

        let image = self.drawn.entry(frames).or_insert_with(|| {
            let mut view = self.preview.draw(frames);
            for pixel in view.pixels_mut() {
                pixel.0.swap(0, 2);
            }
            Arc::new(RenderImage::new([image::Frame::new(view)]))
        });
        img(image.clone()).size_full()
    }
}
