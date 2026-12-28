//! A small picture of ears on the player's head.

use std::sync::Arc;

use gpui::{prelude::*, *};
use image::RgbaImage;

use crate::ears;

pub struct EarsView {
    ears: Arc<RgbaImage>,
    face: Arc<RgbaImage>,
    drawn: Option<Arc<RenderImage>>,
}

impl EarsView {
    pub fn new(ears: Arc<RgbaImage>, face: Arc<RgbaImage>, cx: &mut App) -> Entity<Self> {
        let entity = cx.new(|_| Self {
            ears,
            face,
            drawn: None,
        });
        cx.observe_release(&entity, |this, cx| this.forget(cx)).detach();
        entity
    }

    pub fn ears(&self) -> &Arc<RgbaImage> {
        &self.ears
    }

    /// Puts the ears on someone else's head.
    pub fn set_face(&mut self, face: Arc<RgbaImage>, cx: &mut Context<Self>) {
        self.face = face;
        self.forget(cx);
        cx.notify();
    }

    fn forget(&mut self, cx: &mut App) {
        if let Some(drawn) = self.drawn.take() {
            cx.drop_image(drawn, None);
        }
    }
}

impl Render for EarsView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let image = self.drawn.get_or_insert_with(|| {
            let mut view = ears::view(&self.ears, &self.face);
            for pixel in view.pixels_mut() {
                pixel.0.swap(0, 2);
            }
            Arc::new(RenderImage::new([image::Frame::new(view)]))
        });
        let (width, height) = ears::VIEW_SIZE;
        img(image.clone()).w(px(width as f32)).h(px(height as f32))
    }
}
