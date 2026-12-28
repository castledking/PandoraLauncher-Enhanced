//! Drawing ears, which are a front and a back with narrow edges between them.

use image::RgbaImage;

use super::{
    color::shade,
    document::{Document, blank},
    layout::{Canvas, Face, Kind, Layout, Side},
    picture::Picture,
};
use crate::{ears, skin_renderer::BodyPartType};

/// The sizes to choose from, as how many times as large as ordinary ears they are. Others are left
/// as they are.
pub const SCALES: [i32; 5] = [1, 2, 4, 8, 16];

impl Document {
    pub fn blank_ears() -> Self {
        let canvas = Canvas::Ears { scale: 1 };
        let mut pixels = blank(canvas, |_| true);
        for face in Layout::of(canvas).faces() {
            // There's no space between them on the picture that would tell them apart
            let darker = match face.side {
                Side::Front => 0.0,
                Side::Back => -0.15,
                _ => -0.3,
            };
            for at in face.rect.pixels() {
                pixels[at] = shade(pixels[at], darker);
            }
        }
        Self::new(canvas, vec![vec![(pixels, 0)]])
    }

    /// Opens the picture of ears that [`ears::read`] made of a file.
    pub fn from_ears(ears: &RgbaImage) -> Self {
        let scale = (ears.width() / ears::WIDTH) as i32;
        Self::new(Canvas::Ears { scale }, vec![vec![(Picture::from_image(ears), 0)]])
    }

