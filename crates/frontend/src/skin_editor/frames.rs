//! Drawing capes: the frames of a cape and of its overlay, and the wings that come with it.

use std::sync::Arc;

use super::{
    document::{Document, Frame, Layer, Sheet, base_layer, blank},
    layout::{Canvas, Face, Kind, Layout, Side},
    picture::{Picture, average},
    wings,
};
use crate::{
    cape::{self, Cape, CapeFrame, DEFAULT_DURATION, DURATIONS},
    skin_renderer::BodyPartType,
};

/// The sheets of a cape.
pub const CAPE: usize = 0;
pub const OVERLAY: usize = 1;

/// The size a cape this wide is drawn at.
fn scale_for(width: i32) -> i32 {
    let largest = Canvas::SCALES[Canvas::SCALES.len() - 1];
    Canvas::SCALES
        .into_iter()
        .find(|scale| scale * cape::WIDTH as i32 >= width)
        .unwrap_or(largest)
}

/// How many frames there's room for in a cape of this size, counting those of both sheets.
pub fn most_frames(canvas: Canvas) -> usize {
    cape::most_frames(canvas.size().0 as u32)
}

/// Draws what's on the outside of the cape onto the wings, stretched to fit and cut to their shape.
pub fn draw_wings(picture: &mut Picture, canvas: Canvas) {
    let outside = |part| Layout::of(canvas).face(part, Side::Back).expect("both have an outside").rect;
    let (from, to) = (outside(BodyPartType::Cape), outside(BodyPartType::Elytra));
    for (x, y) in to.pixels() {
        let across = (x - to.x) * from.width / to.width;
        let down = (y - to.y) * from.height / to.height;
        picture[(x, y)] = picture[(from.x + across, from.y + down)];
    }
    wings::shape(picture, canvas, true);
}

/// Carries on what's on the outside of the cape around the edges, and gives the lining its colour.
pub fn fill_around(picture: &mut Picture, canvas: Canvas) {
    let layout = Layout::of(canvas);
    let outside = layout.face(BodyPartType::Cape, Side::Back).expect("capes have an outside").rect;
    let color = average(outside.pixels().map(|at| picture[at]));
    let around = |face: &&Face| face.part == BodyPartType::Cape && face.side != Side::Back;
    for Face { side, rect, .. } in layout.faces().iter().filter(around) {
        for (x, y) in rect.pixels() {
            let (across, down) = (x - rect.x, y - rect.y);
            let from = match side {
                Side::Top => (across, 0),
                Side::Bottom => (across, outside.height - 1),
                Side::Left => (0, down),
                Side::Right => (outside.width - 1, down),
                _ => {
                    picture[(x, y)] = color;
                    continue;
                },
            };
            picture[(x, y)] = picture[(outside.x + from.0, outside.y + from.1)];
        }
    }
}

impl Document {
    pub fn blank_cape(scale: i32) -> Self {
        let canvas = Canvas::Cape { scale };
        let mut cape = blank(canvas, |_| true);
        wings::shape(&mut cape, canvas, true);
        Self::new(
            canvas,
            vec![
                vec![(cape, DEFAULT_DURATION)],
                vec![(Picture::empty(canvas.size()), DEFAULT_DURATION)],
            ],
        )
    }

    /// Opens any cape. One of a size that isn't drawn at becomes the nearest that is.
    pub fn from_cape(cape: &Cape) -> Self {
        let canvas = Canvas::Cape {
            scale: scale_for(cape.frames[0].picture.width() as i32),
        };
        let pictures = |frames: &[CapeFrame]| {
            let picture = |frame: &CapeFrame| {
                let picture = Picture::from_image(&frame.picture);
                let picture = if picture.size() == canvas.size() {
                    picture
                } else {
                    picture.resized(canvas.size())
                };
                (picture, frame.duration)
            };
            frames.iter().map(picture).collect::<Vec<_>>()
        };
        let mut overlay = pictures(&cape.overlay);
        if overlay.is_empty() {
            // There's always one to draw on. It's left out again if nothing is
            overlay.push((Picture::empty(canvas.size()), DEFAULT_DURATION));
        }
        Self::new(canvas, vec![pictures(&cape.frames), overlay])
    }

    pub fn to_cape(&self) -> Cape {
        let frames = |sheet: usize| {
            let frame = |frame: &Frame| CapeFrame {
                picture: Arc::new(frame.flattened().to_image()),
                duration: frame.duration,
            };
            self.frames_of(sheet).iter().map(frame).collect::<Vec<_>>()
        };
        Cape {
            frames: frames(CAPE),
            overlay: if self.has_overlay() {
                frames(OVERLAY)
            } else {
                Vec::new()
            },
            from_pandora: true,
        }
    }

