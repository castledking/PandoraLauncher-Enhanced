//! The shape of the wings that come with a cape.
//!
//! The game's elytra are two plain boxes. What makes wings of them is that the picture is empty
//! around an outline, which Minecraft's own capes all share: a curved sheet on the outside, narrow
//! rims where it reaches the edges of the box, and nothing on the inside.

use super::{
    color::TRANSPARENT,
    layout::{Canvas, Face, Layout, Side},
    picture::Picture,
};
use crate::skin_renderer::BodyPartType;

/// The outside of a wing, in pixels of an ordinary cape.
const WIDTH: i32 = 10;
const HEIGHT: i32 = 20;
/// How far the wing goes from its outside to its inside.
const DEPTH: i32 = 2;

/// Where the wing begins and ends in each row, as on Minecraft's own capes. That's counted from its
/// outer edge: across the narrow side there, then the outside, and then the side where both wings
/// meet.
const ROWS: [(i32, i32); HEIGHT as usize] = [
    (0, 8),
    (0, 9),
    (1, 10),
    (1, 10),
    (1, 10),
    (1, 11),
    (1, 11),
    (1, 11),
    (1, 11),
    (2, 13),
    (2, 13),
    (2, 13),
    (2, 13),
    (2, 13),
    (3, 13),
    (3, 13),
    (3, 13),
    (4, 13),
    (4, 13),
    (5, 13),
];

/// Whether the wing covers a place on its sheet, unfolded as in [`ROWS`]. Larger capes have the same
/// steps along the edges, which is what makes feathers of them.
fn covers(across: i32, down: i32) -> bool {
    let (begins, ends) = ROWS[down as usize];
    (begins..ends).contains(&across)
}

/// Whether there's anything of the wing at a place on one of its faces, counted from the top left
/// corner of that.
fn is_on_face(side: Side, (across, down): (i32, i32)) -> bool {
    // The top and bottom are folded away from the outside, which turns them around
    let outside = DEPTH + WIDTH - 1 - across;
    match side {
        Side::Left => covers(across, down),
        Side::Back => covers(DEPTH + across, down),
        Side::Right => covers(DEPTH + WIDTH + across, down),
        // It's as deep as the box where it's fastened, and half of that from there on
        Side::Top => covers(outside, 0) && (down == 0 || across >= WIDTH - DEPTH),
        Side::Bottom => covers(outside, HEIGHT - 1) && down == 0,
        Side::Front => false,
    }
}

fn faces(canvas: Canvas) -> impl Iterator<Item = &'static Face> {
    Layout::of(canvas).faces().iter().filter(|face| face.part == BodyPartType::Elytra)
}

/// The pixels of the canvas that are part of a wing with the usual shape.
pub fn pixels(canvas: Canvas) -> impl Iterator<Item = (i32, i32)> {
    let scale = canvas.scale();
    faces(canvas).flat_map(move |face| {
        let place = move |(x, y): (i32, i32)| ((x - face.rect.x) / scale, (y - face.rect.y) / scale);
        face.rect.pixels().filter(move |at| is_on_face(face.side, place(*at)))
    })
}

/// Cuts what's on the outside of the wings to their shape, and leaves nothing on the inside. The
/// narrow sides carry on what's next to them, or are left empty as well.
pub fn shape(picture: &mut Picture, canvas: Canvas, with_sides: bool) {
    let outside = Layout::of(canvas)
        .face(BodyPartType::Elytra, Side::Back)
        .expect("they have an outside")
        .rect;
    let (right, bottom) = (outside.width - 1, outside.height - 1);
    let mut shaped = Vec::new();
    for at in pixels(canvas) {
        let face = Layout::of(canvas).face_at(at.0, at.1).expect("it's on one of them");
        let (across, down) = (at.0 - face.rect.x, at.1 - face.rect.y);
        let from = match face.side {
            Side::Back => (across, down),
            _ if !with_sides => continue,
            Side::Left => (0, down),
            Side::Right => (right, down),
            Side::Top => (right - across, 0),
            Side::Bottom => (right - across, bottom),
            Side::Front => continue,
        };
        shaped.push((at, picture[(outside.x + from.0, outside.y + from.1)]));
    }
    clear(picture, canvas);
    for (at, color) in shaped {
        picture[at] = color;
    }
}

