//! The skin, cape or ears being drawn: its layers, the drawing done on them, and the steps to undo.

use std::sync::Arc;

use gpui::SharedString;
use image::ImageFormat;
use rustc_hash::FxHashMap;
use schema::minecraft_profile::SkinVariant;

use super::{
    color::{Adjustment, Rgba, TRANSPARENT, drawn_over, shade},
    layout::{Canvas, Face, Kind, Layout, PixelRect, convert_arms, is_arm},
    picture::Picture,
    wings,
};
use crate::{ears, skin_renderer::BodyPartType};

const MAX_UNDO: usize = 200;
/// How much the undo steps can add up to for the largest capes, where each may have to hold a whole
/// layer.
const MAX_UNDO_BYTES: usize = 64 << 20;
/// What a new skin or cape starts out as, light enough to tell its faces apart by their shading.
const BLANK: Rgba = [0xd8, 0xd8, 0xd8, 0xff];

#[derive(Clone, PartialEq)]
pub struct Layer {
    pub id: u32,
    pub name: SharedString,
    pub visible: bool,
    pub opacity: f32,
    /// Shared with the undo steps until drawn on, so a step only takes the memory it changed.
    pub(super) pixels: Arc<Picture>,
}

impl Layer {
    pub(super) fn new(id: u32, name: SharedString, pixels: Picture) -> Self {
        Self {
            id,
            name,
            visible: true,
            opacity: 1.0,
            pixels: Arc::new(pixels),
        }
    }
}

/// A drawing with layers of its own. A skin is only one, and an animated cape several.
#[derive(Clone)]
pub struct Frame {
    pub id: u32,
    /// How long it's shown, in milliseconds.
    pub duration: u32,
    pub(super) layers: Vec<Layer>,
    pub(super) active: usize,
}

impl Frame {
    pub fn layers(&self) -> &[Layer] {
        &self.layers
    }

    /// The layers drawn over one another, as shown in the editor.
    pub fn flattened(&self) -> Picture {
        composite(&self.layers)
    }

    /// Whether it looks the same and is shown for as long, whichever layer is being drawn on.
    fn is_same(&self, other: &Self) -> bool {
        self.id == other.id && self.duration == other.duration && self.layers == other.layers
    }
}

/// What's shown in turn in one place: a cape has a sheet for itself and one for its overlay.
#[derive(Clone)]
pub(super) struct Sheet {
    pub(super) frames: Vec<Frame>,
    pub(super) current: usize,
}

/// Everything an undo step brings back.
#[derive(Clone)]
pub(super) struct State {
    /// Tells one state from another, for knowing whether it's the one last saved.
    id: u64,
    pub(super) canvas: Canvas,
    pub(super) sheets: Vec<Sheet>,
    pub(super) sheet: usize,
}

impl State {
    pub(super) fn sheet_mut(&mut self) -> &mut Sheet {
        &mut self.sheets[self.sheet]
    }

    fn frame(&self) -> &Frame {
        let sheet = &self.sheets[self.sheet];
        &sheet.frames[sheet.current]
    }

    pub(super) fn frame_mut(&mut self) -> &mut Frame {
        let sheet = self.sheet_mut();
        &mut sheet.frames[sheet.current]
    }

    fn is_same(&self, other: &Self) -> bool {
        let frames = |state: &Self| state.sheets.iter().map(|sheet| sheet.frames.len()).collect::<Vec<_>>();
        self.canvas == other.canvas
            && frames(self) == frames(other)
            && self
                .sheets
                .iter()
                .zip(&other.sheets)
                .flat_map(|(sheet, other)| sheet.frames.iter().zip(&other.frames))
                .all(|(frame, other)| frame.is_same(other))
    }
}

/// The drawing as it once was, to look back at.
pub struct Snapshot(State);

impl Snapshot {
    /// What's there in place of the current frame of the drawing.
    pub fn picture(&self, document: &Document) -> Picture {
        let sheet = &self.0.sheets[document.sheet().min(self.0.sheets.len() - 1)];
        let picture = finished(&sheet.frames[document.current_frame().min(sheet.frames.len() - 1)], self.0.canvas);
        picture.resized(document.canvas().size())
    }
}

/// What the first layer of a drawing is called.
pub(super) fn base_layer(kind: Kind) -> &'static str {
    match kind {
        Kind::Skin => t::skins::editor::base_layer(),
        Kind::Cape | Kind::Ears => t::capes::editor::base_layer(),
    }
}

/// What a brush leaves behind.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Ink {
    Color(Rgba),
    /// A colour, each pixel a little lighter or darker by up to this much.
    Noise(Rgba, f32),
    /// Shifts the colour of what's there.
    Shift(Adjustment),
    /// Copies what's this far away.
    Clone((i32, i32)),
}

#[derive(Clone, Copy, Debug)]
pub struct Brush {
    pub ink: Ink,
    pub size: i32,
    /// Leaves out the corners.
    pub round: bool,
    /// Paints the player's other side along with this one.
    pub mirror: bool,
    /// Keeps the brush from reaching past the face it's on, which wraps around on the model.
    pub within: Option<PixelRect>,
}

/// How far a fill reaches.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FillArea {
    /// Pixels of the same colour that touch, on the same body part.
    #[default]
    Connected,
    /// The whole side of the body part.
    Face,
    /// All six sides of the body part.
    Part,
    /// Every pixel of the same colour, anywhere on the skin.
    SameColor,
}

/// Something about a skin that's likely a mistake, and how many pixels it's about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Problem {
    /// Painted where only classic arms reach, on a slim player.
    HiddenBySlim(usize),
    /// Not solid on the body itself, which the game always shows as if it were.
    SeeThroughBody(usize),
    /// Nothing at all on the wings that come with a cape, which makes elytra invisible.
    NoWings,
    /// No part of the wings is left empty, so they don't have the shape of wings.
    BoxWings,
}

pub struct Document {
    pub(super) state: State,
    undo: Vec<State>,
    redo: Vec<State>,
    /// What the state was before the change being made now.
    before: Option<State>,
    /// Varies the noise from one stroke to the next, while keeping it still within one.
    seed: u32,
    next_id: u64,
    next_layer: u32,
    next_frame: u32,
    saved: u64,
    /// Goes up with every change to what the drawing looks like.
    pub(super) version: u64,
}

impl Document {
    pub fn blank(variant: SkinVariant) -> Self {
        let canvas = Canvas::Skin(variant);
        Self::with_skin(blank(canvas, |part| part.is_base()), variant)
    }

    fn with_skin(pixels: Picture, variant: SkinVariant) -> Self {
        let variant = if variant == SkinVariant::Slim {
            SkinVariant::Slim
        } else {
            SkinVariant::Classic
        };
        Self::new(Canvas::Skin(variant), vec![vec![(pixels, 0)]])
    }

