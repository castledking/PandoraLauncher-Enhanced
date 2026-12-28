//! Drawing a skin, a cape or ears, laid out flat or straight on the player.

use std::{
    cell::Cell,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
    time::Instant,
};

use bridge::message::{MessageToBackend, SkinDestination};
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme, WindowExt, h_flex,
    input::{InputEvent, InputState},
    notification::Notification,
    slider::{SliderEvent, SliderState, SliderValue},
    v_flex,
};
use image::RgbaImage;
use rustc_hash::FxHashSet;
use schema::{minecraft_profile::SkinVariant, unique_bytes::UniqueBytes};

use crate::{
    cape::Cape,
    cape_library::{self, Kept, LastSaved},
    component::{
        file_drop::take_pictures,
        player_model::{DEFAULT_PITCH, DEFAULT_YAW, PlayerModel, PlayerModelState},
    },
    ears,
    entity::DataEntities,
    interface_config::InterfaceConfig,
    pages::page::Page,
    skin_editor::{
        self, Session, SkinEditorPrefs, Tool,
        color::{Adjustment, Hsv, Rgba, TRANSPARENT, parse_hex, to_hex},
        document::{Brush, Clip, Document, Ink, Problem, square, straighten},
        frames::{CAPE, OVERLAY},
        layout::{Face, Kind, PixelRect},
        picture::Picture,
        shortcuts::Action,
    },
    skin_renderer::{BodyPartType, ModelStyle, PixelGrid, SkinHit, SkinProjection, WornCape, model_scale},
    ui::PageType,
};

mod frames_panel;
mod import_dialog;
mod panels;
mod reference;
mod shortcuts_dialog;
mod texture_view;

use frames_panel::FrameViews;
use reference::ReferenceView;
use texture_view::{DrawnTexture, Placement, TextureView, fitting_zoom, next_zoom};

const MODEL_ZOOM: std::ops::RangeInclusive<f64> = 0.5..=8.0;
/// How much closer the player is while a cape's being drawn, for it to fill the view.
const CAPE_ZOOM: f64 = 1.4;
/// How far the arms are held out to get at their insides.
const ARMS_OUT: f64 = 40.0;
/// Looks at the player from behind, as far to the side as skins are looked at from the front.
const CAPE_YAW: f64 = DEFAULT_YAW - 180.0;
/// What has to fit in the view while ears are being drawn, in skin pixels: the head with both of
/// them on, whichever way it's turned.
const EARS_VIEW: (f64, f64) = (23.0, 18.0);
/// How far that is above the middle of the player.
const EARS_UP: f64 = 14.5;

type SharedBounds = Rc<Cell<Bounds<Pixels>>>;

/// What the mouse is doing while a button is held.
#[derive(Clone)]
enum Drag {
    /// Drawing on the flat skin.
    Stroke {
        last: (i32, i32),
        /// The face it's kept to.
        within: Option<PixelRect>,
    },
    /// Drawing on the player.
    ModelStroke {
        /// Where the mouse was, and the pixel that was under it.
        position: Point<Pixels>,
        last: Option<(i32, i32)>,
        within: Option<PixelRect>,
    },
    /// A line or rectangle, kept to one face when it's drawn on the player.
    Shape {
        from: (i32, i32),
        on_model: Option<PixelRect>,
    },
    Pick {
        on_model: bool,
    },
    Select {
        from: (i32, i32),
    },
    MoveSelection {
        from: (i32, i32),
        start: (i32, i32),
    },
    Pan {
        panel: Panel,
        last: Point<Pixels>,
        /// Where a line is drawn to if the mouse is let go without having moved.
        line_to: Option<(i32, i32)>,
    },
    Rotate {
        last: Point<Pixels>,
    },
    PickReference,
    Saturation,
    Hue,
    Alpha,
}

#[derive(Clone, PartialEq)]
enum Hover {
    Texture((i32, i32)),
    Model {
        hit: SkinHit,
        /// Whether something is painted over it on the overlay, which hides what's done here.
        covered: bool,
    },
    Reference(Rgba),
}

impl Hover {
    /// The pixel of the skin that's under the mouse.
    fn pixel(&self) -> Option<(i32, i32)> {
        match self {
            Self::Texture(pixel) => Some(*pixel),
            Self::Model { hit, .. } => Some((hit.pixel.0 as i32, hit.pixel.1 as i32)),
            Self::Reference(_) => None,
        }
    }
}

/// The views that can be turned on and off.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Panel {
    Model,
    Texture,
    Reference,
}

/// A piece lifted off the skin, or pasted, that can still be moved without leaving a mark.
struct Floating {
    clip: Clip,
    /// Where it was taken from, unless it's a copy.
    cut: Option<PixelRect>,
    at: (i32, i32),
}

struct Sliders {
    size: Entity<SliderState>,
    noise: Entity<SliderState>,
    /// What painting shifts colours by.
    shift: [Entity<SliderState>; 3],
    opacity: Entity<SliderState>,
    /// What the colours that are there already are being adjusted by.
    adjust: [Entity<SliderState>; 3],
}

/// What the drawing looked like when it was last looked at, with what's worked out from it.
struct Shown {
    version: u64,
    comparing: bool,
    pixels: Arc<Picture>,
    /// The same for the player to wear, when it's not what the drawing looks like now.
    before: Option<Arc<RgbaImage>>,
    colors: Vec<Rgba>,
    problems: Vec<Problem>,
    arms_need_converting: bool,
}

pub struct SkinEditorPage {
    data: DataEntities,
    kind: Kind,
    session: Entity<Session>,
    prefs: SkinEditorPrefs,
    focus: FocusHandle,

    drawn_texture: Entity<DrawnTexture>,
    texture_bounds: SharedBounds,
    /// How large the flat skin's pixels are, unless it's fitted to the view.
    zoom: Option<f32>,
    pan: Point<Pixels>,

    model: Entity<PlayerModelState>,
    model_bounds: SharedBounds,
    model_zoom: f64,
    /// Whether that's still up to the size of the view, as it is until it's zoomed or moved.
    fits_view: bool,
    /// Whether drawing on the player goes on what's worn over the body, rather than the body.
    paint_overlay: bool,
    show_body: bool,
    show_overlay: bool,
    /// Parts of the body that are out of the way, along with what's worn over them.
    hidden_limbs: Vec<BodyPartType>,
    /// Whether the player's there at all behind the cape, or between the ears.
    show_player: bool,

    /// Every frame of a cape as it looks now.
    frame_views: Entity<FrameViews>,
    frames_scroll: ScrollHandle,
    /// Since when the frames are being shown in turn on the player, if they are.
    playing: Option<Instant>,
    next_frame: Option<Task<()>>,
    duration_input: Entity<InputState>,

    reference: ReferenceView,
    reference_bounds: SharedBounds,

    drag: Option<Drag>,
    hover: Option<Hover>,
    /// The view the mouse was over last, which the zoom keys go to.
    hovered_panel: Option<Panel>,
    /// Where the last stroke ended, for drawing a straight line on from it.
    last_point: Option<(i32, i32)>,
    /// Where the clone tool copies from, and how far that is from where the stroke started.
    clone_from: Option<(i32, i32)>,
    clone_offset: (i32, i32),
    space_held: bool,
    selection: Option<PixelRect>,
    floating: Option<Floating>,
    clipboard: Option<(Clip, (i32, i32))>,

    /// Which of the two colours at hand is painted with.
    second_color: bool,
    hsv: Hsv,
    saturation_bounds: SharedBounds,
    hue_bounds: SharedBounds,
    alpha_bounds: SharedBounds,
    hex_input: Entity<InputState>,
    name_input: Entity<InputState>,
    layer_input: Entity<InputState>,
    renaming: Option<usize>,
    sliders: Sliders,
    adjusting: Option<Adjustment>,

    comparing: bool,
    shown: Shown,
    saving: bool,
    _subscriptions: Vec<Subscription>,
}