pub fn clear(picture: &mut Picture, canvas: Canvas) {
    for at in faces(canvas).flat_map(|face| face.rect.pixels()) {
        picture[at] = TRANSPARENT;
    }
}

/// Whether there's anything on the wings.
pub fn are_drawn(picture: &Picture, canvas: Canvas) -> bool {
    faces(canvas).flat_map(|face| face.rect.pixels()).any(|at| picture[at][3] > 0)
}

/// Whether the outside of the wings is drawn on all over, which has them look like the boxes they
/// are.
pub fn are_boxes(picture: &Picture, canvas: Canvas) -> bool {
    let mut outside = faces(canvas).filter(|face| face.side == Side::Back).flat_map(|face| face.rect.pixels());
    outside.all(|at| picture[at][3] > 0)
}

#[cfg(test)]
mod tests {
    use super::{are_boxes, are_drawn, pixels, shape};
    use crate::skin_editor::{layout::Canvas, picture::Picture};

    /// Rows of the picture from the first column of the wings to the last.
    fn drawn(picture: &Picture, scale: i32) -> Vec<String> {
        let row = |y| (22 * scale..46 * scale).map(move |x| if picture[(x, y)][3] > 0 { '#' } else { '.' });
        (0..22 * scale).map(|y| row(y).collect()).collect()
    }

    #[test]
    fn ordinary_wings_have_the_outline_of_the_games_own() {
        let canvas = Canvas::Cape { scale: 1 };
        let mut picture = Picture::empty(canvas.size());
        for at in pixels(canvas) {
            picture[at] = [1, 2, 3, 255];
        }
        assert_eq!(
            drawn(&picture, 1),
            [
                "......#############.....".to_owned(),
                "..........##............".into(),
                "............########....".into(),
                "............#########...".into(),
                ".............#########..".into(),
                ".............#########..".into(),
                ".............#########..".into(),
                ".............##########.".into(),
                ".............##########.".into(),
                ".............##########.".into(),
                ".............##########.".into(),
                "#.............##########".into(),
                "#.............##########".into(),
                "#.............##########".into(),
                "#.............##########".into(),
                "#.............##########".into(),
                "#..............#########".into(),
                "#..............#########".into(),
                "#..............#########".into(),
                "#...............########".into(),
                "#...............########".into(),
                "#................#######".into(),
            ]
        );
    }

    #[test]
    fn larger_wings_have_the_same_shape() {
        let ordinary: Vec<_> = pixels(Canvas::Cape { scale: 1 }).collect();
        for scale in [2, 4, 8] {
            let larger: Vec<_> = pixels(Canvas::Cape { scale }).collect();
            assert_eq!(larger.len() as i32, ordinary.len() as i32 * scale * scale);
            assert!(larger.iter().all(|(x, y)| ordinary.contains(&(x / scale, y / scale))));
        }
    }

    #[test]
    fn wings_are_cut_to_shape() {
        const RED: [u8; 4] = [255, 0, 0, 255];
        const BLUE: [u8; 4] = [0, 0, 255, 255];
        let canvas = Canvas::Cape { scale: 2 };
        let mut picture = Picture::empty(canvas.size());
        assert!(!are_drawn(&picture, canvas) && !are_boxes(&picture, canvas));
        for y in 0..64 {
            for x in 0..128 {
                picture[(x, y)] = if x < 82 { RED } else { BLUE };
            }
        }
        assert!(are_boxes(&picture, canvas));

        let mut overlay = picture.clone();
        shape(&mut picture, canvas, true);
        assert!(are_drawn(&picture, canvas) && !are_boxes(&picture, canvas));
        assert_eq!((picture[(76, 20)], picture[(88, 40)]), (RED, BLUE), "the outside stays");
        assert_eq!((picture[(91, 5)][3], picture[(73, 42)][3]), (0, 0), "around it is empty");
        assert_eq!(picture[(58, 20)][3], 0, "and so is the inside");
        // The outer side is next to the left of the outside, the inner one next to its right
        assert_eq!((picture[(71, 10)], picture[(44, 40)]), (RED, BLUE));
        assert_eq!(picture[(5, 5)], RED, "the cape is left alone");

        shape(&mut overlay, canvas, false);
        assert_eq!((overlay[(76, 20)], overlay[(71, 10)][3], overlay[(44, 40)][3]), (RED, 0, 0));
    }
}
