//! A Hytale player drawn as an element: rendered on a background thread whenever its pose,
//! angle or size changes, as [`super::player_model`] does for Minecraft skins.

use std::sync::Arc;

use bridge::hytale_character::HytaleCharacter;
use gpui::{
    App, AppContext, AvailableSpace, Bounds, Element, Entity, IntoElement, RenderImage, SharedString, Size, Style,
    Task, px, size,
};

use crate::hytale_renderer::{ASPECT_RATIO, HytalePose, render_hytale_3d};

struct RenderedHytaleModel {
    image: Arc<RenderImage>,
    character: Arc<HytaleCharacter>,
    yaw: f64,
    pitch: f64,
    pose: HytalePose,
    nameplate: Option<SharedString>,
    width: u32,
    height: u32,
}

pub struct HytaleModelState {
    pub character: Option<Arc<HytaleCharacter>>,
    pub yaw: f64,
    pub pitch: f64,
    pub pose: HytalePose,
    /// A name drawn on a plate over the head, which turns with the model.
    pub nameplate: Option<SharedString>,
    rendered: Option<RenderedHytaleModel>,
    render_task: Option<Task<()>>,
}

impl HytaleModelState {
    pub fn new(cx: &mut App, yaw: f64, pitch: f64) -> Entity<Self> {
        let entity = cx.new(|_| Self {
            character: None,
            yaw,
            pitch,
            pose: HytalePose::default(),
            nameplate: None,
            rendered: None,
            render_task: None,
        });
        cx.observe_release(&entity, |entity, cx| {
            if let Some(rendered) = entity.rendered.take() {
                cx.drop_image(rendered.image, None);
            }
        })
        .detach();
        entity
    }

    /// Whether the last finished render is of the current player and name, rather than of
    /// whoever was there before. Pose and angle may lag a frame behind; that doesn't count.
    pub fn shows_current_character(&self) -> bool {
        match (&self.rendered, &self.character) {
            (Some(rendered), Some(character)) => {
                Arc::ptr_eq(&rendered.character, character) && rendered.nameplate == self.nameplate
            },
            _ => false,
        }
    }

    fn needs_rerender(&self, width: u32, height: u32) -> bool {
        let Some(character) = &self.character else {
            return false;
        };
        let Some(rendered) = &self.rendered else {
            return true;
        };
        !Arc::ptr_eq(&rendered.character, character)
            || rendered.width != width
            || rendered.height != height
            || rendered.yaw != self.yaw
            || rendered.pitch != self.pitch
            || rendered.pose != self.pose
            || rendered.nameplate != self.nameplate
    }
}

pub struct HytaleModel {
    state: Entity<HytaleModelState>,
    hidden: bool,
}

impl HytaleModel {
    pub fn new(state: &Entity<HytaleModelState>) -> Self {
        Self {
            state: state.clone(),
            hidden: false,
        }
    }

    /// Keeps rendering the model but doesn't draw it yet, so it appears the moment it's ready.
    pub fn hidden(mut self, hidden: bool) -> Self {
        self.hidden = hidden;
        self
    }
}

impl IntoElement for HytaleModel {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for HytaleModel {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<gpui::ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _global_id: Option<&gpui::GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        window: &mut gpui::Window,
        _cx: &mut gpui::App,
    ) -> (gpui::LayoutId, Self::RequestLayoutState) {
        let layout_id = window.request_measured_layout(Style::default(), move |known, available, _window, _cx| {
            let height = known.height.unwrap_or(match available.height {
                AvailableSpace::Definite(pixels) => pixels,
                AvailableSpace::MinContent => px(0.0),
                AvailableSpace::MaxContent => px(1000.0),
            });
            size(px(height.as_f32() * ASPECT_RATIO as f32), height)
        });
        (layout_id, ())
    }

    fn prepaint(
        &mut self,
        _global_id: Option<&gpui::GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        _bounds: gpui::Bounds<gpui::Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        _window: &mut gpui::Window,
        _cx: &mut gpui::App,
    ) -> Self::PrepaintState {
    }

    fn paint(
        &mut self,
        _global_id: Option<&gpui::GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: gpui::Bounds<gpui::Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        _prepaint: &mut Self::PrepaintState,
        window: &mut gpui::Window,
        cx: &mut gpui::App,
    ) {
        let element_height = bounds.size.height.as_f32().round();
        let element_width = bounds.size.width.as_f32().round();
        let scale = window.scale_factor();
        let (image_width, image_height) = ((element_width * scale) as u32, (element_height * scale) as u32);
        self.state.update(cx, |state, cx| {
            if state.render_task.is_none()
                && state.needs_rerender(image_width, image_height)
                && let Some(character) = state.character.clone()
            {
                let (yaw, pitch, pose, nameplate) = (state.yaw, state.pitch, state.pose, state.nameplate.clone());
                let (send, recv) = tokio::sync::oneshot::channel();
                let render_character = character.clone();
                let render_nameplate = nameplate.clone();
                cx.background_executor()
                    .spawn(async move {
                        send.send(render_hytale_3d(
                            &render_character,
                            image_width,
                            image_height,
                            yaw,
                            pitch,
                            &pose,
                            render_nameplate.as_deref(),
                            1.0,
                        ))
                    })
                    .detach();

                state.render_task = Some(cx.spawn(async move |state, cx| {
                    let Ok(Some(mut data)) = recv.await else {
                        _ = state.update(cx, |state, _| state.render_task = None);
                        return;
                    };
                    _ = state.update(cx, |state, cx| {
                        for pixel in data.chunks_exact_mut(4) {
                            pixel.swap(0, 2);
                        }
                        let image = Arc::new(RenderImage::new([image::Frame::new(data)]));
                        if let Some(rendered) = state.rendered.take() {
                            cx.drop_image(rendered.image, None);
                        }
                        state.rendered = Some(RenderedHytaleModel {
                            image,
                            character,
                            yaw,
                            pitch,
                            pose,
                            nameplate,
                            width: image_width,
                            height: image_height,
                        });
                        state.render_task = None;
                        cx.notify();
                    });
                }));
            }

            if let Some(rendered) = &state.rendered
                && !self.hidden
            {
                let image_bounds = Bounds {
                    origin: bounds.origin,
                    size: Size::new(px(element_width), px(element_height)),
                };
                _ = window.paint_image(
                    image_bounds,
                    image_bounds,
                    Default::default(),
                    rendered.image.clone(),
                    0,
                    false,
                );
            }
        });
    }
}