    /// Whether there's anything on the overlay, in any of its frames.
    pub fn has_overlay(&self) -> bool {
        self.frames_of(OVERLAY).iter().any(|frame| !frame.flattened().is_empty())
    }

    /// The sheet that's being drawn on, of those a cape has.
    pub fn sheet(&self) -> usize {
        self.state.sheet
    }

    pub fn frames_of(&self, sheet: usize) -> &[Frame] {
        self.state.sheets.get(sheet).map_or(&[], |sheet| &sheet.frames)
    }

    /// The frames of the sheet that's being drawn on.
    pub fn frames(&self) -> &[Frame] {
        self.frames_of(self.sheet())
    }

    pub fn current_frame(&self) -> usize {
        self.current_frame_of(self.sheet())
    }

    pub fn current_frame_of(&self, sheet: usize) -> usize {
        self.state.sheets.get(sheet).map_or(0, |sheet| sheet.current)
    }

    /// How many more frames fit in the cape. There's only the one of anything else.
    pub fn room_for_frames(&self) -> usize {
        if self.kind() != Kind::Cape {
            return 0;
        }
        let used: usize = self.state.sheets.iter().map(|sheet| sheet.frames.len()).sum();
        most_frames(self.canvas()).saturating_sub(used)
    }

    pub fn select_sheet(&mut self, sheet: usize) {
        if sheet < self.state.sheets.len() && sheet != self.state.sheet {
            self.commit();
            self.state.sheet = sheet;
            self.version += 1;
        }
    }

    pub fn select_frame(&mut self, frame: usize) {
        if frame < self.frames().len() && frame != self.current_frame() {
            self.commit();
            self.state.sheet_mut().current = frame;
            self.version += 1;
        }
    }

    /// Adds an empty frame after the current one.
    pub fn add_frame(&mut self) {
        let picture = Picture::empty(self.canvas().size());
        self.add_pictures(vec![(picture, self.frame().duration)], false);
    }

    pub fn duplicate_frame(&mut self) {
        if self.room_for_frames() == 0 {
            return;
        }
        self.change(|this| {
            let id = this.new_frame_id();
            let sheet = this.state.sheet_mut();
            let copy = Frame {
                id,
                ..sheet.frames[sheet.current].clone()
            };
            sheet.current += 1;
            sheet.frames.insert(sheet.current, copy);
        });
    }

    /// Adds these as frames after the current one, or in place of all there are. Those there's no
    /// room for are left out.
    pub fn add_pictures(&mut self, pictures: Vec<(Picture, u32)>, replace: bool) {
        let room = self.room_for_frames() + if replace { self.frames().len() } else { 0 };
        let pictures: Vec<_> = pictures.into_iter().take(room).collect();
        if self.kind() != Kind::Cape || pictures.is_empty() {
            return;
        }
        self.change(|this| this.place_pictures(pictures, replace));
    }

    fn place_pictures(&mut self, pictures: Vec<(Picture, u32)>, replace: bool) {
        let mut frames = Vec::with_capacity(pictures.len());
        for (picture, duration) in pictures {
            frames.push(Frame {
                id: self.new_frame_id(),
                duration: duration.clamp(*DURATIONS.start(), *DURATIONS.end()),
                layers: vec![Layer::new(self.new_layer_id(), base_layer(Kind::Cape).into(), picture)],
                active: 0,
            });
        }
        let sheet = self.state.sheet_mut();
        if replace {
            sheet.frames = frames;
            sheet.current = 0;
        } else {
            sheet.current += 1;
            sheet.frames.splice(sheet.current..sheet.current, frames);
        }
    }

    /// Whether this many frames fit on a sheet of a cape this large, after those that are there or
    /// in place of them.
    pub fn frames_that_fit(&self, scale: i32, sheet: usize, replace: bool) -> usize {
        let used = |other: &(usize, &Sheet)| other.0 != sheet || !replace;
        let sheets = self.state.sheets.iter().enumerate();
        let used: usize = sheets.filter(used).map(|(_, sheet)| sheet.frames.len()).sum();
        most_frames(Canvas::Cape { scale }).saturating_sub(used)
    }