    /// Starts from the frames of every sheet there is, each with how long it's shown.
    pub(super) fn new(canvas: Canvas, sheets: Vec<Vec<(Picture, u32)>>) -> Self {
        let mut next_frame = 0;
        let sheets = sheets
            .into_iter()
            .map(|frames| Sheet {
                frames: frames
                    .into_iter()
                    .map(|(pixels, duration)| {
                        next_frame += 1;
                        Frame {
                            id: next_frame,
                            duration,
                            layers: vec![Layer::new(0, base_layer(canvas.kind()).into(), pixels)],
                            active: 0,
                        }
                    })
                    .collect(),
                current: 0,
            })
            .collect();
        Self {
            state: State {
                id: 0,
                canvas,
                sheets,
                sheet: 0,
            },
            undo: Vec::new(),
            redo: Vec::new(),
            before: None,
            seed: 0,
            next_id: 1,
            next_layer: 2,
            next_frame: next_frame + 1,
            saved: 0,
            version: 0,
        }
    }

    /// Opens a skin, bringing the old 64x32 ones up to the current layout the way the game does.
    pub fn from_png(png: &[u8], variant: SkinVariant) -> Option<Self> {
        let image = image::load_from_memory_with_format(png, ImageFormat::Png).ok()?.to_rgba8();
        let legacy = match image.dimensions() {
            (64, 64) => false,
            (64, 32) => true,
            _ => return None,
        };
        let canvas = Canvas::Skin(SkinVariant::Classic);
        let mut pixels = Picture::empty(canvas.size());
        for (x, y, pixel) in image.enumerate_pixels() {
            pixels[(x as i32, y as i32)] = pixel.0;
        }
        if !legacy {
            return Some(Self::with_skin(pixels, variant));
        }

        let layout = Layout::of(canvas);
        // Both arms and both legs shared one drawing, flipped over for the left ones
        let left = [BodyPartType::LeftArm, BodyPartType::LeftLeg];
        for face in layout.faces().iter().filter(|face| left.contains(&face.part)) {
            for (x, y) in face.rect.pixels() {
                if let Some((from_x, from_y)) = layout.mirrored(x, y) {
                    pixels[(x, y)] = pixels[(from_x, from_y)];
                }
            }
        }
        // Skins from before hats existed often fill the hat in solid, which the game ignores
        let hat = || {
            layout
                .faces()
                .iter()
                .filter(|face| face.part == BodyPartType::HeadOverlay)
                .flat_map(|face| face.rect.pixels())
        };
        if hat().all(|(x, y)| pixels[(x, y)][3] == 255) {
            for (x, y) in hat() {
                pixels[(x, y)] = TRANSPARENT;
            }
        }
        Some(Self::with_skin(pixels, SkinVariant::Classic))
    }

    pub fn version(&self) -> u64 {
        self.version
    }

    pub fn canvas(&self) -> Canvas {
        self.state.canvas
    }

    pub fn kind(&self) -> Kind {
        self.state.canvas.kind()
    }

    /// The kind of player a skin is for.
    pub fn variant(&self) -> SkinVariant {
        match self.state.canvas {
            Canvas::Skin(variant) => variant,
            Canvas::Cape { .. } | Canvas::Ears { .. } => SkinVariant::Classic,
        }
    }

