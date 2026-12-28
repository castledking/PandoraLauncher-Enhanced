use std::{ops::RangeInclusive, sync::Arc, time::Instant};

use gpui::{
    App, AppContext, AvailableSpace, Bounds, Context, Element, Entity, IntoElement, RenderImage, ScrollDelta,
    ScrollWheelEvent, SharedString, Size, Style, Task, px, size,
};
use image::RgbaImage;
use schema::{minecraft_profile::SkinVariant, unique_bytes::UniqueBytes};

use crate::{
    cape::{Cape, CapeTextures},
    interface_config::InterfaceConfig,
    skin_renderer::{BodyPartType, IdlePose, ModelStyle},
};

pub const DEFAULT_YAW: f64 = 22.5;
pub const DEFAULT_PITCH: f64 = 10.5;
pub const DEFAULT_ANIMATION: f64 = 1.0 / 16.0;

/// How close the player can be, in percent.
const ZOOM_PERCENT: RangeInclusive<i32> = 50..=400;

pub fn zoom_from_percent(percent: i32) -> f64 {
    percent.clamp(*ZOOM_PERCENT.start(), *ZOOM_PERCENT.end()) as f64 / 100.0
}

/// How close the player is after the wheel's been turned over them, in percent.
pub fn scroll_zoom(percent: i32, event: &ScrollWheelEvent) -> i32 {
    let up = match event.delta {
        ScrollDelta::Pixels(pixels) => pixels.y.as_f32(),
        ScrollDelta::Lines(lines) => lines.y,
    };
    let steps = if up == 0.0 { 0 } else { up.signum() as i32 };
    (percent + steps * 5).clamp(*ZOOM_PERCENT.start(), *ZOOM_PERCENT.end())
}

struct RenderedPlayerModel {
    image: Arc<RenderImage>,
    skin: UniqueBytes,
    cape: Option<UniqueBytes>,
    textures: Option<CapeTextures>,
    wings: bool,
    ears: Option<Arc<RgbaImage>>,
    variant: SkinVariant,
    yaw: f64,
    pitch: f64,
    animation: f64,
    pose: IdlePose,
    nameplate: Option<SharedString>,
    disabled_layers: Vec<BodyPartType>,
    offset: (f64, f64),
    style: ModelStyle,
    zoom: f64,
    width: u32,
    height: u32,
}

pub struct PlayerModelState {
    pub skin: UniqueBytes,
    pub cape: Option<UniqueBytes>,
    /// What's on the back instead of `cape`, for a cape that's still being drawn.
    pub drawn_cape: Option<CapeTextures>,
    /// Shows the cape's wings rather than the cape itself.
    pub wings: bool,
    /// The picture of the ears on the head, if there are any.
    pub ears: Option<Arc<RgbaImage>>,
    pub variant: SkinVariant,
    pub yaw: f64,
    pub pitch: f64,
    pub animation: f64,
    pub pose: IdlePose,
    /// A name drawn on a plate over the head, which turns with the model.
    pub nameplate: Option<SharedString>,
    /// How far the model is moved from the middle, in skin pixels.
    pub offset: (f64, f64),
    pub style: ModelStyle,
    rendered: Option<RenderedPlayerModel>,
    render_task: Option<Task<()>>,
    /// The cape that was last read, or nothing for one that can't be.
    read_cape: Option<(UniqueBytes, Option<Arc<Cape>>)>,
    /// Since when that's been worn, which is what its animation goes by.
    worn_since: Instant,
    next_frame: Option<Task<()>>,
}

impl PlayerModelState {
    pub fn new(cx: &mut App, skin: UniqueBytes, variant: SkinVariant) -> Entity<Self> {
        let entity = cx.new(|_| Self {
            skin,
            cape: None,
            drawn_cape: None,
            wings: false,
            ears: None,
            variant,
            yaw: DEFAULT_YAW,
            pitch: DEFAULT_PITCH,
            animation: DEFAULT_ANIMATION,
            pose: IdlePose::default(),
            nameplate: None,
            offset: (0.0, 0.0),
            style: ModelStyle::default(),
            rendered: None,
            render_task: None,
            read_cape: None,
            worn_since: Instant::now(),
            next_frame: None,
        });
        cx.observe_release(&entity, |entity, cx| {
            if let Some(rendered) = entity.rendered.take() {
                cx.drop_image(rendered.image, None);
            }
        })
        .detach();
        entity
    }