    /// Puts pictures on a sheet, making the cape this large first. Says whether there was room.
    pub fn import(&mut self, pictures: Vec<(Picture, u32)>, scale: i32, sheet: usize, replace: bool) -> bool {
        let canvas = Canvas::Cape { scale };
        if self.kind() != Kind::Cape || pictures.len() > self.frames_that_fit(scale, sheet, replace) {
            return false;
        }
        self.change(|this| {
            this.resize(canvas);
            this.state.sheet = sheet;
            this.place_pictures(pictures, replace);
        });
        true
    }

    pub fn delete_frame(&mut self) {
        if self.frames().len() > 1 {
            self.change(|this| {
                let sheet = this.state.sheet_mut();
                sheet.frames.remove(sheet.current);
                sheet.current = sheet.current.min(sheet.frames.len() - 1);
            });
        }
    }

    /// Moves a frame to another place, and goes on drawing on that one.
    pub fn move_frame(&mut self, from: usize, to: usize) {
        let count = self.frames().len();
        if from != to && from < count && to < count {
            self.change(|this| {
                let sheet = this.state.sheet_mut();
                let frame = sheet.frames.remove(from);
                sheet.frames.insert(to, frame);
                sheet.current = to;
            });
        }
    }

    pub fn reverse_frames(&mut self) {
        self.change(|this| {
            let sheet = this.state.sheet_mut();
            sheet.frames.reverse();
            sheet.current = sheet.frames.len() - 1 - sheet.current;
        });
    }

    /// Sets how long the current frame is shown, or every frame of the sheet.
    pub fn set_duration(&mut self, duration: u32, every: bool) {
        let duration = duration.clamp(*DURATIONS.start(), *DURATIONS.end());
        self.change(|this| {
            let sheet = this.state.sheet_mut();
            for (index, frame) in sheet.frames.iter_mut().enumerate() {
                if every || index == sheet.current {
                    frame.duration = duration;
                }
            }
        });
    }

    /// Puts a copy of the active layer on top of every other frame of the sheet.
    pub fn copy_layer_to_frames(&mut self) {
        let layer = self.active_layer().clone();
        self.change(|this| {
            let current = this.current_frame();
            for index in (0..this.frames().len()).filter(|index| *index != current) {
                let id = this.new_layer_id();
                let frame = &mut this.state.sheet_mut().frames[index];
                frame.layers.push(Layer { id, ..layer.clone() });
                frame.active = frame.layers.len() - 1;
            }
        });
    }

    /// Makes a cape or ears larger or smaller, along with what's on them. Frames there's then no room
    /// for have to go first.
    pub fn set_scale(&mut self, scale: i32) {
        let canvas = self.canvas().with_scale(scale);
        let frames: usize = self.state.sheets.iter().map(|sheet| sheet.frames.len()).sum();
        let fits = self.kind() != Kind::Cape || frames <= most_frames(canvas);
        if self.canvas() == canvas || !fits {
            return;
        }
        self.change(|this| this.resize(canvas));
    }

    fn resize(&mut self, canvas: Canvas) {
        if self.state.canvas == canvas {
            return;
        }
        self.state.canvas = canvas;
        let frames = self.state.sheets.iter_mut().flat_map(|sheet| &mut sheet.frames);
        for layer in frames.flat_map(|frame| &mut frame.layers) {
            layer.pixels = Arc::new(layer.pixels.resized(canvas.size()));
        }
    }

    /// Leaves nothing on the overlay, in any of its frames.
    pub fn remove_overlay(&mut self) {
        if self.kind() == Kind::Cape {
            self.change(|this| {
                let empty = Picture::empty(this.canvas().size());
                let current = std::mem::replace(&mut this.state.sheet, OVERLAY);
                this.place_pictures(vec![(empty, DEFAULT_DURATION)], true);
                this.state.sheet = current;
            });
        }
    }

    /// Draws the cape onto its wings in each frame, or only in those that have nothing there.
    pub fn add_wings(&mut self, only_missing: bool) {
        if self.kind() != Kind::Cape {
            return;
        }
        self.change(|this| {
            let canvas = this.canvas();
            for frame in &mut this.state.sheets[CAPE].frames {
                let mut picture = frame.flattened();
                if !only_missing || !wings::are_drawn(&picture, canvas) {
                    draw_wings(&mut picture, canvas);
                    replace_wings(frame, &picture, canvas);
                }
            }
        });
    }