impl SkinEditorPage {
    pub fn new(session: Entity<Session>, data: &DataEntities, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let kind = session.read(cx).document.kind();
        let prefs = InterfaceConfig::get(cx).skin_editor.clone();
        let mut slider = |min: f32, max: f32, step: f32, value: f32| {
            cx.new(|_| SliderState::new().min(min).max(max).step(step).default_value(value))
        };
        let sliders = Sliders {
            size: slider(1.0, SkinEditorPrefs::max_size(kind) as f32, 1.0, prefs.size as f32),
            noise: slider(1.0, 50.0, 1.0, prefs.noise * 100.0),
            shift: [
                slider(-180.0, 180.0, 1.0, prefs.shift.hue * 360.0),
                slider(-100.0, 100.0, 1.0, prefs.shift.saturation * 100.0),
                slider(-100.0, 100.0, 1.0, prefs.shift.lightness * 100.0),
            ],
            opacity: slider(0.0, 100.0, 1.0, 100.0),
            adjust: [
                slider(-180.0, 180.0, 1.0, 0.0),
                slider(-100.0, 100.0, 1.0, 0.0),
                slider(-100.0, 100.0, 1.0, 0.0),
            ],
        };
        let hex_input = cx.new(|cx| InputState::new(window, cx).default_value(to_hex(prefs.primary)));
        let name = session.read(cx).name.clone();
        let name_input =
            cx.new(|cx| InputState::new(window, cx).placeholder(t::skins::editor::name()).default_value(name));
        let layer_input = cx.new(|cx| InputState::new(window, cx));
        let duration_input = cx.new(|cx| InputState::new(window, cx));

        let mut subscriptions = vec![
            cx.subscribe_in(&hex_input, window, |this, input, event, window, cx| match event {
                InputEvent::Change => {
                    if let Some(color) = parse_hex(&input.read(cx).value()) {
                        this.set_color(color, cx);
                    }
                },
                InputEvent::PressEnter { .. } => this.focus.focus(window, cx),
                InputEvent::Blur => this.show_hex(window, cx),
                InputEvent::Focus => {},
            }),
            cx.subscribe_in(&name_input, window, |this, input, event, window, cx| match event {
                InputEvent::Change => {
                    let name = input.read(cx).value();
                    this.session.update(cx, |session, _| session.name = name);
                },
                InputEvent::PressEnter { .. } => this.focus.focus(window, cx),
                _ => {},
            }),
            cx.subscribe_in(&layer_input, window, |this, input, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur)
                    && let Some(layer) = this.renaming.take()
                {
                    let name = input.read(cx).value();
                    this.edit(cx, |document| document.rename_layer(layer, name));
                    if matches!(event, InputEvent::PressEnter { .. }) {
                        this.focus.focus(window, cx);
                    }
                }
            }),
        ];
        subscriptions.push(cx.subscribe_in(&duration_input, window, |this, _, event, window, cx| match event {
            InputEvent::PressEnter { .. } => this.focus.focus(window, cx),
            InputEvent::Blur => this.apply_duration(window, cx),
            _ => {},
        }));
        let mut on_slide = |slider: &Entity<SliderState>, changed: fn(&mut Self, f32, &mut Context<Self>)| {
            subscriptions.push(cx.subscribe(slider, move |this, _, event, cx| match event {
                SliderEvent::Change(SliderValue::Single(value)) => {
                    changed(this, *value, cx);
                    cx.notify();
                },
                SliderEvent::Release(_) if this.adjusting.is_none() => {
                    // An opacity being set is a change that's left open while the slider moves
                    this.edit(cx, |document| document.commit());
                },
                _ => {},
            }));
        };
        on_slide(&sliders.size, |this, value, cx| this.change_prefs(cx, |prefs| prefs.size = value as i32));
        on_slide(&sliders.noise, |this, value, cx| {
            this.change_prefs(cx, |prefs| prefs.noise = value / 100.0)
        });
        let [hue, saturation, lightness] = &sliders.shift;
        on_slide(hue, |this, value, cx| this.change_prefs(cx, |prefs| prefs.shift.hue = value / 360.0));
        on_slide(saturation, |this, value, cx| {
            this.change_prefs(cx, |prefs| prefs.shift.saturation = value / 100.0)
        });
        on_slide(lightness, |this, value, cx| {
            this.change_prefs(cx, |prefs| prefs.shift.lightness = value / 100.0)
        });
        on_slide(&sliders.opacity, |this, value, cx| {
            this.settle(cx);
            this.edit(cx, |document| {
                if !document.is_changing() {
                    document.begin();
                }
                document.set_opacity(value / 100.0);
            });
        });
        let [hue, saturation, lightness] = &sliders.adjust;
        on_slide(hue, |this, value, cx| this.adjust(cx, |adjustment| adjustment.hue = value / 360.0));
        on_slide(saturation, |this, value, cx| {
            this.adjust(cx, |adjustment| adjustment.saturation = value / 100.0)
        });
        on_slide(lightness, |this, value, cx| {
            this.adjust(cx, |adjustment| adjustment.lightness = value / 100.0)
        });

        let shown = Shown::of(session.read(cx), false);
        let (skin, variant) = match kind {
            Kind::Skin => {
                let document = &session.read(cx).document;
                (UniqueBytes::new(&document.to_png()), document.variant())
            },
            Kind::Cape | Kind::Ears => skin_editor::wearer(cx),
        };
        let model = PlayerModelState::new(cx, skin, variant);
        model.update(cx, |model, _| {
            model.animation = 0.0;
            (model.yaw, model.offset) = first_view(kind);
        });

        if let Some(picture) = session.update(cx, |session, _| session.to_import.take()) {
            cx.on_next_frame(window, |this, window, cx| this.import(picture, false, window, cx));
        }

        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let mut page = Self {
            data: data.clone(),
            kind,
            session,
            focus,
            drawn_texture: DrawnTexture::new(cx),
            texture_bounds: Default::default(),
            zoom: None,
            pan: Default::default(),
            model,
            model_bounds: Default::default(),
            model_zoom: if kind == Kind::Cape { CAPE_ZOOM } else { 1.0 },
            fits_view: kind == Kind::Ears,
            paint_overlay: false,
            show_body: true,
            show_overlay: true,
            hidden_limbs: Vec::new(),
            show_player: true,
            frame_views: FrameViews::new(cx),
            frames_scroll: Default::default(),
            playing: None,
            next_frame: None,
            duration_input,
            reference: Default::default(),
            reference_bounds: Default::default(),
            drag: None,
            hover: None,
            hovered_panel: None,
            last_point: None,
            clone_from: None,
            clone_offset: (0, 0),
            space_held: false,
            selection: None,
            floating: None,
            clipboard: None,
            second_color: false,
            hsv: Hsv::from_rgba(prefs.primary, Hsv::default()),
            saturation_bounds: Default::default(),
            hue_bounds: Default::default(),
            alpha_bounds: Default::default(),
            hex_input,
            name_input,
            layer_input,
            renaming: None,
            sliders,
            adjusting: None,
            comparing: false,
            shown,
            saving: false,
            prefs,
            _subscriptions: subscriptions,
        };
        match kind {
            Kind::Skin => {},
            Kind::Cape => page.refresh_frames(window, cx),
            Kind::Ears => page.wear_ears(cx),
        }
        page
    }

    fn document<'a>(&self, cx: &'a App) -> &'a Document {
        &self.session.read(cx).document
    }

    fn edit<R>(&mut self, cx: &mut Context<Self>, edit: impl FnOnce(&mut Document) -> R) -> R {
        cx.notify();
        self.session.update(cx, |session, _| edit(&mut session.document))
    }

    fn change_prefs(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut SkinEditorPrefs)) {
        change(&mut self.prefs);
        InterfaceConfig::get_mut(cx).skin_editor = self.prefs.clone();
        cx.notify();
    }

    /// Finishes anything still open: a piece being moved, or colours being adjusted.
    fn settle(&mut self, cx: &mut Context<Self>) {
        if self.floating.take().is_some() || self.adjusting.take().is_some() {
            self.edit(cx, |document| document.commit());
        }
    }

    /// Makes a change that's an undo step of its own.
    fn act(&mut self, cx: &mut Context<Self>, act: impl FnOnce(&mut Document)) {
        self.settle(cx);
        self.edit(cx, act);
    }

    /// Brings what's shown up to date with the drawing.
    fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let session = self.session.read(cx);
        if self.shown.version != session.document.version() || self.shown.comparing != self.comparing {
            self.shown = Shown::of(session, self.comparing);
            let opacity = session.document.active_layer().opacity * 100.0;
            self.sliders.opacity.update(cx, |slider, cx| {
                if slider.value().start() != opacity.round() {
                    slider.set_value(opacity.round(), window, cx);
                }
            });
            match self.kind {
                Kind::Skin => {
                    let skin = UniqueBytes::new(&self.shown.finished(self.document(cx)).to_png());
                    let variant = self.document(cx).variant();
                    self.model.update(cx, |model, cx| {
                        model.skin = skin;
                        model.variant = variant;
                        cx.notify();
                    });
                },
                Kind::Cape => self.refresh_frames(window, cx),
                Kind::Ears => self.wear_ears(cx),
            }
        }
        if self.kind == Kind::Cape {
            self.wear_cape(cx);
        }
        if self.fits_view {
            self.model_zoom = ears_zoom(self.model_bounds.get().size);
        }
    }

    fn wear_ears(&mut self, cx: &mut Context<Self>) {
        let worn = Arc::new(self.shown.finished(self.document(cx)).to_image());
        self.model.update(cx, |model, cx| {
            model.ears = Some(worn);
            cx.notify();
        });
    }

    // Colours

    /// The colour that's painted with.
    fn color(&self) -> Rgba {
        if self.second_color {
            self.prefs.secondary
        } else {
            self.prefs.primary
        }
    }

    fn set_color(&mut self, color: Rgba, cx: &mut Context<Self>) {
        let second = self.second_color;
        self.change_prefs(cx, |prefs| {
            *(if second {
                &mut prefs.secondary
            } else {
                &mut prefs.primary
            }) = color
        });
        self.hsv = Hsv::from_rgba(color, self.hsv);
    }

    /// Takes a colour from a swatch or the skin, and shows it in the picker.
    fn take_color(&mut self, color: Rgba, window: &mut Window, cx: &mut Context<Self>) {
        self.set_color(color, cx);
        self.show_hex(window, cx);
        self.change_prefs(cx, |prefs| prefs.paint_shift = false);
    }

    /// Switches to the first or second of the colours at hand.
    fn use_color(&mut self, second: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.second_color = second;
        self.take_color(self.color(), window, cx);
    }

    fn show_hex(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let hex = to_hex(self.color());
        self.hex_input.update(cx, |input, cx| {
            if *input.value() != *hex {
                input.set_value(hex, window, cx);
            }
        });
    }

    fn drag_color(&mut self, drag: &Drag, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let bounds = match drag {
            Drag::Saturation => &self.saturation_bounds,
            Drag::Hue => &self.hue_bounds,
            _ => &self.alpha_bounds,
        }
        .get();
        let share = |at: Pixels, length: Pixels| (at.as_f32() / length.as_f32().max(1.0)).clamp(0.0, 1.0);
        let at = position - bounds.origin;
        let (across, down) = (share(at.x, bounds.size.width), share(at.y, bounds.size.height));
        let mut alpha = self.color()[3];
        let mut hsv = self.hsv;
        match drag {
            Drag::Saturation => (hsv.saturation, hsv.value) = (across, 1.0 - down),
            Drag::Hue => hsv.hue = across.min(0.9999),
            _ => alpha = (across * 255.0).round() as u8,
        }
        if alpha == 0 && !matches!(drag, Drag::Alpha) {
            // Choosing a colour for the eraser-like empty swatch means wanting to see it
            alpha = 255;
        }
        self.set_color(hsv.to_rgba(alpha), cx);
        self.hsv = hsv;
        self.show_hex(window, cx);
    }

    // Drawing

    fn set_tool(&mut self, tool: Tool, cx: &mut Context<Self>) {
        self.settle(cx);
        self.change_prefs(cx, |prefs| prefs.tool = tool);
    }

    /// The tool in hand, which holding Alt turns into the eyedropper.
    fn tool(&self, modifiers: &Modifiers) -> Tool {
        match self.prefs.tool {
            tool @ (Tool::Select | Tool::Clone | Tool::Camera) => tool,
            _ if modifiers.alt => Tool::Eyedropper,
            tool => tool,
        }
    }

    /// Whether painting shifts the colours that are there rather than painting over them.
    fn shifts(&self) -> bool {
        self.prefs.paint_shift && matches!(self.prefs.tool, Tool::Brush | Tool::Fill | Tool::Line | Tool::Rectangle)
    }

    fn ink(&self) -> Ink {
        let color = self.color();
        match self.prefs.tool {
            Tool::Eraser => Ink::Color(TRANSPARENT),
            Tool::Clone => Ink::Clone(self.clone_offset),
            Tool::Noise if color[3] > 0 => Ink::Noise(color, self.prefs.noise),
            _ if self.shifts() => Ink::Shift(self.prefs.shift),
            _ => Ink::Color(color),
        }
    }

    fn brush(&self, within: Option<PixelRect>) -> Brush {
        Brush {
            ink: self.ink(),
            size: match self.prefs.tool {
                Tool::Fill | Tool::Eyedropper | Tool::Select => 1,
                _ => self.prefs.size.min(SkinEditorPrefs::max_size(self.kind)),
            },
            round: self.prefs.round,
            mirror: self.prefs.mirror,
            within,
        }
    }

    fn remember_color(&mut self, cx: &mut Context<Self>) {
        if let Ink::Color(color) | Ink::Noise(color, _) = self.ink() {
            self.change_prefs(cx, |prefs| prefs.remember(color));
        }
    }

    fn fill(&mut self, pixel: (i32, i32), cx: &mut Context<Self>) {
        let (area, ink, mirror) = (self.prefs.fill_area, self.ink(), self.prefs.mirror);
        self.edit(cx, |document| {
            document.begin();
            document.fill(pixel.0, pixel.1, area, ink, mirror);
            document.commit();
        });
        self.remember_color(cx);
    }

    /// Notes where a cloning stroke starts. Says whether there's something to copy, as the first
    /// click is what says from where.
    fn start_cloning(&mut self, at: (i32, i32), choose: bool) -> bool {
        match self.clone_from {
            Some(from) if !choose => {
                self.clone_offset = (from.0 - at.0, from.1 - at.1);
                true
            },
            _ => {
                self.clone_from = Some(at);
                false
            },
        }
    }

    /// Draws a straight line on from where the last stroke ended.
    fn draw_line_to(&mut self, to: (i32, i32), cx: &mut Context<Self>) {
        let Some(from) = self.last_point else {
            return;
        };
        let within = self.kept_to(to, cx);
        let brush = self.brush(within);
        self.settle(cx);
        self.edit(cx, |document| {
            document.begin();
            document.paint_line(from, to, &brush);
            document.commit();
        });
        self.last_point = Some(to);
        self.remember_color(cx);
    }

    fn draw_shape(&mut self, from: (i32, i32), to: (i32, i32), even: bool, cx: &mut Context<Self>) {
        let on_model = match &self.drag {
            Some(Drag::Shape { on_model, .. }) => *on_model,
            _ => None,
        };
        let brush = self.brush(on_model);
        let is_line = self.prefs.tool == Tool::Line;
        let filled = self.prefs.fill_rectangles;
        let to = match (even, is_line) {
            (false, _) => to,
            (true, true) => straighten(from, to),
            (true, false) => square(from, to),
        };
        self.edit(cx, |document| {
            document.restart();
            if is_line {
                document.paint_line(from, to, &brush);
            } else {
                document.paint_rect(from, to, filled, &brush);
            }
        });
    }

    fn pick_color(&mut self, pixel: (i32, i32), window: &mut Window, cx: &mut Context<Self>) {
        let Some(color) = self.shown.pixels.get(pixel.0, pixel.1) else {
            return;
        };
        if color[3] > 0 || self.document(cx).layout().face_at(pixel.0, pixel.1).is_some() {
            self.take_color(color, window, cx);
        }
    }

    // Selections

    /// Lifts what's selected off the skin, leaving nothing behind unless it's to be copied.
    fn lift(&mut self, copy: bool, cx: &mut Context<Self>) -> bool {
        if self.floating.is_some() && !copy {
            return true;
        }
        self.settle(cx);
        let Some(selection) = self.selection else {
            return false;
        };
        let clip = self.document(cx).copy(selection);
        self.edit(cx, |document| document.begin());
        self.floating = Some(Floating {
            clip,
            cut: (!copy).then_some(selection),
            at: (selection.x, selection.y),
        });
        true
    }

    /// Draws the lifted piece where it is now.
    fn place(&mut self, cx: &mut Context<Self>) {
        let Some(floating) = self.floating.take() else {
            return;
        };
        self.edit(cx, |document| {
            document.restart();
            if let Some(cut) = floating.cut {
                document.clear(cut);
            }
            document.stamp(floating.at.0, floating.at.1, &floating.clip);
        });
        self.selection = Some(PixelRect {
            x: floating.at.0,
            y: floating.at.1,
            width: floating.clip.width,
            height: floating.clip.height,
        });
        self.floating = Some(floating);
    }

    fn nudge(&mut self, by: (i32, i32), cx: &mut Context<Self>) {
        if self.lift(false, cx)
            && let Some(floating) = &mut self.floating
        {
            floating.at = (floating.at.0 + by.0, floating.at.1 + by.1);
            self.place(cx);
        }
    }

    fn flip_selection(&mut self, horizontally: bool, cx: &mut Context<Self>) {
        if self.lift(false, cx)
            && let Some(floating) = &mut self.floating
        {
            floating.clip = floating.clip.flipped(horizontally);
            self.place(cx);
        }
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        if let Some(selection) = self.selection {
            self.settle(cx);
            self.clipboard = Some((self.document(cx).copy(selection), (selection.x, selection.y)));
        }
    }

    fn clear_selection(&mut self, cx: &mut Context<Self>) {
        self.settle(cx);
        if let Some(selection) = self.selection {
            self.edit(cx, |document| {
                document.begin();
                document.clear(selection);
                document.commit();
            });
        }
    }

    fn paste(&mut self, cx: &mut Context<Self>) {
        if let Some((clip, at)) = self.clipboard.clone() {
            self.settle(cx);
            self.change_prefs(cx, |prefs| prefs.tool = Tool::Select);
            self.edit(cx, |document| document.begin());
            self.floating = Some(Floating { clip, cut: None, at });
            self.place(cx);
        }
    }

    fn select_all(&mut self, cx: &mut Context<Self>) {
        self.settle(cx);
        self.change_prefs(cx, |prefs| prefs.tool = Tool::Select);
        let (width, height) = self.document(cx).canvas().size();
        self.selection = Some(PixelRect::between((0, 0), (width - 1, height - 1)));
    }

    // Adjusting colours

    fn start_adjusting(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settle(cx);
        for slider in &self.sliders.adjust {
            slider.update(cx, |slider, cx| slider.set_value(0.0, window, cx));
        }
        self.edit(cx, |document| document.begin());
        self.adjusting = Some(Adjustment::default());
    }

    fn adjust(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Adjustment)) {
        if let Some(adjustment) = &mut self.adjusting {
            change(adjustment);
            let (adjustment, selection) = (*adjustment, self.selection);
            self.edit(cx, |document| document.adjust(adjustment, selection));
        }
    }

    fn cancel_adjusting(&mut self, cx: &mut Context<Self>) {
        if self.adjusting.take().is_some() {
            self.edit(cx, |document| document.cancel());
        }
    }

    // Undo

    fn undo(&mut self, cx: &mut Context<Self>) {
        self.settle(cx);
        self.edit(cx, |document| document.undo());
    }

    fn redo(&mut self, cx: &mut Context<Self>) {
        self.settle(cx);
        self.edit(cx, |document| document.redo());
    }

    // The flat skin

    fn placement(&self, cx: &App) -> Placement {
        Placement::new(self.texture_bounds.get(), self.document(cx).layout(), self.zoom, self.pan)
    }

    fn texture_zoom(&self, cx: &App) -> f32 {
        self.zoom
            .unwrap_or_else(|| fitting_zoom(self.texture_bounds.get(), self.document(cx).layout()))
    }

    /// Zooms in or out a step, keeping what's at `around` where it is.
    fn zoom_texture(&mut self, closer: bool, around: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        let bounds = self.texture_bounds.get();
        let zoom = self.texture_zoom(cx);
        let next = next_zoom(zoom, closer, self.document(cx).layout());
        let from_middle = around.unwrap_or_else(|| bounds.center()) - bounds.center();
        self.pan = from_middle - (from_middle - self.pan) * (next / zoom);
        self.zoom = Some(next);
        cx.notify();
    }

    /// Whether a press moves the view rather than using the tool in hand.
    fn is_panning(&self, event: &MouseDownEvent) -> bool {
        event.button != MouseButton::Left || event.modifiers.shift || self.space_held
    }

    fn start_panning(&mut self, panel: Panel, event: &MouseDownEvent, pixel: Option<(i32, i32)>) {
        let draws = event.button == MouseButton::Left && !self.space_held;
        let draws = draws && matches!(self.prefs.tool, Tool::Brush | Tool::Noise | Tool::Eraser);
        self.drag = Some(Drag::Pan {
            panel,
            last: event.position,
            line_to: pixel.filter(|_| draws),
        });
    }

    fn texture_mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
        cx.notify();
        let pixel = self.placement(cx).pixel_at(event.position);
        let tool = self.tool(&event.modifiers);
        if tool == Tool::Camera || event.modifiers.secondary() || self.is_panning(event) {
            self.start_panning(Panel::Texture, event, Some(pixel));
            return;
        }
        if tool == Tool::Select {
            if self.selection.is_some_and(|selection| selection.contains(pixel.0, pixel.1))
                && self.lift(event.modifiers.alt, cx)
                && let Some(floating) = &self.floating
            {
                self.drag = Some(Drag::MoveSelection {
                    from: pixel,
                    start: floating.at,
                });
            } else {
                self.settle(cx);
                self.selection = None;
                self.drag = Some(Drag::Select { from: pixel });
            }
            return;
        }

        self.settle(cx);
        match tool {
            Tool::Eyedropper => {
                self.pick_color(pixel, window, cx);
                self.drag = Some(Drag::Pick { on_model: false });
            },
            Tool::Clone if !self.start_cloning(pixel, event.modifiers.alt) => {},
            Tool::Fill => self.fill(pixel, cx),
            Tool::Line | Tool::Rectangle => {
                self.edit(cx, |document| document.begin());
                self.drag = Some(Drag::Shape {
                    from: pixel,
                    on_model: None,
                });
                self.draw_shape(pixel, pixel, false, cx);
            },
            _ => {
                let within = self.kept_to(pixel, cx);
                let brush = self.brush(within);
                self.edit(cx, |document| {
                    document.begin();
                    document.paint(pixel.0, pixel.1, &brush);
                });
                self.drag = Some(Drag::Stroke { last: pixel, within });
            },
        }
    }

    // The player

    /// The parts that aren't drawn on the player.
    fn unseen_parts(&self) -> Vec<BodyPartType> {
        let mut parts = Vec::new();
        if self.kind != Kind::Skin && !self.show_player {
            parts.extend(BodyPartType::LIMBS.iter().flat_map(|(base, overlay)| [*base, *overlay]));
        }
        if self.kind == Kind::Ears {
            return parts;
        }
        if self.kind == Kind::Cape {
            if !self.show_body {
                parts.extend([BodyPartType::Cape, BodyPartType::Elytra]);
            }
            if !self.show_overlay {
                parts.extend([BodyPartType::CapeOverlay, BodyPartType::ElytraOverlay]);
            }
            return parts;
        }
        let is_hidden = |limb: &BodyPartType| self.hidden_limbs.contains(limb);
        for (base, overlay) in BodyPartType::LIMBS {
            if !self.show_body || is_hidden(&base) {
                parts.push(base);
            }
            if !self.show_overlay || is_hidden(&base) {
                parts.push(overlay);
            }
        }
        parts
    }

    /// Shows or hides the body or its overlay. What's being painted on is always there.
    fn toggle_layer_kind(&mut self, overlay: bool, cx: &mut Context<Self>) {
        let shown = if overlay {
            &mut self.show_overlay
        } else {
            &mut self.show_body
        };
        *shown = !*shown;
        if !*shown && self.paint_overlay == overlay {
            self.paint_on(!overlay, cx);
        }
        self.hover = None;
        cx.notify();
    }

    fn paint_on(&mut self, overlay: bool, cx: &mut Context<Self>) {
        if self.kind == Kind::Ears {
            // Nothing is worn over them
            return;
        }
        self.paint_overlay = overlay;
        if self.kind == Kind::Cape {
            self.act(cx, |document| document.select_sheet(if overlay { OVERLAY } else { CAPE }));
        }
        *(if overlay {
            &mut self.show_overlay
        } else {
            &mut self.show_body
        }) = true;
        self.hover = None;
        cx.notify();
    }

    fn toggle_panel(&mut self, panel: Panel, cx: &mut Context<Self>) {
        self.hover = None;
        self.change_prefs(cx, |prefs| {
            match panel {
                Panel::Model => prefs.show_model ^= true,
                Panel::Texture => prefs.show_texture ^= true,
                Panel::Reference => prefs.show_reference ^= true,
            }
            // There's always something to paint on
            if !prefs.show_model && !prefs.show_texture {
                prefs.show_texture = panel == Panel::Model;
                prefs.show_model = panel != Panel::Model;
            }
        });
    }

    fn hit_on_model(&self, position: Point<Pixels>, hidden: &[BodyPartType], cx: &App) -> Option<SkinHit> {
        let bounds = self.model_bounds.get();
        let model = self.model.read(cx);
        let at = position - bounds.origin;
        let worn = model.drawn_cape.as_ref().map(|cape| WornCape {
            wings: model.wings,
            overlay: cape.overlay.is_some(),
            see_through: cape.see_through,
            scale: self.document(cx).canvas().scale() as u32,
        });
        let ears = model.ears.as_ref().map(|ears| ears.width() / ears::WIDTH);
        SkinProjection::new(
            model.variant,
            worn,
            ears,
            bounds.size.width.as_f32() as f64,
            bounds.size.height.as_f32() as f64,
            model.yaw,
            model.pitch,
            model.animation,
            &model.pose,
            model.offset,
            self.model_zoom,
            hidden,
        )
        .pick(at.x.as_f32() as f64, at.y.as_f32() as f64)
    }

    /// What drawing here on the player would draw on. The overlay isn't in the way of what it's
    /// worn over, but the player is in the way of the cape and the ears.
    fn paintable_at(&self, position: Point<Pixels>, cx: &App) -> Option<SkinHit> {
        let mut hidden = self.unseen_parts();
        match self.kind {
            Kind::Skin => {
                let other = |limb: &(BodyPartType, BodyPartType)| if self.paint_overlay { limb.0 } else { limb.1 };
                hidden.extend(BodyPartType::LIMBS.iter().map(other));
            },
            Kind::Cape if self.paint_overlay => hidden.extend([BodyPartType::Cape, BodyPartType::Elytra]),
            Kind::Cape => hidden.extend([BodyPartType::CapeOverlay, BodyPartType::ElytraOverlay]),
            // There's hardly ever anything on the hat where it reaches past the head
            Kind::Ears => hidden.push(BodyPartType::HeadOverlay),
        }
        self.hit_on_model(position, &hidden, cx).filter(|hit| self.is_drawn(hit.part))
    }

    /// Whether this is on the picture that's being drawn, rather than something it's worn with.
    fn is_drawn(&self, part: BodyPartType) -> bool {
        match self.kind {
            Kind::Skin => part.is_base() || part.is_overlay(),
            Kind::Cape => part.is_cape(),
            Kind::Ears => part == BodyPartType::Ears,
        }
    }

    fn hover_on_model(&self, position: Point<Pixels>, cx: &App) -> Option<Hover> {
        let hit = self.paintable_at(position, cx)?;
        let covered = !self.paint_overlay
            && self.hit_on_model(position, &self.unseen_parts(), cx).is_some_and(|front| {
                (front.part.is_overlay() || front.part.is_cape_overlay()) && self.color_of(&front, cx)[3] > 0
            });
        Some(Hover::Model { hit, covered })
    }

    /// The colour the player has there.
    fn color_of(&self, hit: &SkinHit, cx: &App) -> Rgba {
        let (x, y) = hit.pixel;
        if self.kind == Kind::Skin || hit.part == BodyPartType::Ears {
            return self.shown.pixels.get(x as i32, y as i32).unwrap_or(TRANSPARENT);
        }
        let cape = self.model.read(cx).drawn_cape.as_ref();
        let picture = match hit.part {
            part if part.is_cape_overlay() => cape.and_then(|cape| cape.overlay.as_ref()),
            part if part.is_cape() => cape.map(|cape| &cape.cape),
            _ => None,
        };
        picture
            .and_then(|picture| picture.get_pixel_checked(x, y))
            .map_or(TRANSPARENT, |pixel| pixel.0)
    }

    /// The face a stroke that starts here can't leave.
    fn kept_to(&self, pixel: (i32, i32), cx: &App) -> Option<PixelRect> {
        self.face_of(pixel, cx).map(|face| face.rect).filter(|_| self.prefs.stay_on_face)
    }

    fn pick_on_model(&mut self, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        // What's empty is seen through, so the colour is that of what's behind it
        let mut hidden = self.unseen_parts();
        let mut nearest = None;
        while let Some(hit) = self.hit_on_model(position, &hidden, cx) {
            let is_drawn = self.is_drawn(hit.part);
            let color = self.color_of(&hit, cx);
            if !is_drawn || color[3] > 0 || hit.part.is_base() {
                nearest = Some(color).filter(|_| is_drawn).or(nearest);
                break;
            }
            nearest = Some(color);
            hidden.push(hit.part);
        }
        if let Some(color) = nearest {
            self.take_color(color, window, cx);
        }
    }

    fn face_of(&self, pixel: (i32, i32), cx: &App) -> Option<Face> {
        self.document(cx).layout().face_at(pixel.0, pixel.1).copied()
    }

    fn model_mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
        cx.notify();
        let tool = self.tool(&event.modifiers);
        let rotates = event.modifiers.secondary() || matches!(tool, Tool::Select | Tool::Camera);
        if !rotates && !self.is_panning(event) && self.playing.is_some() {
            // Otherwise this would draw on another frame than the one that's seen
            self.stop_playing(cx);
            self.wear_cape(cx);
        }
        let hit = self.paintable_at(event.position, cx);
        let pixel = hit.map(|hit| (hit.pixel.0 as i32, hit.pixel.1 as i32));
        if self.is_panning(event) {
            // A line can't go around a corner
            let pixel = pixel.filter(|to| {
                let face = self.face_of(*to, cx).map(|face| face.rect);
                self.last_point.is_some_and(|from| face.is_some_and(|face| face.contains(from.0, from.1)))
            });
            self.start_panning(Panel::Model, event, pixel);
            return;
        }
        let Some(pixel) = pixel.filter(|_| !rotates) else {
            self.hover = None;
            self.drag = Some(Drag::Rotate { last: event.position });
            return;
        };

        self.settle(cx);
        let face = self.face_of(pixel, cx).map(|face| face.rect);
        match tool {
            Tool::Eyedropper => {
                self.pick_on_model(event.position, window, cx);
                self.drag = Some(Drag::Pick { on_model: true });
            },
            Tool::Clone if !self.start_cloning(pixel, event.modifiers.alt) => {},
            Tool::Fill => self.fill(pixel, cx),
            Tool::Line | Tool::Rectangle => {
                self.edit(cx, |document| document.begin());
                self.drag = Some(Drag::Shape {
                    from: pixel,
                    on_model: face,
                });
                self.draw_shape(pixel, pixel, false, cx);
            },
            _ => {
                let brush = self.brush(face);
                self.edit(cx, |document| {
                    document.begin();
                    document.paint(pixel.0, pixel.1, &brush);
                });
                self.drag = Some(Drag::ModelStroke {
                    position: event.position,
                    last: Some(pixel),
                    within: self.kept_to(pixel, cx),
                });
            },
        }
    }

    /// Draws along the way the mouse went over the player, which may go over several of its parts.
    fn stroke_model(
        &mut self,
        from: Point<Pixels>,
        to: Point<Pixels>,
        mut last: Option<(i32, i32)>,
        within: Option<PixelRect>,
        cx: &mut Context<Self>,
    ) -> Option<(i32, i32)> {
        let way = to - from;
        let steps = (way.magnitude() / 2.0).ceil().clamp(1.0, 400.0) as i32;
        for step in 1..=steps {
            let position = from + way * (step as f32 / steps as f32);
            let hit = self.paintable_at(position, cx);
            let pixel = hit
                .map(|hit| (hit.pixel.0 as i32, hit.pixel.1 as i32))
                .filter(|pixel| within.is_none_or(|within| within.contains(pixel.0, pixel.1)));
            if let Some(pixel) = pixel
                && last != Some(pixel)
            {
                let face = self.face_of(pixel, cx).map(|face| face.rect);
                let brush = self.brush(face);
                self.edit(cx, |document| document.paint(pixel.0, pixel.1, &brush));
            }
            last = pixel;
        }
        last
    }

    fn turn_model(&mut self, yaw: f64, pitch: f64, cx: &mut Context<Self>) {
        self.model.update(cx, |model, cx| {
            model.yaw = yaw;
            model.pitch = pitch;
            cx.notify();
        });
    }

    fn reset_model_view(&mut self, cx: &mut Context<Self>) {
        let (yaw, offset) = first_view(self.kind);
        self.fits_view = self.kind == Kind::Ears;
        self.model_zoom = if self.kind == Kind::Cape { CAPE_ZOOM } else { 1.0 };
        self.model.update(cx, |model, _| model.offset = offset);
        self.turn_model(yaw, DEFAULT_PITCH, cx);
        cx.notify();
    }

    fn zoom_model(&mut self, steps: f64, around: Point<Pixels>, cx: &mut Context<Self>) {
        let bounds = self.model_bounds.get();
        let scale = |zoom| model_scale(bounds.size.width.as_f32() as f64, bounds.size.height.as_f32() as f64, zoom);
        let next = (self.model_zoom * 1.15_f64.powf(steps)).clamp(*MODEL_ZOOM.start(), *MODEL_ZOOM.end());
        let moved = 1.0 / scale(next) - 1.0 / scale(self.model_zoom);
        let from_middle = around - bounds.center();
        self.model.update(cx, |model, cx| {
            model.offset.0 += from_middle.x.as_f32() as f64 * moved;
            model.offset.1 += from_middle.y.as_f32() as f64 * moved;
            cx.notify();
        });
        self.model_zoom = next;
        self.fits_view = false;
        self.hover = None;
        cx.notify();
    }

    // The mouse, once a button is down or while none is

    fn mouse_moved(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.drag.is_some() && event.pressed_button.is_none() {
            // Let go outside the window, where that isn't noticed
            self.finish_drag(cx);
        }
        let position = event.position;
        let Some(mut drag) = self.drag.clone() else {
            self.update_hover(position, cx);
            return;
        };
        cx.notify();
        match &mut drag {
            Drag::Stroke { last, within } => {
                let pixel = self.placement(cx).pixel_at(position);
                let brush = self.brush(*within);
                self.edit(cx, |document| document.paint_line(*last, pixel, &brush));
                *last = pixel;
                self.hover = Some(Hover::Texture(pixel));
            },
            Drag::ModelStroke {
                position: from,
                last,
                within,
            } => {
                *last = self.stroke_model(*from, position, *last, *within, cx);
                *from = position;
                self.hover = self.hover_on_model(position, cx);
            },
            Drag::Shape { from, on_model } => {
                let to = match on_model {
                    None => Some(self.placement(cx).pixel_at(position)),
                    Some(face) => self
                        .paintable_at(position, cx)
                        .map(|hit| (hit.pixel.0 as i32, hit.pixel.1 as i32))
                        .filter(|pixel| face.contains(pixel.0, pixel.1)),
                };
                if let Some(to) = to {
                    self.draw_shape(*from, to, event.modifiers.shift, cx);
                    self.hover = on_model.is_none().then_some(Hover::Texture(to));
                }
            },
            Drag::Pick { on_model } => {
                if *on_model {
                    self.pick_on_model(position, window, cx);
                } else {
                    let pixel = self.placement(cx).pixel_at(position);
                    self.pick_color(pixel, window, cx);
                }
            },
            Drag::Select { from } => {
                let pixel = self.placement(cx).pixel_at(position);
                if pixel != *from || self.selection.is_some() {
                    let canvas = self.document(cx).canvas();
                    self.selection = PixelRect::between(*from, pixel).on(canvas);
                }
                self.hover = Some(Hover::Texture(pixel));
            },
            Drag::MoveSelection { from, start } => {
                let pixel = self.placement(cx).pixel_at(position);
                let at = (start.0 + pixel.0 - from.0, start.1 + pixel.1 - from.1);
                if let Some(floating) = &mut self.floating
                    && floating.at != at
                {
                    floating.at = at;
                    self.place(cx);
                }
            },
            Drag::Pan { panel, last, line_to } => {
                let moved = position - *last;
                if line_to.is_some() && moved.magnitude() < 4.0 {
                    return;
                }
                *line_to = None;
                self.pan(*panel, moved, cx);
                *last = position;
            },
            Drag::Rotate { last } => {
                let moved = position - *last;
                let model = self.model.read(cx);
                let yaw = (model.yaw + moved.x.as_f32() as f64 * 0.5 + 180.0).rem_euclid(360.0) - 180.0;
                let pitch = (model.pitch + moved.y.as_f32() as f64 * 0.5).clamp(-90.0, 90.0);
                self.turn_model(yaw, pitch, cx);
                *last = position;
            },
            Drag::PickReference => self.pick_from_reference(position, window, cx),
            Drag::Saturation | Drag::Hue | Drag::Alpha => self.drag_color(&drag.clone(), position, window, cx),
        }
        self.drag = Some(drag);
    }

    fn pan(&mut self, panel: Panel, moved: Point<Pixels>, cx: &mut Context<Self>) {
        match panel {
            Panel::Texture => {
                self.zoom = Some(self.texture_zoom(cx));
                self.pan += moved;
            },
            Panel::Reference => self.reference.pan += moved,
            Panel::Model => {
                self.fits_view = false;
                let size = self.model_bounds.get().size;
                let scale = model_scale(size.width.as_f32() as f64, size.height.as_f32() as f64, self.model_zoom);
                self.model.update(cx, |model, cx| {
                    model.offset.0 += moved.x.as_f32() as f64 / scale;
                    model.offset.1 += moved.y.as_f32() as f64 / scale;
                    cx.notify();
                });
            },
        }
    }

    fn update_hover(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let over = [
            (Panel::Model, self.prefs.show_model, &self.model_bounds),
            (Panel::Texture, self.prefs.show_texture, &self.texture_bounds),
            (Panel::Reference, self.prefs.show_reference, &self.reference_bounds),
        ]
        .into_iter()
        .find(|(_, shown, bounds)| *shown && bounds.get().contains(&position))
        .map(|(panel, ..)| panel);
        self.hovered_panel = over.or(self.hovered_panel);
        let hover = match over {
            Some(Panel::Model) => self.hover_on_model(position, cx),
            Some(Panel::Texture) => Some(Hover::Texture(self.placement(cx).pixel_at(position))),
            Some(Panel::Reference) => self.reference_color_at(position, cx).map(Hover::Reference),
            None => None,
        };
        if hover != self.hover {
            self.hover = hover;
            cx.notify();
        }
    }

    fn finish_drag(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = self.drag.take() else {
            return;
        };
        cx.notify();
        match drag {
            Drag::Stroke { last, .. } => {
                self.edit(cx, |document| document.commit());
                self.last_point = Some(last);
                self.remember_color(cx);
            },
            Drag::ModelStroke { last, .. } => {
                self.edit(cx, |document| document.commit());
                self.last_point = last;
                self.remember_color(cx);
            },
            Drag::Shape { .. } => {
                self.edit(cx, |document| document.commit());
                self.remember_color(cx);
            },
            Drag::Pan { line_to: Some(to), .. } => self.draw_line_to(to, cx),
            _ => {},
        }
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // Typing in one of the fields isn't meant for the drawing
        if !self.focus.is_focused(window) {
            return;
        }
        // A half-drawn stroke is finished before anything else is done to it
        if self.drag.is_some() {
            cx.stop_propagation();
            return;
        }
        if let Some(action) = self.prefs.shortcuts.action(&event.keystroke) {
            self.perform(action, window, cx);
            cx.notify();
            cx.stop_propagation();
            return;
        }

        let modifiers = event.keystroke.modifiers;
        let far = if modifiers.shift { 4 } else { 1 };
        match event.keystroke.key.as_str() {
            "a" if modifiers.secondary() => self.select_all(cx),
            "c" if modifiers.secondary() => self.copy(cx),
            "x" if modifiers.secondary() => {
                self.copy(cx);
                self.clear_selection(cx);
            },
            "v" if modifiers.secondary() && self.clipboard.is_some() => self.paste(cx),
            "v" if modifiers.secondary() => self.paste_reference(window, cx),
            _ if modifiers.platform || modifiers.control || modifiers.alt => return,
            "delete" | "backspace" => self.clear_selection(cx),
            "left" => self.nudge((-far, 0), cx),
            "right" => self.nudge((far, 0), cx),
            "up" => self.nudge((0, -far), cx),
            "down" => self.nudge((0, far), cx),
            "escape" => {
                if self.adjusting.is_some() {
                    self.cancel_adjusting(cx);
                } else {
                    self.settle(cx);
                    self.selection = None;
                    self.clone_from = None;
                }
            },
            "space" => self.space_held = true,
            _ => return,
        }
        cx.notify();
        cx.stop_propagation();
    }

    fn perform(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        match action {
            Action::SmallerBrush => self.set_size(self.prefs.size - 1, window, cx),
            Action::LargerBrush => self.set_size(self.prefs.size + 1, window, cx),
            Action::OtherLayer => self.paint_on(!self.paint_overlay, cx),
            Action::Mirror => self.change_prefs(cx, |prefs| prefs.mirror ^= true),
            Action::StayOnFace => self.change_prefs(cx, |prefs| prefs.stay_on_face ^= true),
            Action::PaintWith => self.change_prefs(cx, |prefs| prefs.paint_shift ^= true),
            Action::OtherColor => self.use_color(!self.second_color, window, cx),
            Action::ZoomIn => self.zoom_view(true, cx),
            Action::ZoomOut => self.zoom_view(false, cx),
            Action::ResetView => self.reset_views(cx),
            Action::Grid => self.change_prefs(cx, |prefs| prefs.grid ^= true),
            Action::Lighting => self.change_prefs(cx, |prefs| prefs.lighting ^= true),
            Action::Model => self.toggle_panel(Panel::Model, cx),
            Action::Texture => self.toggle_panel(Panel::Texture, cx),
            Action::Reference => self.toggle_panel(Panel::Reference, cx),
            Action::Fullscreen => window.toggle_fullscreen(),
            Action::Compare => {
                self.settle(cx);
                self.comparing = true;
            },
            Action::PreviousFrame => self.step_frame(false, cx),
            Action::NextFrame => self.step_frame(true, cx),
            Action::DuplicateFrame => self.duplicate_frame(cx),
            Action::PlayFrames => self.toggle_playing(cx),
            Action::Undo => self.undo(cx),
            Action::Redo => self.redo(cx),
            Action::Save => self.save(false, window, cx),
            Action::SaveAs => self.save_new(window, cx),
            Action::Shortcuts => self.open_shortcuts(window, cx),
            Action::Brush
            | Action::Noise
            | Action::Fill
            | Action::Clone
            | Action::Eraser
            | Action::Eyedropper
            | Action::Line
            | Action::Rectangle
            | Action::Select
            | Action::Camera => {
                if let Some(tool) = action.tool() {
                    self.set_tool(tool, cx);
                }
            },
        }
    }

    /// Zooms the view the mouse is over, or was last.
    fn zoom_view(&mut self, closer: bool, cx: &mut Context<Self>) {
        let on_texture = self.hovered_panel == Some(Panel::Texture) || !self.prefs.show_model;
        if on_texture && self.prefs.show_texture {
            self.zoom_texture(closer, None, cx);
        } else {
            let middle = self.model_bounds.get().center();
            self.zoom_model(if closer { 1.0 } else { -1.0 }, middle, cx);
        }
    }

    fn reset_views(&mut self, cx: &mut Context<Self>) {
        self.fit_texture(cx);
        self.reset_model_view(cx);
        self.reference = Default::default();
    }

    fn fit_texture(&mut self, cx: &mut Context<Self>) {
        self.zoom = None;
        self.pan = Default::default();
        cx.notify();
    }

    fn set_size(&mut self, size: i32, window: &mut Window, cx: &mut Context<Self>) {
        let size = size.clamp(1, SkinEditorPrefs::max_size(self.kind));
        self.change_prefs(cx, |prefs| prefs.size = size);
        self.sliders.size.update(cx, |slider, cx| slider.set_value(size as f32, window, cx));
    }

    // Opening and saving

    /// Starts on another drawing, first making sure that doesn't lose this one.
    fn load(&mut self, session: Session, window: &mut Window, cx: &mut Context<Self>) {
        self.settle(cx);
        let page = cx.entity().downgrade();
        let session = Cell::new(Some(session));
        let kind = self.kind;
        let start = move |window: &mut Window, cx: &mut App| {
            let Some(session) = session.take() else {
                return;
            };
            skin_editor::open(session, cx);
            _ = page.update(cx, |page, cx| {
                if let Some(session) = skin_editor::session(kind, cx) {
                    // Everything about the view belongs to the drawing it was for
                    *page = Self::new(session, &page.data.clone(), window, cx);
                    cx.notify();
                }
            });
        };
        // It goes ahead at once when there's nothing to lose, but can't replace the page while that's
        // the one calling this
        window.defer(cx, move |window, cx| skin_editor::when_discardable(kind, window, cx, start));
    }

    fn load_file(&mut self, path: Arc<Path>, window: &mut Window, cx: &mut Context<Self>) {
        let mut bytes = std::fs::read(&path).unwrap_or_default();
        let document = match self.kind {
            Kind::Skin => crate::skin_renderer::determine_skin_variant(&bytes)
                .and_then(|variant| Document::from_png(&bytes, variant)),
            Kind::Cape => {
                let Some(cape) = cape_library::from_file(&bytes) else {
                    // Any other picture is something to put on a cape
                    self.import(bytes, false, window, cx);
                    return;
                };
                bytes = cape.into_owned();
                Cape::read(&bytes).map(|cape| Document::from_cape(&cape))
            },
            Kind::Ears => ears::read(&bytes).map(|ears| Document::from_ears(&ears)),
        };
        match document {
            Some(document) => {
                let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
                self.load(Session::new(document, name.into(), Some(UniqueBytes::new(&bytes))), window, cx);
            },
            None => {
                let message = match self.kind {
                    Kind::Skin => t::skins::editor::not_a_skin(),
                    Kind::Cape => t::capes::editor::not_a_cape(),
                    Kind::Ears => t::capes::ears::none_selected(),
                };
                window.push_notification(Notification::error(message).autohide(false), cx);
            },
        }
    }

    fn open_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(
                match self.kind {
                    Kind::Skin => t::skins::select_skin(),
                    Kind::Cape => t::capes::editor::select_cape(),
                    Kind::Ears => t::capes::ears::select(),
                }
                .into(),
            ),
        });
        cx.spawn_in(window, async move |page, cx| {
            if let Ok(Ok(Some(paths))) = picked.await
                && let Some(path) = paths.into_iter().next()
            {
                _ = page.update_in(cx, |page, window, cx| page.load_file(path.into(), window, cx));
            }
        })
        .detach();
    }

    fn export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settle(cx);
        let user_dirs = directories::UserDirs::new();
        let folder = user_dirs
            .as_ref()
            .and_then(|dirs| dirs.picture_dir().or(dirs.desktop_dir()))
            .unwrap_or(Path::new("."));
        let picked = cx.prompt_for_new_path(folder, Some(&format!("{}.png", self.session.read(cx).name)));
        let png = self.document(cx).to_png();
        cx.spawn_in(window, async move |_, cx| {
            let Ok(Ok(Some(mut path))) = picked.await else {
                return;
            };
            if path.extension().is_none() {
                path.set_extension("png");
            }
            let result = std::fs::write(&path, png);
            _ = cx.update(|window, cx| {
                let notification = match result {
                    Ok(()) => {
                        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
                        Notification::success(t::skins::editor::exported(&name))
                    },
                    Err(error) => {
                        Notification::error(t::skins::editor::save_failed(&error.to_string())).autohide(false)
                    },
                };
                window.push_notification(notification, cx);
            });
        })
        .detach();
    }

    /// Saves to the library, as a file of its own the first time and over that from then on.
    fn save(&mut self, then_use: bool, window: &mut Window, cx: &mut Context<Self>) {
        let session = self.session.read(cx);
        let name = session.name.trim();
        let name = if name.is_empty() {
            skin_editor::default_name(self.kind)
        } else {
            name
        };
        let destination = match &session.file {
            // Another name makes it another skin
            Some(file) if file.trim_end_matches(".png") == name => SkinDestination::File { name: file.clone() },
            _ => SkinDestination::New { name: name.into() },
        };
        self.save_as(destination, then_use, window, cx);
    }

    /// Saves another copy, leaving the file it was saved as before alone.
    fn save_new(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.session.update(cx, |session, _| session.file = None);
        self.save(false, window, cx);
    }

    fn save_as(&mut self, destination: SkinDestination, then_use: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        self.settle(cx);
        let document = self.document(cx);
        let (state, baseline) = (document.state_id(), document.snapshot());
        let (result, saved) = tokio::sync::oneshot::channel();
        self.saving = true;
        let kind = self.kind;
        let variant = (kind == Kind::Skin).then(|| document.variant());
        let written = match kind {
            Kind::Skin => {
                let skin = UniqueBytes::new(&document.to_png());
                self.data.backend_handle.send(MessageToBackend::SaveToSkinLibrary {
                    skin: skin.clone(),
                    destination,
                    result,
                });
                Task::ready(skin)
            },
            Kind::Cape => {
                let (cape, folder) = (document.to_cape(), cape_library::folder(cx));
                cx.background_executor().spawn(async move {
                    let png = cape.to_png();
                    _ = result.send(
                        cape_library::save(&folder, &png, &destination).map_err(|error| error.to_string().into()),
                    );
                    UniqueBytes::new(&png)
                })
            },
            Kind::Ears => {
                let png = document.to_png();
                let saved = cape_library::save(&cape_library::ears_folder(cx), &png, &destination);
                _ = result.send(saved.map_err(|error| error.to_string().into()));
                Task::ready(UniqueBytes::new(&png))
            },
        };
        cx.notify();

        let session = self.session.clone();
        let name = session.read(cx).name.clone();
        cx.spawn_in(window, async move |page, cx| {
            let saved = saved.await.unwrap_or_else(|_| Err("".into()));
            let source = written.await;
            _ = page.update_in(cx, |page, window, cx| {
                page.saving = false;
                // It may have been given another name, if that one was taken
                if let Ok(file) = &saved
                    && page.session == session
                    && session.read(cx).name == name
                {
                    let name = SharedString::from(file.trim_end_matches(".png").to_owned());
                    session.update(cx, |session, _| session.name = name.clone());
                    page.name_input.update(cx, |input, cx| input.set_value(name, window, cx));
                }
                cx.notify();
            });
            _ = cx.update(|window, cx| match saved {
                Ok(file) => {
                    let (message, kept) = match kind {
                        Kind::Skin => (t::skins::editor::saved(&file), None),
                        Kind::Cape => (t::capes::editor::saved(&file), Some(Kept::Cape(file.clone()))),
                        Kind::Ears => (t::capes::ears::editor::saved(&file), Some(Kept::Ears(file.clone()))),
                    };
                    window.push_notification(Notification::success(message), cx);
                    if kept.is_some() {
                        cx.set_global(LastSaved(kept));
                    }
                    session.update(cx, |session, cx| {
                        session.document.mark_saved(state);
                        session.baseline = baseline;
                        session.file = Some(file);
                        session.source = Some(source.clone());
                        cx.notify();
                    });
                    if let Some(variant) = variant.filter(|_| then_use) {
                        skin_editor::select_on_skins_page(source, variant, cx);
                        crate::root::switch_page(PageType::Skins, &[], window, cx);
                    }
                },
                Err(error) => {
                    let error = Notification::error(t::skins::editor::save_failed(&error)).autohide(false);
                    window.push_notification(error, cx);
                },
            });
        })
        .detach();
    }

    // The views

    /// The pixels that would be painted where the mouse is.
    fn brush_pixels(&self, cx: &App) -> FxHashSet<(i32, i32)> {
        let Some((x, y)) = self.hover.as_ref().and_then(Hover::pixel) else {
            return Default::default();
        };
        if matches!(self.prefs.tool, Tool::Select | Tool::Camera) {
            return Default::default();
        }
        let document = self.document(cx);
        let on_model = matches!(self.hover, Some(Hover::Model { .. }));
        let within = document
            .layout()
            .face_at(x, y)
            .filter(|_| on_model || self.prefs.stay_on_face)
            .map(|face| face.rect);
        document.footprint(x, y, &self.brush(within)).into_iter().collect()
    }

    /// The edges of the brush on the player, from the top left of the view.
    fn brush_on_model(&self, cx: &App) -> Vec<[(f64, f64); 2]> {
        let Some(Hover::Model { hit, .. }) = &self.hover else {
            return Vec::new();
        };
        let at = (hit.pixel.0 as i32, hit.pixel.1 as i32);
        let Some(face) = self.document(cx).layout().face_at(at.0, at.1).map(|face| face.rect) else {
            return Vec::new();
        };
        let mut brush = self.brush_pixels(cx);
        brush.retain(|(x, y)| face.contains(*x, *y));
        if brush.is_empty() {
            brush.insert(at);
        }
        let covered = |x: i32, y: i32| brush.contains(&(x, y));
        let mut edges = Vec::new();
        for &(x, y) in &brush {
            let (across, down) = (x - at.0, y - at.1);
            for (beside, from, to) in [
                ((x, y - 1), (0, 0), (1, 0)),
                ((x + 1, y), (1, 0), (1, 1)),
                ((x, y + 1), (1, 1), (0, 1)),
                ((x - 1, y), (0, 1), (0, 0)),
            ] {
                if !covered(beside.0, beside.1) {
                    edges.push([from, to].map(|(right, below)| hit.corner(across + right, down + below)));
                }
            }
        }
        edges
    }

    fn render_texture(&self, cx: &mut Context<Self>) -> AnyElement {
        let layout = self.document(cx).layout();
        let pixel = self.hover.as_ref().and_then(Hover::pixel);
        let view = TextureView {
            drawn: self.drawn_texture.clone(),
            pixels: self.shown.pixels.clone(),
            under: self.under_texture(cx),
            layout,
            zoom: self.zoom,
            pan: self.pan,
            grid: self.prefs.grid,
            brush: self.brush_pixels(cx),
            hovered_face: pixel.and_then(|(x, y)| layout.face_at(x, y)).map(|face| face.rect),
            selection: self.selection,
            clone_from: self.clone_from.filter(|_| self.prefs.tool == Tool::Clone),
            accent: cx.theme().list_active_border,
            current: match (self.kind, self.paint_overlay) {
                (Kind::Skin, false) => BodyPartType::is_base,
                (Kind::Skin, true) => BodyPartType::is_overlay,
                (Kind::Cape, _) => BodyPartType::is_cape,
                (Kind::Ears, _) => |_| true,
            },
        };
        let bounds = self.texture_bounds.clone();
        let panning = self.space_held || self.prefs.tool == Tool::Camera || matches!(self.drag, Some(Drag::Pan { .. }));
        div()
            .id("skin-texture")
            .relative()
            .size_full()
            .overflow_hidden()
            .cursor(if panning {
                CursorStyle::OpenHand
            } else {
                CursorStyle::Crosshair
            })
            .child(
                canvas(
                    move |area, _, _| bounds.set(area),
                    move |area, _, window, cx| view.paint(area, window, cx),
                )
                .size_full(),
            )
            .on_mouse_down(MouseButton::Left, cx.listener(Self::texture_mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::texture_mouse_down))
            .on_mouse_down(MouseButton::Middle, cx.listener(Self::texture_mouse_down))
            .on_scroll_wheel(cx.listener(|this, event: &ScrollWheelEvent, _, cx| {
                let up = scrolled(event);
                if up != 0.0 {
                    this.zoom_texture(up > 0.0, Some(event.position), cx);
                }
            }))
            .into_any_element()
    }

    fn render_model(&self, cx: &mut Context<Self>) -> AnyElement {
        let outline = self.brush_on_model(cx);
        let style = ModelStyle {
            grid: match (self.kind, self.paint_overlay) {
                _ if !self.prefs.grid => PixelGrid::None,
                (Kind::Skin, false) => PixelGrid::Body,
                (Kind::Skin, true) => PixelGrid::Overlay,
                (Kind::Cape, false) => PixelGrid::Cape,
                (Kind::Cape, true) => PixelGrid::CapeOverlay,
                (Kind::Ears, _) => PixelGrid::Ears,
            },
            unlit: !self.prefs.lighting,
        };
        if self.model.read(cx).style != style {
            self.model.update(cx, |model, _| model.style = style);
        }
        let bounds = self.model_bounds.clone();
        let page = cx.entity().downgrade();
        let cursor = match &self.drag {
            Some(Drag::Rotate { .. } | Drag::Pan { .. }) => CursorStyle::ClosedHand,
            _ if self.space_held || outline.is_empty() => CursorStyle::OpenHand,
            _ => CursorStyle::Crosshair,
        };
        div()
            .id("skin-model")
            .relative()
            .size_full()
            .overflow_hidden()
            .cursor(cursor)
            .child(
                div().absolute().inset_0().child(
                    PlayerModel::new(&self.model)
                        .fill()
                        .zoom(self.model_zoom)
                        .hidden_parts(self.unseen_parts()),
                ),
            )
            .child(
                canvas(
                    move |area, window, _| {
                        if bounds.replace(area).size != area.size {
                            // How close the player is may depend on it
                            window.on_next_frame(move |_, cx| _ = page.update(cx, |_, cx| cx.notify()));
                        }
                    },
                    move |area, _, window, _| {
                        for (width, color) in [(3.0, black()), (1.5, white())] {
                            let mut path = PathBuilder::stroke(px(width));
                            for edge in &outline {
                                let [from, to] = edge.map(|(x, y)| area.origin + point(px(x as f32), px(y as f32)));
                                path.move_to(from);
                                path.line_to(to);
                            }
                            if let Ok(path) = path.build() {
                                window.paint_path(path, color);
                            }
                        }
                    },
                )
                .absolute()
                .inset_0(),
            )
            .on_mouse_down(MouseButton::Left, cx.listener(Self::model_mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::model_mouse_down))
            .on_mouse_down(MouseButton::Middle, cx.listener(Self::model_mouse_down))
            .on_scroll_wheel(cx.listener(|this, event: &ScrollWheelEvent, _, cx| {
                let up = scrolled(event);
                if up != 0.0 {
                    this.zoom_model(up.signum(), event.position, cx);
                }
            }))
            .child(self.render_model_controls(cx))
            .into_any_element()
    }

    /// The player to one side, or else the flat skin, with everything else on the other.
    fn render_views(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let border = cx.theme().border;
        let view = |view: AnyElement| div().flex_1().min_w_0().min_h_0().child(view);
        let (main, mut aside) = if self.prefs.show_model {
            let texture = self.prefs.show_texture.then(|| self.render_texture(cx));
            (self.render_model(cx), Vec::from_iter(texture))
        } else {
            (self.render_texture(cx), Vec::new())
        };
        if self.prefs.show_reference {
            aside.push(self.render_reference(cx));
        }
        h_flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .items_stretch()
            .child(view(main))
            .when(!aside.is_empty(), |this| {
                this.child(v_flex().flex_1().min_w_0().border_l_1().border_color(border).children(
                    aside.into_iter().enumerate().map(|(index, other)| {
                        view(other).w_full().when(index > 0, |this| this.border_t_1().border_color(border))
                    }),
                ))
            })
    }
}