    pub fn layout(&self) -> &'static Layout {
        Layout::of(self.state.canvas)
    }

    pub fn snapshot(&self) -> Snapshot {
        Snapshot(self.state.clone())
    }

    /// The frame that's being drawn on.
    pub fn frame(&self) -> &Frame {
        self.state.frame()
    }

    pub fn layers(&self) -> &[Layer] {
        &self.frame().layers
    }

    pub fn active_index(&self) -> usize {
        self.frame().active
    }

    pub fn active_layer(&self) -> &Layer {
        let frame = self.frame();
        &frame.layers[frame.active]
    }

    fn active_layer_mut(&mut self) -> &mut Layer {
        let frame = self.state.frame_mut();
        &mut frame.layers[frame.active]
    }

    pub fn has_unsaved_changes(&self) -> bool {
        self.state.id != self.saved
    }

    pub fn state_id(&self) -> u64 {
        self.state.id
    }

    /// Notes that the state with this id is the one that was saved.
    pub fn mark_saved(&mut self, state_id: u64) {
        self.saved = state_id;
    }

    // Changes and undo

    /// Starts a change. Everything done until [`Self::commit`] is undone in one step.
    pub fn begin(&mut self) {
        self.commit();
        self.before = Some(self.state.clone());
        self.seed = self.seed.wrapping_add(1);
    }

    /// Puts back what the change so far has done, to do it over differently.
    pub fn restart(&mut self) {
        if let Some(before) = &self.before {
            self.state = before.clone();
            self.version += 1;
        }
    }

    pub fn is_changing(&self) -> bool {
        self.before.is_some()
    }

    /// Finishes the change, and says whether it did anything.
    pub fn commit(&mut self) -> bool {
        let Some(before) = self.before.take() else {
            return false;
        };
        if self.state.is_same(&before) {
            return false;
        }
        self.state.id = self.next_id;
        self.next_id += 1;
        self.redo.clear();
        self.undo.push(before);
        let (width, height) = self.state.canvas.size();
        let most = MAX_UNDO.min(MAX_UNDO_BYTES / (width * height * 4) as usize);
        if self.undo.len() > most {
            self.undo.remove(0);
        }
        self.version += 1;
        true
    }

    /// Drops the change, leaving things as they were before it.
    pub fn cancel(&mut self) {
        self.restart();
        self.before = None;
    }

    pub(super) fn change(&mut self, change: impl FnOnce(&mut Self)) {
        self.begin();
        change(self);
        self.commit();
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo(&mut self) {
        self.commit();
        if let Some(state) = self.undo.pop() {
            self.redo.push(std::mem::replace(&mut self.state, state));
            self.version += 1;
        }
    }

    pub fn redo(&mut self) {
        self.commit();
        if let Some(state) = self.redo.pop() {
            self.undo.push(std::mem::replace(&mut self.state, state));
            self.version += 1;
        }
    }

    // Drawing, all of it on the active layer and between `begin` and `commit`

    pub(super) fn set(&mut self, x: i32, y: i32, color: Rgba) {
        if !self.state.canvas.contains(x, y) {
            return;
        }
        // An empty pixel has no colour of its own, so one kind of empty is enough
        let color = if color[3] == 0 { TRANSPARENT } else { color };
        let layer = self.active_layer_mut();
        if layer.pixels[(x, y)] != color {
            Arc::make_mut(&mut layer.pixels)[(x, y)] = color;
            self.version += 1;
        }
    }

    /// What the active layer had here before the change being made.
    pub(super) fn original(&self, x: i32, y: i32) -> Rgba {
        let frame = self.before.as_ref().unwrap_or(&self.state).frame();
        frame.layers[frame.active].pixels[(x, y)]
    }

    fn ink_pixel(&mut self, x: i32, y: i32, ink: Ink) {
        if self.layout().face_at(x, y).is_none() {
            return;
        }
        // Going over a pixel twice in a stroke gives the same result as once
        let color = match ink {
            Ink::Color(color) => color,
            Ink::Noise(color, amount) => shade(color, self.noise(x, y) * amount),
            Ink::Shift(adjustment) => adjustment.apply(self.original(x, y)),
            Ink::Clone((across, down)) => {
                let from = (x + across, y + down);
                if self.layout().face_at(from.0, from.1).is_none() {
                    return;
                }
                let original = self.original(from.0, from.1);
                if original[3] == 0 {
                    return;
                }
                original
            },
        };
        self.set(x, y, color);
    }

    /// A number from -1 to 1 that depends on the pixel and the stroke.
    fn noise(&self, x: i32, y: i32) -> f32 {
        let mut hash = (x as u32).wrapping_mul(0x9e37_79b1)
            ^ (y as u32).wrapping_mul(0x85eb_ca77)
            ^ self.seed.wrapping_mul(0xc2b2_ae3d);
        hash = (hash ^ (hash >> 15)).wrapping_mul(0x2c1b_3c6d);
        hash = (hash ^ (hash >> 12)).wrapping_mul(0x297a_2d39);
        hash ^= hash >> 15;
        hash as f32 / u32::MAX as f32 * 2.0 - 1.0
    }

    /// The pixels a brush covers when it's over this one.
    pub fn footprint(&self, x: i32, y: i32, brush: &Brush) -> Vec<(i32, i32)> {
        let half = brush.size / 2;
        let square = PixelRect {
            x: x - half,
            y: y - half,
            width: brush.size,
            height: brush.size,
        };
        // Measured from the middle of the brush, which is between pixels when it's an even size
        let middle = (brush.size - 1) as f32 / 2.0;
        let radius = brush.size as f32 / 2.0;
        let rounded = |x: i32, y: i32| {
            let (x, y) = ((x - square.x) as f32 - middle, (y - square.y) as f32 - middle);
            x * x + y * y <= radius * radius
        };
        let layout = self.layout();
        let mut pixels: Vec<_> = square
            .pixels()
            .filter(|(x, y)| !brush.round || rounded(*x, *y))
            .filter(|(x, y)| layout.face_at(*x, *y).is_some())
            .filter(|(x, y)| brush.within.is_none_or(|within| within.contains(*x, *y)))
            .collect();
        if brush.mirror {
            for at in 0..pixels.len() {
                if let Some(mirrored) = layout.mirrored(pixels[at].0, pixels[at].1)
                    && !pixels.contains(&mirrored)
                {
                    pixels.push(mirrored);
                }
            }
        }
        pixels
    }

    pub fn paint(&mut self, x: i32, y: i32, brush: &Brush) {
        for (x, y) in self.footprint(x, y, brush) {
            self.ink_pixel(x, y, brush.ink);
        }
    }

    pub fn paint_line(&mut self, from: (i32, i32), to: (i32, i32), brush: &Brush) {
        for (x, y) in line(from, to) {
            self.paint(x, y, brush);
        }
    }

    pub fn paint_rect(&mut self, from: (i32, i32), to: (i32, i32), filled: bool, brush: &Brush) {
        let rect = PixelRect::between(from, to);
        for (x, y) in rect.pixels() {
            let edge = x == rect.x || y == rect.y || x == rect.x + rect.width - 1 || y == rect.y + rect.height - 1;
            if edge {
                self.paint(x, y, brush);
            } else if filled {
                self.paint(x, y, &Brush { size: 1, ..*brush });
            }
        }
    }

    pub fn fill(&mut self, x: i32, y: i32, area: FillArea, ink: Ink, mirror: bool) {
        let layout = self.layout();
        let Some(start) = layout.face_at(x, y).copied() else {
            return;
        };
        let color = self.active_layer().pixels[(x, y)];
        let mut pixels: Vec<(i32, i32)> = match area {
            FillArea::Face => start.rect.pixels().collect(),
            FillArea::Part => layout
                .faces()
                .iter()
                .filter(|face| face.part == start.part)
                .flat_map(|face| face.rect.pixels())
                .collect(),
            FillArea::SameColor => layout
                .faces()
                .iter()
                .flat_map(|face| face.rect.pixels())
                .filter(|(x, y)| self.active_layer().pixels[(*x, *y)] == color)
                .collect(),
            FillArea::Connected => {
                let (width, height) = self.state.canvas.size();
                let index = |x: i32, y: i32| (y * width + x) as usize;
                let mut seen = vec![false; (width * height) as usize];
                let mut pixels = vec![(x, y)];
                seen[index(x, y)] = true;
                let mut next = 0;
                while let Some(&(x, y)) = pixels.get(next) {
                    next += 1;
                    for (x, y) in [(x - 1, y), (x + 1, y), (x, y - 1), (x, y + 1)] {
                        if layout.face_at(x, y).is_some_and(|face| face.part == start.part)
                            && !seen[index(x, y)]
                            && self.active_layer().pixels[(x, y)] == color
                        {
                            seen[index(x, y)] = true;
                            pixels.push((x, y));
                        }
                    }
                }
                pixels
            },
        };
        if mirror {
            let mirrored: Vec<_> = pixels.iter().filter_map(|(x, y)| layout.mirrored(*x, *y)).collect();
            pixels.extend(mirrored);
        }
        for (x, y) in pixels {
            self.ink_pixel(x, y, ink);
        }
    }

    // Selections

    /// The active layer's pixels in a rectangle, row by row.
    pub fn copy(&self, rect: PixelRect) -> Clip {
        let layer = self.active_layer();
        Clip {
            width: rect.width,
            height: rect.height,
            pixels: rect.pixels().map(|(x, y)| layer.pixels.get(x, y).unwrap_or(TRANSPARENT)).collect(),
        }
    }

    pub fn clear(&mut self, rect: PixelRect) {
        for (x, y) in rect.pixels() {
            self.set(x, y, TRANSPARENT);
        }
    }

    /// Lays a copied piece down with its corner here, over what's there where it isn't empty.
    pub fn stamp(&mut self, x: i32, y: i32, clip: &Clip) {
        let rect = PixelRect {
            x,
            y,
            width: clip.width,
            height: clip.height,
        };
        for ((x, y), color) in rect.pixels().zip(&clip.pixels) {
            if color[3] > 0 {
                self.set(x, y, *color);
            }
        }
    }

    // Whole-skin changes, each its own step

    /// Shifts the active layer's colours, or only those in the selection.
    pub fn adjust(&mut self, adjustment: Adjustment, selection: Option<PixelRect>) {
        let (width, height) = self.state.canvas.size();
        let area = selection.unwrap_or(PixelRect {
            x: 0,
            y: 0,
            width,
            height,
        });
        let canvas = self.state.canvas;
        for (x, y) in area.pixels().filter(|(x, y)| canvas.contains(*x, *y)) {
            let color = adjustment.apply(self.original(x, y));
            self.set(x, y, color);
        }
    }

    /// Copies one side of the player to the other, flipped: the whole right side to the left, or
    /// the other way round.
    pub fn copy_side(&mut self, from_right: bool) {
        self.change(|this| {
            let layout = this.layout();
            for face in layout.faces() {
                for (x, y) in face.rect.pixels() {
                    let is_target = match face.part.mirrored() == face.part {
                        // The head and body are split down the middle
                        true => match face.side {
                            super::layout::Side::Right => !from_right,
                            super::layout::Side::Left => from_right,
                            // Seen from behind, the player's right is on the right
                            super::layout::Side::Back => (x - face.rect.x < face.rect.width / 2) == from_right,
                            _ => (x - face.rect.x >= face.rect.width / 2) == from_right,
                        },
                        false => {
                            let is_left = matches!(
                                face.part,
                                BodyPartType::LeftArm
                                    | BodyPartType::LeftLeg
                                    | BodyPartType::LeftArmOverlay
                                    | BodyPartType::LeftLegOverlay
                            );
                            is_left == from_right
                        },
                    };
                    if is_target && let Some((from_x, from_y)) = layout.mirrored(x, y) {
                        let color = this.original(from_x, from_y);
                        this.set(x, y, color);
                    }
                }
            }
        });
    }

    /// Empties every overlay part on the active layer.
    pub fn clear_overlay(&mut self) {
        self.change(|this| {
            for face in this.layout().faces().iter().filter(|face| face.part.is_overlay()) {
                this.clear(face.rect);
            }
        });
    }

    /// Switches between the classic and slim player, leaving the drawing as it is.
    pub fn set_variant(&mut self, variant: SkinVariant) {
        if self.kind() == Kind::Skin && self.variant() != variant {
            self.change(|this| {
                this.state.canvas = Canvas::Skin(variant);
                this.version += 1;
            });
        }
    }

    /// Whether the arms look to be drawn for the other player: with more on them than slim arms
    /// have, or with nothing where only classic arms do.
    pub fn arms_need_converting(&self, flattened: &Picture) -> bool {
        let mut drawn = only_on_classic_arms().filter(|at| flattened[*at][3] > 0);
        match self.state.canvas {
            Canvas::Skin(SkinVariant::Slim) => drawn.next().is_some(),
            Canvas::Skin(_) => drawn.next().is_none(),
            Canvas::Cape { .. } | Canvas::Ears { .. } => false,
        }
    }

    /// Reworks arms drawn for the other player to fit this one.
    pub fn convert_arms(&mut self) {
        self.change(|this| {
            let variant = this.variant();
            let other = if variant == SkinVariant::Slim {
                SkinVariant::Classic
            } else {
                SkinVariant::Slim
            };
            let arms = Layout::of(Canvas::Skin(other)).faces().iter().filter(|face| is_arm(face.part));
            let old: Vec<_> = arms.flat_map(|face| face.rect.pixels()).collect();
            for layer in &mut this.state.frame_mut().layers {
                let before = layer.pixels.clone();
                let pixels = Arc::make_mut(&mut layer.pixels);
                for at in &old {
                    pixels[*at] = TRANSPARENT;
                }
                convert_arms(variant, |from, to| pixels[to] = before[from]);
            }
        });
    }

    // Layers

    pub fn select_layer(&mut self, layer: usize) {
        if layer < self.layers().len() {
            self.commit();
            self.state.frame_mut().active = layer;
        }
    }

    pub fn add_layer(&mut self) {
        self.insert_layer(None);
    }

    pub fn duplicate_layer(&mut self) {
        self.insert_layer(Some(self.active_layer().clone()));
    }

    fn insert_layer(&mut self, copy: Option<Layer>) {
        self.change(|this| {
            let id = this.new_layer_id();
            let layer = match copy {
                Some(layer) => Layer {
                    id,
                    name: t::skins::editor::layer_copy(&layer.name).into(),
                    ..layer
                },
                None => {
                    Layer::new(id, t::skins::editor::layer_name(id).into(), Picture::empty(this.state.canvas.size()))
                },
            };
            let frame = this.state.frame_mut();
            frame.active += 1;
            frame.layers.insert(frame.active, layer);
        });
    }

    pub(super) fn new_layer_id(&mut self) -> u32 {
        self.next_layer += 1;
        self.next_layer - 1
    }

    pub(super) fn new_frame_id(&mut self) -> u32 {
        self.next_frame += 1;
        self.next_frame - 1
    }

    pub fn delete_layer(&mut self) {
        if self.layers().len() > 1 {
            self.change(|this| {
                let frame = this.state.frame_mut();
                frame.layers.remove(frame.active);
                frame.active = frame.active.saturating_sub(1);
            });
        }
    }

    /// Moves the active layer one up, over the next, or one down.
    pub fn move_layer(&mut self, up: bool) {
        let from = self.active_index();
        let to = if up { from + 1 } else { from.wrapping_sub(1) };
        if to < self.layers().len() {
            self.change(|this| {
                let frame = this.state.frame_mut();
                frame.layers.swap(from, to);
                frame.active = to;
            });
        }
    }

    /// Draws the active layer onto the one below, and leaves just that.
    pub fn merge_down(&mut self) {
        let Some(below) = self.active_index().checked_sub(1) else {
            return;
        };
        self.change(|this| {
            let frame = this.state.frame_mut();
            let merged = composite(&frame.layers[below..=frame.active]);
            frame.layers.remove(frame.active);
            frame.active = below;
            let layer = &mut frame.layers[below];
            layer.pixels = Arc::new(merged);
            layer.visible = true;
            layer.opacity = 1.0;
        });
    }

    pub fn toggle_layer(&mut self, layer: usize) {
        if layer < self.layers().len() {
            self.change(|this| this.state.frame_mut().layers[layer].visible ^= true);
        }
    }

    /// Sets how solid the active layer is. Part of a change, since a slider sets it many times.
    pub fn set_opacity(&mut self, opacity: f32) {
        self.active_layer_mut().opacity = opacity.clamp(0.0, 1.0);
        self.version += 1;
    }

    pub fn rename_layer(&mut self, layer: usize, name: SharedString) {
        if let Some(existing) = self.layers().get(layer)
            && !name.trim().is_empty()
            && existing.name != name
        {
            self.change(|this| this.state.frame_mut().layers[layer].name = name);
        }
    }

    // The finished drawing

    /// The layers drawn over one another, as shown in the editor.
    pub fn flattened(&self) -> Picture {
        self.frame().flattened()
    }

    /// The skin, the frame of a cape or the ears as the game reads them.
    pub fn finished(&self) -> Picture {
        finished(self.frame(), self.state.canvas)
    }

    pub fn to_png(&self) -> Vec<u8> {
        match self.kind() {
            Kind::Skin | Kind::Ears => self.finished().to_png(),
            Kind::Cape => self.to_cape().to_png(),
        }
    }

    /// What's likely not meant to be the way it is.
    pub fn problems(&self, flattened: &Picture) -> Vec<Problem> {
        if self.kind() == Kind::Ears {
            // Whatever's on them is how someone wanted them to look
            return Vec::new();
        }
        if self.kind() == Kind::Cape {
            // Those of the overlay are only worn over the cape's
            let canvas = self.state.canvas;
            let problem = match () {
                _ if self.sheet() != super::frames::CAPE => None,
                _ if !wings::are_drawn(flattened, canvas) => Some(Problem::NoWings),
                _ if wings::are_boxes(flattened, canvas) => Some(Problem::BoxWings),
                _ => None,
            };
            return problem.into_iter().collect();
        }
        let hidden = self.hidden_by_slim().filter(|at| flattened[*at][3] > 0).count();
        let see_through = self.body_pixels().filter(|at| flattened[*at][3] < 255).count();
        let problems = [
            (hidden, Problem::HiddenBySlim(hidden)),
            (see_through, Problem::SeeThroughBody(see_through)),
        ];
        problems.into_iter().filter(|(count, _)| *count > 0).map(|(_, problem)| problem).collect()
    }

    fn body_pixels(&self) -> impl Iterator<Item = (i32, i32)> + use<> {
        let faces = self.layout().faces().iter().filter(|face| face.part.is_base());
        faces.flat_map(|face| face.rect.pixels())
    }

    /// The pixels that are only on the player with classic arms, while its arms are slim.
    fn hidden_by_slim(&self) -> impl Iterator<Item = (i32, i32)> + use<> {
        let slim = self.state.canvas.is_slim();
        only_on_classic_arms().filter(move |_| slim)
    }

    pub fn fix(&mut self, problem: Problem) {
        match problem {
            Problem::HiddenBySlim(_) => {
                let hidden: Vec<_> = self.hidden_by_slim().collect();
                self.change(|this| {
                    for layer in &mut this.state.frame_mut().layers {
                        let pixels = Arc::make_mut(&mut layer.pixels);
                        for at in &hidden {
                            pixels[*at] = TRANSPARENT;
                        }
                    }
                });
            },
            Problem::SeeThroughBody(_) => {
                let solid = self.solid_body();
                self.change(|this| {
                    // Over the other layers, for none of them to change it again
                    let layers = &mut this.state.frame_mut().layers;
                    let at = layers.iter().rposition(|layer| layer.visible && layer.opacity >= 1.0);
                    let at = at.unwrap_or_else(|| {
                        layers[0].visible = true;
                        layers[0].opacity = 1.0;
                        0
                    });
                    let pixels = Arc::make_mut(&mut layers[at].pixels);
                    for (at, color) in solid {
                        pixels[at] = color;
                    }
                });
            },
            Problem::NoWings => self.add_wings(true),
            Problem::BoxWings => self.shape_wings(),
        }
    }

    /// The see-through pixels of the body with the colours to make them solid in: their own if
    /// they have any, and otherwise that of the nearest pixels on the same side.
    fn solid_body(&self) -> Vec<((i32, i32), Rgba)> {
        let flattened = self.flattened();
        let most_used = self.colors(&flattened, 1).first().copied().unwrap_or(BLANK);
        let mut solid = Vec::new();
        for face in self.layout().faces().iter().filter(|face| face.part.is_base()) {
            let mut colors: FxHashMap<(i32, i32), Rgba> = FxHashMap::default();
            let mut empty = Vec::new();
            for (x, y) in face.rect.pixels() {
                let color = flattened[(x, y)];
                if color[3] == 0 {
                    empty.push((x, y));
                    continue;
                }
                let opaque = [color[0], color[1], color[2], 255];
                colors.insert((x, y), opaque);
                if color != opaque {
                    solid.push(((x, y), opaque));
                }
            }
            // Works in from the edges of what's empty, a pixel at a time
            while !empty.is_empty() {
                let found: Vec<_> = empty
                    .iter()
                    .filter_map(|&(x, y)| {
                        let beside = [(x - 1, y), (x + 1, y), (x, y - 1), (x, y + 1)];
                        beside.iter().find_map(|at| colors.get(at)).map(|color| ((x, y), *color))
                    })
                    .collect();
                if found.is_empty() {
                    solid.extend(empty.drain(..).map(|at| (at, most_used)));
                }
                empty.retain(|at| found.iter().all(|(found, _)| found != at));
                colors.extend(found.iter().copied());
                solid.extend(found);
            }
        }
        solid
    }

    /// The colours used where they're seen, the most common first.
    pub fn colors(&self, flattened: &Picture, most: usize) -> Vec<Rgba> {
        let mut counts: FxHashMap<Rgba, usize> = FxHashMap::default();
        for (x, y) in self.layout().faces().iter().flat_map(|face| face.rect.pixels()) {
            let color = flattened[(x, y)];
            if color[3] > 0 {
                *counts.entry(color).or_default() += 1;
            }
        }
        let mut colors: Vec<_> = counts.into_iter().collect();
        colors.sort_by_key(|(color, count)| (std::cmp::Reverse(*count), *color));
        colors.into_iter().map(|(color, _)| color).take(most).collect()
    }
}