    /// Cuts the wings to their shape in each frame that has them drawn on all over.
    pub fn shape_wings(&mut self) {
        if self.kind() != Kind::Cape {
            return;
        }
        self.change(|this| {
            let canvas = this.canvas();
            for frame in &mut this.state.sheets[CAPE].frames {
                let mut picture = frame.flattened();
                if wings::are_boxes(&picture, canvas) {
                    wings::shape(&mut picture, canvas, true);
                    replace_wings(frame, &picture, canvas);
                }
            }
        });
    }
}

/// Has a frame's wings look like those of a picture. They're all on one layer then, as what's on
/// others would be seen through where they're empty.
fn replace_wings(frame: &mut Frame, picture: &Picture, canvas: Canvas) {
    let layers = &mut frame.layers;
    let on = layers.iter().rposition(|layer| layer.visible && layer.opacity >= 1.0).unwrap_or(0);
    (layers[on].visible, layers[on].opacity) = (true, 1.0);
    for (index, layer) in layers.iter_mut().enumerate().filter(|(_, layer)| layer.visible) {
        let pixels = Arc::make_mut(&mut layer.pixels);
        wings::clear(pixels, canvas);
        if index == on {
            for at in wings::pixels(canvas) {
                pixels[at] = picture[at];
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{CAPE, OVERLAY, most_frames, scale_for};
    use crate::{
        cape::{Cape, DEFAULT_DURATION, is_from_pandora},
        skin_editor::{
            color::Rgba,
            document::{Brush, Document, Ink, Problem},
            layout::{Canvas, PixelRect},
            picture::Picture,
            wings,
        },
    };

    const RED: Rgba = [255, 0, 0, 255];
    const BLUE: Rgba = [0, 0, 255, 255];

    fn dot(document: &mut Document, x: i32, y: i32, color: Rgba) {
        let brush = Brush {
            ink: Ink::Color(color),
            size: 1,
            round: false,
            mirror: false,
            within: None,
        };
        document.begin();
        document.paint(x, y, &brush);
        document.commit();
    }

    fn row(document: &Document) -> Vec<Rgba> {
        document.frames().iter().map(|frame| frame.flattened()[(3, 3)]).collect()
    }

    fn filled(color: Rgba) -> Picture {
        let mut picture = Picture::empty((64, 32));
        picture.pixels_mut().fill(color);
        picture
    }

    #[test]
    fn frames_are_drawn_on_their_own() {
        let mut document = Document::blank_cape(1);
        let blank = row(&document)[0];
        document.duplicate_frame();
        dot(&mut document, 3, 3, RED);
        assert_eq!((document.current_frame(), row(&document)), (1, vec![blank, RED]));
        document.select_frame(0);
        dot(&mut document, 3, 3, BLUE);
        assert_eq!(row(&document), [BLUE, RED]);

        // Undoing goes back to where the change was made
        document.select_frame(1);
        document.undo();
        assert_eq!((document.current_frame(), row(&document)), (0, vec![blank, RED]));
        document.redo();

        document.move_frame(0, 1);
        assert_eq!((document.current_frame(), row(&document)), (1, vec![RED, BLUE]));
        document.reverse_frames();
        assert_eq!((document.current_frame(), row(&document)), (0, vec![BLUE, RED]));
        document.delete_frame();
        document.delete_frame();
        assert_eq!(row(&document), [RED], "one always stays");
    }

    #[test]
    fn the_overlay_has_frames_of_its_own() {
        let mut document = Document::blank_cape(1);
        assert!(!document.has_overlay());
        assert!(document.to_cape().overlay.is_empty(), "an empty one isn't written");

        document.select_sheet(OVERLAY);
        document.add_frame();
        dot(&mut document, 3, 3, RED);
        assert_eq!((document.frames().len(), document.frames_of(CAPE).len()), (2, 1));
        document.set_duration(40, false);
        document.select_sheet(CAPE);
        assert_eq!(document.current_frame(), 0);

        let png = document.to_png();
        assert!(is_from_pandora(&png));
        let cape = Cape::read(&png).unwrap();
        assert_eq!((cape.frames.len(), cape.overlay.len()), (1, 2));
        assert_eq!((cape.overlay[0].duration, cape.overlay[1].duration), (DEFAULT_DURATION, 40));
        let opened = Document::from_cape(&cape);
        assert_eq!(opened.to_cape(), cape);
        assert!(!opened.has_unsaved_changes());
    }

    #[test]
    fn choosing_a_frame_is_not_a_change() {
        let mut document = Document::blank_cape(1);
        document.duplicate_frame();
        document.mark_saved(document.state_id());
        let version = document.version();
        document.select_frame(0);
        document.select_sheet(OVERLAY);
        assert!(!document.has_unsaved_changes());
        assert!(document.version() > version, "though there's something else to show");
        document.undo();
        assert_eq!(document.frames().len(), 1);
    }

    #[test]
    fn pictures_become_frames() {
        let mut document = Document::blank_cape(1);
        document.add_pictures(vec![(filled(RED), 5), (filled(BLUE), 70)], false);
        assert_eq!(document.frames().len(), 3);
        assert_eq!(document.frames()[1].duration, 20, "no shorter than is worth showing");
        document.add_pictures(vec![(filled(BLUE), 70)], true);
        assert_eq!((document.current_frame(), row(&document)), (0, vec![BLUE]));
        document.undo();
        assert_eq!(document.frames().len(), 3);

        // The largest capes have the least room, and the overlay's frame is one of them
        let mut document = Document::blank_cape(8);
        assert_eq!(most_frames(document.canvas()), 32);
        document.add_pictures(vec![(Picture::empty((512, 256)), 100); 40], true);
        assert_eq!((document.frames().len(), document.room_for_frames()), (31, 0));
        document.duplicate_frame();
        document.add_frame();
        assert_eq!(document.frames().len(), 31);
    }

    #[test]
    fn capes_change_size_with_what_is_on_them() {
        let mut document = Document::blank_cape(1);
        dot(&mut document, 3, 3, RED);
        document.set_scale(4);
        assert_eq!(document.canvas().size(), (256, 128));
        let red = document.flattened().pixels().iter().filter(|pixel| **pixel == RED).count();
        assert_eq!(red, 16);
        document.set_scale(1);
        assert_eq!(row(&document), [RED]);
        document.undo();
        document.undo();
        assert_eq!(document.canvas(), Canvas::Cape { scale: 1 });

        for _ in 0..40 {
            document.duplicate_frame();
        }
        document.set_scale(8);
        assert_eq!(document.canvas(), Canvas::Cape { scale: 1 }, "there's no room for that many");
        assert_eq!([22, 64, 65, 200, 2048].map(scale_for), [1, 1, 2, 4, 8]);
    }

    #[test]
    fn missing_wings_are_noticed_and_drawn() {
        let mut document = Document::blank_cape(2);
        assert_eq!(document.problems(&document.flattened()), []);
        document.duplicate_frame();
        document.begin();
        document.clear(PixelRect::between((44, 0), (127, 63)));
        document.commit();
        dot(&mut document, 2, 2, RED);
        assert_eq!(document.problems(&document.flattened()), [Problem::NoWings]);
        document.fix(Problem::NoWings);
        let picture = document.flattened();
        assert!(wings::are_drawn(&picture, document.canvas()));
        assert_eq!(document.problems(&picture), []);
        assert_eq!(picture[(72, 4)], RED, "the top corner of the cape is that of the wing");
        assert_eq!(picture[(91, 4)][3], 0, "which isn't as wide there");
        document.undo();

        document.select_sheet(OVERLAY);
        assert_eq!(document.problems(&document.flattened()), [], "an overlay needn't have any");
    }

    #[test]
    fn wings_drawn_on_all_over_can_be_cut_to_shape() {
        // Which is how they were made before, and with other tools
        let mut document = Document::blank_cape(1);
        document.add_pictures(vec![(filled(RED), 100), (filled(RED), 100)], true);
        document.add_layer();
        dot(&mut document, 45, 2, BLUE);
        assert_eq!(document.problems(&document.flattened()), [Problem::BoxWings]);
        document.fix(Problem::BoxWings);
        for frame in document.frames() {
            let picture = frame.flattened();
            assert_eq!((picture[(40, 10)], picture[(45, 2)][3], picture[(30, 10)][3]), (RED, 0, 0));
            assert_eq!(picture[(3, 3)], RED);
        }
        assert_eq!(document.problems(&document.flattened()), []);
    }

    #[test]
    fn a_layer_can_go_on_every_frame() {
        let mut document = Document::blank_cape(1);
        document.duplicate_frame();
        document.duplicate_frame();
        document.add_layer();
        dot(&mut document, 3, 3, RED);
        document.copy_layer_to_frames();
        assert_eq!(row(&document), [RED; 3]);
        assert!(document.frames().iter().all(|frame| frame.layers().len() == 2));
        document.set_duration(250, true);
        assert!(document.frames().iter().all(|frame| frame.duration == 250));
        document.undo();
        document.undo();
        assert_eq!(row(&document).iter().filter(|color| **color == RED).count(), 1);
    }
}