/// Which way the player is turned at first, and how far from the middle they are.
fn first_view(kind: Kind) -> (f64, (f64, f64)) {
    match kind {
        Kind::Skin => (DEFAULT_YAW, (0.0, 0.0)),
        Kind::Cape => (CAPE_YAW, (0.0, 0.0)),
        Kind::Ears => (DEFAULT_YAW, (0.0, EARS_UP)),
    }
}

/// How close the player is for the head and both ears to fill a view of this size.
fn ears_zoom(view: Size<Pixels>) -> f64 {
    let [width, height] = [view.width, view.height].map(|length| length.as_f32().max(1.0) as f64);
    let fitting = (width / EARS_VIEW.0).min(height / EARS_VIEW.1);
    (fitting / model_scale(width, height, 1.0)).clamp(*MODEL_ZOOM.start(), *MODEL_ZOOM.end())
}

/// Which way the wheel was turned, positive for up.
fn scrolled(event: &ScrollWheelEvent) -> f64 {
    match event.delta {
        ScrollDelta::Pixels(pixels) => pixels.y.as_f32() as f64,
        ScrollDelta::Lines(lines) => lines.y as f64,
    }
}

impl Shown {
    fn of(session: &Session, comparing: bool) -> Self {
        let pixels = Arc::new(if comparing {
            session.baseline.picture(&session.document)
        } else {
            session.document.flattened()
        });
        Self {
            version: session.document.version(),
            comparing,
            colors: session.document.colors(&pixels, panels::MOST_COLORS),
            problems: session.document.problems(&pixels),
            arms_need_converting: session.document.arms_need_converting(&pixels),
            before: comparing.then(|| Arc::new(pixels.to_image())),
            pixels,
        }
    }