/// Where classic arms, and what's worn over them, have pixels that slim ones don't.
fn only_on_classic_arms() -> impl Iterator<Item = (i32, i32)> {
    let base = |face: &&Face| is_arm(face.part) && face.part.is_base();
    let arms = Layout::of(Canvas::Skin(SkinVariant::Classic)).faces().iter().filter(base);
    arms.flat_map(|face| face.rect.pixels())
        .filter(|(x, y)| Layout::of(Canvas::Skin(SkinVariant::Slim)).face_at(*x, *y).is_none())
}

/// A piece of a skin that was copied, or is being moved.
#[derive(Clone, Debug, PartialEq)]
pub struct Clip {
    pub width: i32,
    pub height: i32,
    pixels: Vec<Rgba>,
}

impl Clip {
    pub fn flipped(&self, horizontally: bool) -> Self {
        let (width, height) = (self.width, self.height);
        let mut flipped = self.clone();
        for y in 0..height {
            for x in 0..width {
                let from = if horizontally {
                    (width - 1 - x, y)
                } else {
                    (x, height - 1 - y)
                };
                flipped.pixels[(y * width + x) as usize] = self.pixels[(from.1 * width + from.0) as usize];
            }
        }
        flipped
    }
}

/// Fills the faces of these parts with something to draw on.
pub(super) fn blank(canvas: Canvas, on: impl Fn(BodyPartType) -> bool) -> Picture {
    let mut pixels = Picture::empty(canvas.size());
    for face in Layout::of(canvas).faces().iter().filter(|face| on(face.part)) {
        for at in face.rect.pixels() {
            pixels[at] = BLANK;
        }
    }
    pixels
}