    /// What's to be drawn of the cape now. If that's going to change by itself, makes sure it's
    /// drawn again by then.
    fn cape_textures(&mut self, cx: &mut Context<Self>) -> Option<CapeTextures> {
        if self.drawn_cape.is_some() {
            return self.drawn_cape.clone();
        }
        let (bytes, cape) = self.read_cape.as_ref()?;
        if self.cape.as_ref() != Some(bytes) {
            return None;
        }
        let (textures, until_next) = cape.as_ref()?.at(self.worn_since.elapsed());
        self.next_frame = until_next.map(|until_next| {
            cx.spawn(async move |state, cx| {
                cx.background_executor().timer(until_next).await;
                _ = state.update(cx, |_, cx| cx.notify());
            })
        });
        Some(textures)
    }

    /// Whether the last finished render is of the current skin, cape and model, rather than of
    /// whatever was set before. Pose and angle may lag a frame behind; that doesn't count.
    pub fn shows_current_skin(&self) -> bool {
        self.rendered.as_ref().is_some_and(|rendered| {
            rendered.skin == self.skin
                && rendered.cape == self.cape
                && rendered.variant == self.variant
                && rendered.nameplate == self.nameplate
        })
    }

    fn needs_rerender(
        &self,
        textures: &Option<CapeTextures>,
        width: u32,
        height: u32,
        zoom: f64,
        disabled_layers: &Vec<BodyPartType>,
    ) -> bool {
        let Some(rendered) = &self.rendered else {
            return true;
        };
        return rendered.width != width
            || rendered.height != height
            || rendered.yaw != self.yaw
            || rendered.pitch != self.pitch
            || rendered.animation != self.animation
            || rendered.pose != self.pose
            || rendered.nameplate != self.nameplate
            || rendered.offset != self.offset
            || rendered.style != self.style
            || rendered.variant != self.variant
            || rendered.skin != self.skin
            || rendered.cape != self.cape
            || rendered.textures != *textures
            || rendered.wings != self.wings
            || rendered.ears.as_ref().map(Arc::as_ptr) != self.ears.as_ref().map(Arc::as_ptr)
            || rendered.zoom != zoom
            || &rendered.disabled_layers != disabled_layers;
    }
}

pub struct PlayerModel {
    state: Entity<PlayerModelState>,
    zoom: Option<f64>,
    hidden: bool,
    hidden_parts: Option<Vec<BodyPartType>>,
    fill: bool,
}

impl PlayerModel {
    pub fn new(state: &Entity<PlayerModelState>) -> Self {
        Self {
            state: state.clone(),
            zoom: None,
            hidden: false,
            hidden_parts: None,
            fill: false,
        }
    }

    /// Leaves out these parts rather than those turned off on the skins page.
    pub fn hidden_parts(mut self, parts: Vec<BodyPartType>) -> Self {
        self.hidden_parts = Some(parts);
        self
    }

    /// Takes up all the space there is, rather than only what the player's shape needs.
    pub fn fill(mut self) -> Self {
        self.fill = true;
        self
    }

    /// Keeps rendering the model but doesn't draw it yet, so it can appear the moment it's ready
    /// rather than showing a half-loaded skin first.
    pub fn hidden(mut self, hidden: bool) -> Self {
        self.hidden = hidden;
        self
    }

    /// Renders at this zoom rather than the one the skins page's scroll wheel sets.
    pub fn zoom(mut self, zoom: f64) -> Self {
        self.zoom = Some(zoom);
        self
    }
}