    /// The skin or the ears as the game reads them.
    fn finished(&self, document: &Document) -> Picture {
        if self.comparing {
            Picture::clone(&self.pixels)
        } else {
            document.finished()
        }
    }
}

impl Page for SkinEditorPage {
    fn controls(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        Some(self.render_file_controls(window, cx).into_any_element())
    }

    fn scrollable(&self, _cx: &App) -> bool {
        false
    }
}

impl Render for SkinEditorPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.refresh(window, cx);
        if !self.focus.is_focused(window) {
            self.space_held = false;
        }
        if !window.is_window_active() {
            self.comparing = false;
        }

        let open = cx.listener(|this, files: &[PathBuf], window, cx| {
            if let Some(path) = files.first() {
                this.load_file(path.as_path().into(), window, cx);
            }
        });
        // Without a hint, which would cover the reference that pictures can be dropped on too
        take_pictures(h_flex(), &self.data, open)
            .id("skin-editor")
            .key_context("SkinEditor")
            .track_focus(&self.focus)
            .size_full()
            .items_stretch()
            .overflow_hidden()
            .on_key_down(cx.listener(Self::key_down))
            .on_key_up(cx.listener(|this, event: &KeyUpEvent, _, cx| {
                match event.keystroke.key.as_str() {
                    "space" => this.space_held = false,
                    // Which key it was doesn't matter, as nothing else is held with it
                    _ if this.comparing => this.comparing = false,
                    _ => return,
                }
                cx.notify();
            }))
            .on_mouse_move(cx.listener(Self::mouse_moved))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| this.finish_drag(cx)))
            .on_mouse_up(MouseButton::Right, cx.listener(|this, _, _, cx| this.finish_drag(cx)))
            .on_mouse_up(MouseButton::Middle, cx.listener(|this, _, _, cx| this.finish_drag(cx)))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, cx| this.finish_drag(cx)))
            .on_mouse_up_out(MouseButton::Right, cx.listener(|this, _, _, cx| this.finish_drag(cx)))
            .on_mouse_up_out(MouseButton::Middle, cx.listener(|this, _, _, cx| this.finish_drag(cx)))
            .child(self.render_tools(cx))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(self.render_options(cx))
                    .child(self.render_views(cx))
                    .when(self.kind == Kind::Cape, |this| this.child(self.render_frames(cx)))
                    .child(self.render_status(cx)),
            )
            .child(self.render_side_panel(window, cx))
    }
}