/// The game never sees through a skin's body itself, so what's empty there is black, and the
/// columns slim arms don't have are left empty, which is how a slim skin is told from a classic
/// one. Ears are solid or not there, and capes as they're drawn.
fn finished(frame: &Frame, canvas: Canvas) -> Picture {
    let mut pixels = frame.flattened();
    if canvas.kind() == Kind::Ears {
        for pixel in pixels.pixels_mut() {
            *pixel = ears::seen(*pixel);
        }
    }
    let layout = Layout::of(canvas);
    for face in layout.faces().iter().filter(|face| face.part.is_base()) {
        for at in face.rect.pixels() {
            pixels[at][3] = 255;
        }
    }
    if canvas.is_slim() {
        let classic = Layout::of(Canvas::Skin(SkinVariant::Classic));
        for face in classic.faces().iter().filter(|face| is_arm(face.part)) {
            for (x, y) in face.rect.pixels().filter(|(x, y)| layout.face_at(*x, *y).is_none()) {
                pixels[(x, y)] = TRANSPARENT;
            }
        }
    }
    pixels
}

fn composite(layers: &[Layer]) -> Picture {
    let mut result = Picture::empty(layers[0].pixels.size());
    for layer in layers.iter().filter(|layer| layer.visible && layer.opacity > 0.0) {
        for (under, over) in result.pixels_mut().iter_mut().zip(layer.pixels.pixels()) {
            *under = drawn_over(*under, *over, layer.opacity);
        }
    }
    result
}