    /// Copies the front of the ears to their back, for them to have the same shape from behind, and
    /// carries on what's along its sides around the edges.
    pub fn copy_front_around(&mut self) {
        if self.kind() != Kind::Ears {
            return;
        }
        self.change(|this| {
            let layout = Layout::of(this.canvas());
            let front = layout.face(BodyPartType::Ears, Side::Front).expect("ears have a front").rect;
            for Face { side, rect, .. } in layout.faces() {
                for (x, y) in rect.pixels() {
                    let (across, down) = (x - rect.x, y - rect.y);
                    let from = match side {
                        Side::Front => (across, down),
                        Side::Top => (across, 0),
                        Side::Bottom => (across, front.height - 1),
                        Side::Right => (0, down),
                        Side::Left => (front.width - 1, down),
                        Side::Back => (front.width - 1 - across, down),
                    };
                    let color = this.original(front.x + from.0, front.y + from.1);
                    this.set(x, y, color);
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use image::{Rgba, RgbaImage};
    use schema::minecraft_profile::SkinVariant;

    use crate::{
        ears,
        skin_editor::{
            color::Rgba as Color,
            document::{Brush, Document, FillArea, Ink},
            layout::{Canvas, Kind, Side},
        },
        skin_renderer::{BodyPartType, IdlePose, SkinProjection},
    };

    const RED: Color = [255, 0, 0, 255];

    fn dot(document: &mut Document, at: (i32, i32), color: Color, mirror: bool) {
        let brush = Brush {
            ink: Ink::Color(color),
            size: 1,
            round: false,
            mirror,
            within: None,
        };
        document.begin();
        document.paint(at.0, at.1, &brush);
        document.commit();
    }

    #[test]
    fn ears_are_saved_the_way_they_were_drawn() {
        let mut document = Document::blank_ears();
        assert_eq!((document.kind(), document.canvas().size()), (Kind::Ears, (14, 7)));
        dot(&mut document, (1, 1), RED, true);
        dot(&mut document, (3, 3), [0; 4], false);
        // Outside of what's shown
        dot(&mut document, (0, 0), RED, false);
        let saved = ears::read(&document.to_png()).unwrap();
        let at = |x, y| saved.get_pixel(x, y).0;
        assert_eq!([at(1, 1), at(6, 1), at(3, 3), at(0, 0)], [RED, RED, [0; 4], [0; 4]]);
        assert_eq!(at(9, 3)[3], 255);

        let reopened = Document::from_ears(&saved);
        assert_eq!(reopened.to_png(), document.to_png());
        assert!(!reopened.has_unsaved_changes());
        assert!(reopened.problems(&reopened.flattened()).is_empty());
    }

    #[test]
    fn ears_are_solid_or_not_there_once_saved() {
        let mut document = Document::blank_ears();
        document.begin();
        document.fill(1, 1, FillArea::Part, Ink::Color([0; 4]), false);
        document.commit();
        dot(&mut document, (2, 2), [10, 20, 30, 10], false);
        dot(&mut document, (3, 3), [10, 20, 30, 128], false);
        let finished = document.finished();
        assert_eq!((finished[(2, 2)], finished[(3, 3)]), ([0; 4], [10, 20, 30, 255]));
        assert_eq!(document.flattened()[(3, 3)][3], 128, "what's drawn stays as it is");
        assert_eq!(finished, Document::from_ears(&ears::read(&document.to_png()).unwrap()).finished());
    }

    #[test]
    fn ears_of_any_size_open_and_can_be_resized() {
        for scale in [1, 3, 16] {
            let picture = RgbaImage::from_fn(14 * scale, 7 * scale, |x, y| Rgba([x as u8, y as u8, 7, 255]));
            let document = Document::from_ears(&picture);
            assert_eq!(document.canvas(), Canvas::Ears { scale: scale as i32 });
            assert_eq!(document.finished().to_image(), picture);
        }
        let mut document = Document::blank_ears();
        dot(&mut document, (1, 1), RED, false);
        document.set_scale(4);
        assert_eq!(document.canvas().size(), (56, 28));
        assert_eq!((document.flattened()[(4, 4)], document.flattened()[(7, 7)]), (RED, RED));
        assert_ne!(document.flattened()[(8, 7)], RED);
        document.undo();
        assert_eq!(document.canvas().size(), (14, 7));
        // What only capes have does nothing to them
        document.duplicate_frame();
        document.add_wings(false);
        document.remove_overlay();
        assert_eq!((document.frames().len(), document.can_redo()), (1, true));
    }

    /// Goes by where everything is on the player, as that's what has to look right.
    #[test]
    fn the_front_goes_on_around_the_edges() {
        let scale = 2;
        let mut picture = RgbaImage::new(14 * scale, 7 * scale);
        for (x, y) in (2..14).flat_map(|y| (2..14).map(move |x| (x, y))) {
            picture.put_pixel(x, y, Rgba([x as u8 * 9, y as u8 * 9, 7, 255]));
        }
        let mut document = Document::from_ears(&picture);
        document.copy_front_around();
        let drawn = document.finished();

        // The colours that are seen from there, by side, with how far across and down they are
        let seen = |yaw: f64, pitch: f64| {
            let hidden: Vec<_> = BodyPartType::LIMBS.iter().flat_map(|limb| [limb.0, limb.1]).collect();
            let pose = IdlePose::default();
            let projection = SkinProjection::new(
                SkinVariant::Classic,
                None,
                Some(scale),
                300.0,
                300.0,
                yaw,
                pitch,
                0.0,
                &pose,
                (0.0, 14.0),
                1.0,
                &hidden,
            );
            let mut seen = Vec::new();
            for (x, y) in (0..300).flat_map(|y| (0..300).map(move |x| (x, y))) {
                if let Some(hit) = projection.pick(x as f64 + 0.5, y as f64 + 0.5) {
                    let at = (hit.pixel.0 as i32, hit.pixel.1 as i32);
                    seen.push(((x, y), document.layout().face_at(at.0, at.1).unwrap().side, drawn[at]));
                }
            }
            seen
        };
        let (from_sides, from_ends) = ([(50.0, 0.0), (-50.0, 0.0)], [(0.0, 50.0), (0.0, -50.0)]);
        for (side, views) in [
            (Side::Top, from_ends),
            (Side::Bottom, from_ends),
            (Side::Right, from_sides),
            (Side::Left, from_sides),
        ] {
            // It's turned away in one of the views
            let mut beside = 0;
            for (yaw, pitch) in views {
                let seen = seen(yaw, pitch);
                for ((x, y), _, color) in seen.iter().filter(|(_, seen, _)| *seen == side) {
                    let next = match side {
                        Side::Top | Side::Bottom => [(*x, y - 1), (*x, y + 1)],
                        _ => [(x - 1, *y), (x + 1, *y)],
                    };
                    let front =
                        |(at, other, _): &&((i32, i32), Side, Color)| *other == Side::Front && next.contains(at);
                    for (_, _, other) in seen.iter().filter(front) {
                        assert_eq!(color, other, "{side:?} at {x}, {y}");
                        beside += 1;
                    }
                }
            }
            assert!(beside > 20, "{side:?}: {beside}");
        }

        // Seen from behind, everything is where it is from the front, but flipped over
        let (front, back) = (seen(0.0, 0.0), seen(180.0, 0.0));
        let mut compared = 0;
        for ((x, y), side, color) in &front {
            assert_eq!(*side, Side::Front);
            let behind = back.iter().find(|(at, ..)| *at == (299 - x, *y));
            if let Some((_, side, other)) = behind {
                assert_eq!(*side, Side::Back);
                compared += (color == other) as usize;
            }
        }
        assert!(compared * 100 > front.len() * 97, "{compared} of {}", front.len());
    }
}