/// Opens a skin in the editor and goes there, first making sure that doesn't lose another.
pub fn open_in_editor(skin: UniqueBytes, variant: SkinVariant, window: &mut Window, cx: &mut App) {
    if let Some(session) = skin_editor::session(Kind::Skin, cx) {
        let session = session.read(cx);
        let same = session.source.as_ref() == Some(&skin);
        if same && (session.document.has_unsaved_changes() || session.document.variant() == variant) {
            // Picks up where it was left
            show_editor(Kind::Skin, window, cx);
            return;
        }
    }
    let Some(document) = Document::from_png(&skin, variant) else {
        window.push_notification(Notification::error(t::skins::editor::not_a_skin()).autohide(false), cx);
        return;
    };
    start_session(
        Session::new(document, skin_editor::default_name(Kind::Skin).into(), Some(skin)),
        window,
        cx,
    );
}

/// Opens a cape in the editor and goes there. One from the library is saved over its `file`.
pub fn open_cape_in_editor(
    cape: UniqueBytes,
    name: SharedString,
    file: Option<Arc<str>>,
    window: &mut Window,
    cx: &mut App,
) {
    if let Some(session) = skin_editor::session(Kind::Cape, cx)
        && session.read(cx).source.as_ref() == Some(&cape)
    {
        show_editor(Kind::Cape, window, cx);
        return;
    }
    let Some(read) = Cape::read(&cape) else {
        window.push_notification(Notification::error(t::capes::editor::not_a_cape()).autohide(false), cx);
        return;
    };
    let mut session = Session::new(Document::from_cape(&read), name, Some(cape));
    session.file = file;
    start_session(session, window, cx);
}