/// The pixels on a straight line, both ends included.
pub fn line(from: (i32, i32), to: (i32, i32)) -> Vec<(i32, i32)> {
    let (dx, dy) = ((to.0 - from.0).abs(), (to.1 - from.1).abs());
    let (step_x, step_y) = ((to.0 - from.0).signum(), (to.1 - from.1).signum());
    let (mut x, mut y) = from;
    let mut error = dx - dy;
    let mut pixels = vec![from];
    while (x, y) != to {
        let doubled = error * 2;
        if doubled > -dy {
            error -= dy;
            x += step_x;
        }
        if doubled < dx {
            error += dx;
            y += step_y;
        }
        pixels.push((x, y));
    }
    pixels
}

/// The end of a line turned to the nearest flat, upright or diagonal direction.
pub fn straighten(from: (i32, i32), to: (i32, i32)) -> (i32, i32) {
    let (dx, dy) = (to.0 - from.0, to.1 - from.1);
    if dx.abs() > dy.abs() * 2 {
        (to.0, from.1)
    } else if dy.abs() > dx.abs() * 2 {
        (from.0, to.1)
    } else {
        square(from, to)
    }
}

/// The far corner of a square, for a rectangle dragged between these.
pub fn square(from: (i32, i32), to: (i32, i32)) -> (i32, i32) {
    let (dx, dy) = (to.0 - from.0, to.1 - from.1);
    let length = dx.abs().max(dy.abs());
    let toward = |distance: i32| if distance < 0 { -length } else { length };
    (from.0 + toward(dx), from.1 + toward(dy))
}

#[cfg(test)]
mod tests {
    use super::{BLANK, Brush, Document, FillArea, Ink, Problem, line, square, straighten};
    use crate::{
        skin_editor::{
            color::{Adjustment, Rgba, TRANSPARENT},
            layout::{Canvas, Layout, PixelRect},
            picture::Picture,
        },
        skin_renderer::{BodyPartType, determine_skin_variant},
    };
    use schema::minecraft_profile::SkinVariant::{Classic, Slim};

    const RED: Rgba = [255, 0, 0, 255];
    const BLUE: Rgba = [0, 0, 255, 255];

    fn brush(ink: Ink) -> Brush {
        Brush {
            ink,
            size: 1,
            round: false,
            mirror: false,
            within: None,
        }
    }

    fn at(document: &Document, x: i32, y: i32) -> Rgba {
        document.flattened()[(x, y)]
    }

    fn count(document: &Document, color: Rgba) -> usize {
        document.flattened().pixels().iter().filter(|pixel| **pixel == color).count()
    }

    #[test]
    fn a_stroke_is_one_undo_step() {
        let mut document = Document::blank(Classic);
        document.begin();
        document.paint_line((8, 8), (15, 8), &brush(Ink::Color(RED)));
        document.paint(9, 9, &brush(Ink::Color(RED)));
        assert!(document.commit());
        assert_eq!(count(&document, RED), 9);
        assert!(document.has_unsaved_changes());

        document.undo();
        assert_eq!(count(&document, RED), 0);
        assert!(!document.has_unsaved_changes(), "undone back to what was opened");
        document.redo();
        assert_eq!(count(&document, RED), 9);

        // Painting what's already there isn't a step of its own
        document.begin();
        document.paint(9, 9, &brush(Ink::Color(RED)));
        assert!(!document.commit());
        document.mark_saved(document.state_id());
        assert!(!document.has_unsaved_changes());
        document.undo();
        assert!(document.has_unsaved_changes());

        document.begin();
        document.paint(20, 20, &brush(Ink::Color(BLUE)));
        document.cancel();
        assert_eq!(count(&document, BLUE), 0);
        assert!(document.can_redo(), "a cancelled change leaves the history alone");
    }

    #[test]
    fn brushes_stay_on_the_player() {
        let mut document = Document::blank(Classic);
        document.begin();
        // Over the corner of the head's front, next to the unused square above its right side
        let wide = Brush {
            size: 3,
            ..brush(Ink::Color(RED))
        };
        document.paint(8, 8, &wide);
        document.commit();
        assert_eq!(at(&document, 7, 7), TRANSPARENT);
        let round = Brush { round: true, ..wide };
        assert_eq!(document.footprint(20, 24, &wide).len(), 9);
        assert_eq!(document.footprint(20, 24, &round).len(), 9, "too small to have corners");
        for (size, pixels) in [(1, 1), (2, 4), (4, 12), (5, 21)] {
            let covered = document.footprint(24, 26, &Brush { size, ..round });
            assert_eq!(covered.len(), pixels, "a round brush of {size}");
        }
        assert_eq!(count(&document, RED), 8);

        let mut document = Document::blank(Classic);
        document.begin();
        let face = Layout::of(Canvas::Skin(Classic)).face_at(8, 8).unwrap().rect;
        document.paint(
            8,
            8,
            &Brush {
                within: Some(face),
                ..wide
            },
        );
        document.commit();
        assert_eq!(count(&document, RED), 4);
    }

    #[test]
    fn mirrored_strokes_reach_the_other_arm() {
        let mut document = Document::blank(Classic);
        document.begin();
        document.paint(
            44,
            20,
            &Brush {
                mirror: true,
                ..brush(Ink::Color(RED))
            },
        );
        document.commit();
        assert_eq!(at(&document, 44, 20), RED);
        assert_eq!(at(&document, 39, 52), RED);
        assert_eq!(count(&document, RED), 2);
    }