impl IntoElement for PlayerModel {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for PlayerModel {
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
        cx: &mut gpui::App,
    ) -> (gpui::LayoutId, Self::RequestLayoutState) {
        if self.fill {
            let style = Style {
                size: Size::full(),
                ..Default::default()
            };
            return (window.request_layout(style, [], cx), ());
        }
        let layout_id =
            window.request_measured_layout(Style::default(), move |known, available_space, _window, _cx| {
                let height = if let Some(height) = known.height {
                    height
                } else {
                    match available_space.height {
                        AvailableSpace::Definite(pixels) => pixels,
                        AvailableSpace::MinContent => px(0.0),
                        AvailableSpace::MaxContent => px(1000.0),
                    }
                };

                let width = px(height.as_f32() * crate::skin_renderer::ASPECT_RATIO as f32);

                size(width, height)
            });

        (layout_id, ())
    }

    fn prepaint(
        &mut self,
        _global_id: Option<&gpui::GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        _bounds: gpui::Bounds<gpui::Pixels>,
        _element_size: &mut Self::RequestLayoutState,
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
        let window_scale = window.scale_factor();
        let image_height = (element_height * window_scale) as u32;
        let image_width = (element_width * window_scale) as u32;
        let zoom = self.zoom.unwrap_or_else(|| zoom_from_percent(InterfaceConfig::get(cx).player_model_zoom));
        let disabled_layers = self
            .hidden_parts
            .take()
            .unwrap_or_else(|| InterfaceConfig::get(cx).disabled_layers.clone());
        self.state.update(cx, |state, cx| {
            let textures = state.cape_textures(cx);
            if state.render_task.is_none()
                && state.needs_rerender(&textures, image_width, image_height, zoom, &disabled_layers)
            {
                let skin = state.skin.clone();
                let cape = state.cape.clone();
                let already_read = state.drawn_cape.is_some()
                    || cape.is_none()
                    || state.read_cape.as_ref().map(|(bytes, _)| bytes) == cape.as_ref();
                let wings = state.wings;
                let ears = state.ears.clone();
                let yaw = state.yaw;
                let pitch = state.pitch;
                let animation = state.animation;
                let pose = state.pose;
                let nameplate = state.nameplate.clone();
                let offset = state.offset;
                let style = state.style;
                let variant = state.variant;
                let disabled_layers_clone = disabled_layers.clone();

                let (send, recv) = tokio::sync::oneshot::channel();

                let render_nameplate = nameplate.clone();
                let render_ears = ears.clone();
                cx.background_executor()
                    .spawn(async move {
                        let nameplate = render_nameplate;
                        let read = cape.filter(|_| !already_read).map(|cape| {
                            let read = Cape::read(&cape).map(Arc::new);
                            (cape, read)
                        });
                        let textures = match &read {
                            Some((_, cape)) => cape.as_ref().map(|cape| cape.at(std::time::Duration::ZERO).0),
                            None => textures,
                        };
                        let image = crate::skin_renderer::render_skin_3d(
                            &skin,
                            textures.as_ref(),
                            wings,
                            render_ears.as_deref(),
                            variant,
                            image_width,
                            image_height,
                            yaw,
                            pitch,
                            animation,
                            &pose,
                            nameplate.as_deref(),
                            offset,
                            zoom,
                            disabled_layers_clone,
                            style,
                        );
                        send.send((image, textures, read))
                    })
                    .detach();

                let skin = state.skin.clone();
                let cape = state.cape.clone();

                state.render_task = Some(cx.spawn(async move |state, cx| {
                    let Ok((Some(mut data), textures, read)) = recv.await else {
                        return;
                    };

                    _ = state.update(cx, |state, cx| {
                        if let Some(read) = read {
                            state.read_cape = Some(read);
                            state.worn_since = Instant::now();
                        }
                        for pixel in data.chunks_exact_mut(4) {
                            pixel.swap(0, 2);
                        }

                        let render_image = Arc::new(RenderImage::new([image::Frame::new(data)]));

                        if let Some(rendered) = state.rendered.take() {
                            cx.drop_image(rendered.image, None);
                        }
                        state.rendered = Some(RenderedPlayerModel {
                            image: render_image,
                            skin,
                            cape,
                            textures,
                            wings,
                            ears,
                            variant,
                            yaw,
                            pitch,
                            animation,
                            pose,
                            nameplate,
                            offset,
                            style,
                            zoom,
                            disabled_layers,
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