/// Starts on a new cape, unless there's still an empty one.
pub fn new_cape_in_editor(window: &mut Window, cx: &mut App) {
    if let Some(session) = skin_editor::session(Kind::Cape, cx) {
        let session = session.read(cx);
        if session.source.is_none() && !session.document.has_unsaved_changes() {
            show_editor(Kind::Cape, window, cx);
            return;
        }
    }
    start_session(blank_cape(), window, cx);
}

/// Starts on a cape with a GIF or another picture on it, which isn't a cape itself.
pub fn make_cape_of(name: SharedString, picture: Vec<u8>, window: &mut Window, cx: &mut App) {
    let mut session = blank_cape();
    session.name = name;
    session.to_import = Some(picture);
    start_session(session, window, cx);
}

/// Enough pixels for most drawings, with room for the frames of a long animation.
const NEW_CAPE_SCALE: i32 = 2;

fn blank_cape() -> Session {
    Session::new(Document::blank_cape(NEW_CAPE_SCALE), skin_editor::default_name(Kind::Cape).into(), None)
}

/// Opens ears from the library in the editor and goes there. They're saved over their `file`.
pub fn open_ears_in_editor(file: Arc<str>, name: SharedString, window: &mut Window, cx: &mut App) {
    let png = std::fs::read(cape_library::ears_folder(cx).join(&*file)).unwrap_or_default();
    let source = UniqueBytes::new(&png);
    if let Some(session) = skin_editor::session(Kind::Ears, cx)
        && session.read(cx).source.as_ref() == Some(&source)
    {
        show_editor(Kind::Ears, window, cx);
        return;
    }
    let Some(ears) = ears::read(&png) else {
        window.push_notification(Notification::error(t::capes::ears::none_selected()).autohide(false), cx);
        return;
    };
    let mut session = Session::new(Document::from_ears(&ears), name, Some(source));
    session.file = Some(file);
    start_session(session, window, cx);
}

/// Starts on new ears, unless there still are some that nothing's on.
pub fn new_ears_in_editor(window: &mut Window, cx: &mut App) {
    if let Some(session) = skin_editor::session(Kind::Ears, cx) {
        let session = session.read(cx);
        if session.source.is_none() && !session.document.has_unsaved_changes() {
            show_editor(Kind::Ears, window, cx);
            return;
        }
    }
    start_session(blank_ears(), window, cx);
}

fn blank_ears() -> Session {
    Session::new(Document::blank_ears(), skin_editor::default_name(Kind::Ears).into(), None)
}

fn show_editor(kind: Kind, window: &mut Window, cx: &mut App) {
    let (editor, back) = skin_editor::pages(kind);
    crate::root::switch_page(editor, &[back], window, cx);
}

fn start_session(session: Session, window: &mut Window, cx: &mut App) {
    let kind = session.document.kind();
    let session = Cell::new(Some(session));
    skin_editor::when_discardable(kind, window, cx, move |window, cx| {
        if let Some(session) = session.take() {
            skin_editor::open(session, cx);
        }
        show_editor(kind, window, cx);
    });
}