    #[test]
    fn shading_and_noise_apply_once_per_stroke() {
        let mut document = Document::blank(Classic);
        let darker = Adjustment {
            lightness: -0.5,
            ..Default::default()
        };
        document.begin();
        for _ in 0..5 {
            document.paint(8, 8, &brush(Ink::Shift(darker)));
        }
        // There's nothing to shade on an empty overlay
        document.paint(40, 8, &brush(Ink::Shift(darker)));
        document.commit();
        assert_eq!(at(&document, 8, 8), [0x6c, 0x6c, 0x6c, 0xff]);
        assert_eq!(at(&document, 40, 8), TRANSPARENT);

        document.begin();
        document.paint(10, 10, &brush(Ink::Noise([100, 100, 100, 255], 0.3)));
        let first = at(&document, 10, 10);
        document.paint(10, 10, &brush(Ink::Noise([100, 100, 100, 255], 0.3)));
        assert_eq!(at(&document, 10, 10), first);
        document.fill(8, 8, FillArea::Face, Ink::Noise([100, 100, 100, 255], 0.3), false);
        let head: Vec<_> = PixelRect::between((8, 8), (15, 15))
            .pixels()
            .map(|(x, y)| at(&document, x, y)[0])
            .collect();
        assert!(head.iter().any(|shade| *shade > 110) && head.iter().any(|shade| *shade < 90));
        assert!(head.iter().all(|shade| (70..=147).contains(shade)));
    }

    #[test]
    fn fills_reach_as_far_as_asked() {
        let filled = |area| {
            let mut document = Document::blank(Classic);
            document.begin();
            // A wall down the head's front, with the middle of it on one side
            document.paint_line((11, 8), (11, 15), &brush(Ink::Color(BLUE)));
            document.fill(9, 12, area, Ink::Color(RED), false);
            document.commit();
            count(&document, RED)
        };
        assert_eq!(filled(FillArea::Face), 64);
        assert_eq!(filled(FillArea::Part), 6 * 64);
        // Everything of the head but the wall, going around the back of it
        assert_eq!(filled(FillArea::Connected), 6 * 64 - 8);
        let body = 6 * 64 + (2 * 8 * 4 + 2 * 12 * 4 + 2 * 8 * 12) + 4 * (2 * 16 + 4 * 48);
        assert_eq!(filled(FillArea::SameColor), body - 8);

        let mut document = Document::blank(Classic);
        document.begin();
        document.fill(40, 8, FillArea::Connected, Ink::Color(RED), false);
        document.commit();
        assert_eq!(count(&document, RED), 6 * 64, "an empty hat fills without spilling onto the body");
        document.begin();
        document.fill(44, 20, FillArea::Part, Ink::Color(BLUE), true);
        document.commit();
        assert_eq!(count(&document, BLUE), 2 * (2 * 16 + 4 * 48), "both arms");
    }

    #[test]
    fn pieces_copy_move_and_flip() {
        let mut document = Document::blank(Classic);
        document.begin();
        document.paint(8, 8, &brush(Ink::Color(RED)));
        document.paint(9, 8, &brush(Ink::Color(BLUE)));
        document.commit();
        let clip = document.copy(PixelRect::between((8, 8), (9, 8)));

        document.begin();
        document.clear(PixelRect::between((8, 8), (9, 8)));
        document.stamp(20, 20, &clip);
        // Partly off the skin, which is only cut off
        document.stamp(63, 63, &clip);
        document.commit();
        assert_eq!(at(&document, 8, 8), TRANSPARENT);
        assert_eq!((at(&document, 20, 20), at(&document, 21, 20)), (RED, BLUE));

        document.begin();
        document.stamp(20, 20, &clip.flipped(true));
        document.commit();
        assert_eq!((at(&document, 20, 20), at(&document, 21, 20)), (BLUE, RED));
        assert_eq!(clip.flipped(true).flipped(true), clip);
        assert_eq!(clip.flipped(false), clip, "a single row is the same upside down");
        document.undo();
        document.undo();
        assert_eq!(at(&document, 8, 8), RED);
    }

    #[test]
    fn layers_stack_merge_and_undo() {
        let mut document = Document::blank(Classic);
        document.add_layer();
        document.begin();
        document.paint(8, 8, &brush(Ink::Color(RED)));
        document.commit();
        assert_eq!(at(&document, 8, 8), RED);
        document.toggle_layer(1);
        assert_eq!(at(&document, 8, 8), BLANK);
        document.toggle_layer(1);

        document.begin();
        document.set_opacity(0.2);
        document.set_opacity(0.5);
        document.commit();
        assert_eq!(at(&document, 8, 8), [0xec, 0x6c, 0x6c, 0xff]);

        document.move_layer(false);
        assert_eq!((document.active_index(), at(&document, 8, 8)), (0, BLANK));
        document.undo();
        let before = document.flattened();
        document.merge_down();
        assert_eq!(document.layers().len(), 1);
        assert!(document.flattened() == before, "merging doesn't change the picture");
        document.undo();
        assert_eq!((document.layers().len(), document.active_index()), (2, 1));

        document.duplicate_layer();
        assert_eq!(document.layers().len(), 3);
        document.delete_layer();
        document.delete_layer();
        document.delete_layer();
        document.delete_layer();
        assert_eq!(document.layers().len(), 1, "there's always a layer left to draw on");
        while document.can_undo() {
            document.undo();
        }
        assert!(document.flattened() == Document::blank(Classic).flattened());
    }

    /// Fills each arm's columns with a colour of their own, to see where they end up.
    fn striped_arms() -> Document {
        let mut document = Document::blank(Classic);
        document.begin();
        for column in 0..4 {
            document.paint_line(
                (44 + column, 20),
                (44 + column, 31),
                &brush(Ink::Color([column as u8 * 10 + 1, 0, 0, 255])),
            );
        }
        document.commit();
        document
    }

    #[test]
    fn switching_model_reworks_the_arms() {
        let mut document = striped_arms();
        let row = |document: &Document| (44..48).map(|x| at(document, x, 25)[0]).collect::<Vec<_>>();
        let needs_converting = |document: &Document| document.arms_need_converting(&document.flattened());
        assert!(!needs_converting(&document));
        assert_eq!(document.problems(&document.flattened()), []);

        document.set_variant(Slim);
        assert_eq!(row(&document), [1, 11, 21, 31], "switching alone leaves the drawing be");
        assert!(needs_converting(&document));
        assert_eq!(document.problems(&document.flattened()), [Problem::HiddenBySlim(64)]);
        document.convert_arms();
        assert!(!needs_converting(&document));
        assert_eq!(document.problems(&document.flattened()), []);
        assert_eq!(row(&document)[..3], [1, 11, 31]);
        assert_eq!(at(&document, 47, 25), BLANK, "the arm's left side moves up against the front");
        assert_eq!(at(&document, 54, 20), TRANSPARENT);
        assert_eq!(determine_skin_variant(&document.to_png()), Some(Slim));

        document.set_variant(Classic);
        assert!(needs_converting(&document));
        assert_eq!(document.problems(&document.flattened()), [Problem::SeeThroughBody(64)]);
        document.convert_arms();
        assert_eq!(row(&document), [1, 11, 11, 31]);
        assert_eq!(document.problems(&document.flattened()), []);
        assert_eq!(determine_skin_variant(&document.to_png()), Some(Classic));
        document.undo();
        document.undo();
        assert_eq!(document.variant(), Slim);
        document.undo();
        document.undo();
        assert_eq!((document.variant(), row(&document)), (Classic, vec![1, 11, 21, 31]));
    }

    #[test]
    fn problems_are_fixed() {
        let mut document = striped_arms();
        document.set_variant(Slim);
        document.fix(Problem::HiddenBySlim(64));
        assert_eq!(document.problems(&document.flattened()), []);
        assert_eq!(at(&document, 46, 25)[0], 21, "what slim arms do have is left");

        let mut document = Document::blank(Classic);
        document.begin();
        document.paint_line((8, 8), (15, 8), &brush(Ink::Color(RED)));
        document.clear(PixelRect::between((8, 9), (15, 15)));
        document.clear(PixelRect::between((16, 8), (23, 15)));
        document.paint(0, 8, &brush(Ink::Color([10, 20, 30, 100])));
        document.commit();
        assert_eq!(document.problems(&document.flattened()), [Problem::SeeThroughBody(56 + 64 + 1)]);
        document.fix(Problem::SeeThroughBody(0));
        assert_eq!(document.problems(&document.flattened()), []);
        assert_eq!(at(&document, 12, 15), RED, "spreads down from the row that's left");
        assert_eq!(at(&document, 20, 12), BLANK, "a side with nothing on it gets the skin's main colour");
        assert_eq!(at(&document, 0, 8), [10, 20, 30, 255]);
        document.undo();
        assert_eq!(at(&document, 12, 15), TRANSPARENT);
    }

    #[test]
    fn cloning_copies_from_as_it_was() {
        let mut document = Document::blank(Classic);
        document.begin();
        document.paint(8, 8, &brush(Ink::Color(RED)));
        document.begin();
        // Every pixel takes the one to its left, which would run on if it took what was just cloned
        document.paint_line((9, 8), (12, 8), &brush(Ink::Clone((-1, 0))));
        document.commit();
        assert_eq!(count(&document, RED), 2);
        assert_eq!(at(&document, 9, 8), RED);

        // From an empty overlay there's nothing to copy
        document.begin();
        document.paint(9, 8, &brush(Ink::Clone((32, 0))));
        document.commit();
        assert_eq!(at(&document, 9, 8), RED);
    }

    #[test]
    fn a_saved_skin_opens_the_same() {
        let mut document = striped_arms();
        document.begin();
        document.paint(8, 8, &brush(Ink::Color(TRANSPARENT)));
        document.paint(40, 8, &brush(Ink::Color([1, 2, 3, 128])));
        document.commit();
        assert_eq!(document.problems(&document.flattened()), [Problem::SeeThroughBody(1)]);
        let opened = Document::from_png(&document.to_png(), Classic).unwrap();
        assert_eq!(at(&opened, 8, 8), [0, 0, 0, 255], "the game shows a hole in the body as black");
        assert_eq!(at(&opened, 40, 8), [1, 2, 3, 128]);
        assert!(opened.flattened() == document.finished());
        assert!(!opened.has_unsaved_changes());
        assert!(Document::from_png(b"not a png", Classic).is_none());

        document.begin();
        document.paint(8, 8, &brush(Ink::Color([9, 9, 9, 255])));
        document.commit();
        assert_eq!(document.colors(&document.flattened(), 1), [BLANK]);
    }

    #[test]
    fn old_skins_gain_their_left_arm_and_leg() {
        let mut old = Picture::empty((64, 32));
        old.pixels_mut().fill([50, 60, 70, 255]);
        old[(44, 20)] = RED;
        let old = old.to_image();
        let mut png = std::io::Cursor::new(Vec::new());
        old.write_to(&mut png, image::ImageFormat::Png).unwrap();

        let document = Document::from_png(png.get_ref(), Slim).unwrap();
        assert_eq!(document.variant(), Classic);
        assert_eq!(at(&document, 39, 52), RED);
        assert_eq!(at(&document, 20, 52), [50, 60, 70, 255]);
        assert_eq!(at(&document, 40, 8), TRANSPARENT, "a solid hat is taken as none at all");
        let layout = Layout::of(Canvas::Skin(Classic));
        let jacket = layout.faces().iter().find(|face| face.part == BodyPartType::BodyOverlay).unwrap();
        assert_eq!(at(&document, jacket.rect.x, jacket.rect.y), TRANSPARENT);
    }

    #[test]
    fn copying_a_side_makes_the_player_symmetrical() {
        for from_right in [true, false] {
            let mut document = Document::blank(Classic);
            document.begin();
            // On the player's right: the right arm, half of the face, the right of the back
            for (x, y) in [(44, 20), (9, 12), (30, 8), (2, 10)] {
                document.paint(x, y, &brush(Ink::Color(RED)));
            }
            document.commit();
            document.copy_side(from_right);
            assert_eq!(count(&document, RED), if from_right { 8 } else { 0 });
            let layout = Layout::of(Canvas::Skin(Classic));
            let flattened = document.flattened();
            for (x, y) in layout.faces().iter().flat_map(|face| face.rect.pixels()) {
                let (mx, my) = layout.mirrored(x, y).unwrap();
                assert_eq!(flattened[(x, y)], flattened[(mx, my)]);
            }
        }
    }

    #[test]
    fn adjusting_only_touches_the_selection() {
        let mut document = Document::blank(Classic);
        let darker = Adjustment {
            lightness: -0.5,
            ..Default::default()
        };
        document.begin();
        // Moving the slider around starts from the same colours each time
        document.adjust(darker, Some(PixelRect::between((8, 8), (9, 9))));
        document.adjust(darker, Some(PixelRect::between((8, 8), (9, 9))));
        document.commit();
        assert_eq!(count(&document, [0x6c, 0x6c, 0x6c, 0xff]), 4);
        document.begin();
        document.paint(40, 8, &brush(Ink::Color(RED)));
        document.commit();
        document.clear_overlay();
        assert_eq!(count(&document, RED), 0);
    }

    #[test]
    fn lines_and_squares() {
        assert_eq!(line((0, 0), (3, 0)), [(0, 0), (1, 0), (2, 0), (3, 0)]);
        assert_eq!(line((2, 2), (0, 0)), [(2, 2), (1, 1), (0, 0)]);
        assert_eq!(line((1, 1), (1, 1)), [(1, 1)]);
        assert_eq!(straighten((0, 0), (9, 2)), (9, 0));
        assert_eq!(straighten((0, 0), (1, -9)), (0, -9));
        assert_eq!(straighten((0, 0), (5, -4)), (5, -5));
        assert_eq!(square((0, 0), (-3, 1)), (-3, 3));
    }
}
