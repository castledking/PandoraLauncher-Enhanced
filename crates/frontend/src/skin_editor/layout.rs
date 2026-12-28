//! How a skin, a cape or ears wrap around the player: which body part and face each pixel is on.

use std::sync::LazyLock;

use schema::minecraft_profile::SkinVariant;

use crate::{
    ears,
    skin_renderer::{BodyPartType, CAPE_BOXES, EAR_BOX, SkinBox, skin_boxes},
};

/// The width and height of a skin, and the width of an ordinary cape.
const SIZE: i32 = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Skin,
    Cape,
    Ears,
}

/// What's drawn on, which decides how large that is and how it goes around the player.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Canvas {
    Skin(SkinVariant),
    /// A cape, along with the wings that are on the same picture.
    Cape {
        /// How many times as wide it is as an ordinary one: one of [`Canvas::SCALES`].
        scale: i32,
    },
    /// Ears, which are both the same drawing.
    Ears {
        /// How many times as wide it is as an ordinary one, up to [`ears::MAX_SCALE`].
        scale: i32,
    },
}

impl Canvas {
    pub const SCALES: [i32; 4] = [1, 2, 4, 8];

    pub fn kind(self) -> Kind {
        match self {
            Self::Skin(_) => Kind::Skin,
            Self::Cape { .. } => Kind::Cape,
            Self::Ears { .. } => Kind::Ears,
        }
    }

    pub fn is_slim(self) -> bool {
        self == Self::Skin(SkinVariant::Slim)
    }

    /// How many pixels there are where an ordinary skin, cape or ear has one, in either direction.
    pub fn scale(self) -> i32 {
        match self {
            Self::Skin(_) => 1,
            Self::Cape { scale } | Self::Ears { scale } => scale,
        }
    }

    pub fn size(self) -> (i32, i32) {
        match self {
            Self::Skin(_) => (SIZE, SIZE),
            Self::Cape { scale } => (SIZE * scale, SIZE / 2 * scale),
            Self::Ears { scale } => (ears::WIDTH as i32 * scale, ears::HEIGHT as i32 * scale),
        }
    }

    /// The same kind of thing with more or fewer pixels. Skins only come in one size.
    pub fn with_scale(self, scale: i32) -> Self {
        match self {
            Self::Skin(_) => self,
            Self::Cape { .. } => Self::Cape { scale },
            Self::Ears { .. } => Self::Ears { scale },
        }
    }

    pub fn contains(self, x: i32, y: i32) -> bool {
        let (width, height) = self.size();
        (0..width).contains(&x) && (0..height).contains(&y)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Top,
    Bottom,
    Right,
    Front,
    Left,
    Back,
}

impl Side {
    const ALL: [Self; 6] = [
        Self::Top,
        Self::Bottom,
        Self::Right,
        Self::Front,
        Self::Left,
        Self::Back,
    ];

    /// This side seen in a mirror: the player's right becomes their left.
    fn mirrored(self) -> Self {
        match self {
            Self::Right => Self::Left,
            Self::Left => Self::Right,
            other => other,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PixelRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl PixelRect {
    /// The rectangle between two pixels, both included, whichever way round they are.
    pub fn between(a: (i32, i32), b: (i32, i32)) -> Self {
        Self {
            x: a.0.min(b.0),
            y: a.1.min(b.1),
            width: (a.0 - b.0).abs() + 1,
            height: (a.1 - b.1).abs() + 1,
        }
    }

    pub fn contains(&self, x: i32, y: i32) -> bool {
        (self.x..self.x + self.width).contains(&x) && (self.y..self.y + self.height).contains(&y)
    }

    /// The part of this that's on the canvas, if any is.
    pub fn on(self, canvas: Canvas) -> Option<Self> {
        let (width, height) = canvas.size();
        let (x0, y0) = (self.x.max(0), self.y.max(0));
        let x1 = (self.x + self.width).min(width);
        let y1 = (self.y + self.height).min(height);
        (x1 > x0 && y1 > y0).then_some(Self {
            x: x0,
            y: y0,
            width: x1 - x0,
            height: y1 - y0,
        })
    }

    pub fn pixels(self) -> impl Iterator<Item = (i32, i32)> {
        (self.y..self.y + self.height).flat_map(move |y| (self.x..self.x + self.width).map(move |x| (x, y)))
    }
}

/// One side of a body part, and where it is on the canvas.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Face {
    pub part: BodyPartType,
    pub side: Side,
    pub rect: PixelRect,
}

impl Face {
    /// The same face on a picture with this many times as many pixels, in either direction.
    fn scaled(self, scale: i32) -> Self {
        let PixelRect { x, y, width, height } = self.rect;
        Self {
            rect: PixelRect {
                x: x * scale,
                y: y * scale,
                width: width * scale,
                height: height * scale,
            },
            ..self
        }
    }
}

/// The six sides of a part's box, unfolded the way the game does.
pub fn box_faces(skin_box: SkinBox) -> [Face; 6] {
    let SkinBox { part, x, y, .. } = skin_box;
    let [x, y, w, h, d] = [x, y, skin_box.width, skin_box.height, skin_box.depth].map(|size| size as i32);
    Side::ALL.map(|side| {
        let (x, y, width, height) = match side {
            Side::Top => (x + d, y, w, d),
            Side::Bottom => (x + d + w, y, w, d),
            Side::Right => (x, y + d, d, h),
            Side::Front => (x + d, y + d, w, h),
            Side::Left => (x + d + w, y + d, d, h),
            Side::Back => (x + 2 * d + w, y + d, w, h),
        };
        Face {
            part,
            side,
            rect: PixelRect { x, y, width, height },
        }
    })
}

/// Every face of what's drawn, and which one each pixel belongs to.
pub struct Layout {
    canvas: Canvas,
    faces: Vec<Face>,
    by_pixel: Vec<Option<u8>>,
    used: PixelRect,
}

impl Layout {
    fn new(canvas: Canvas) -> Self {
        let faces: Vec<_> = match canvas {
            Canvas::Skin(_) => skin_boxes(canvas.is_slim()).flat_map(box_faces).collect(),
            Canvas::Cape { scale } => CAPE_BOXES.into_iter().flat_map(|cape| cape_faces(cape, scale)).collect(),
            Canvas::Ears { scale } => box_faces(EAR_BOX).into_iter().map(|face| face.scaled(scale)).collect(),
        };
        let (width, height) = canvas.size();
        let mut by_pixel = vec![None; (width * height) as usize];
        for (index, face) in faces.iter().enumerate() {
            for (x, y) in face.rect.pixels() {
                by_pixel[(y * width + x) as usize] = Some(index as u8);
            }
        }
        let used = {
            let rects = || faces.iter().map(|face| face.rect);
            let right = rects().map(|rect| rect.x + rect.width - 1).max().unwrap_or_default();
            let bottom = rects().map(|rect| rect.y + rect.height - 1).max().unwrap_or_default();
            PixelRect::between((0, 0), (right, bottom))
        };
        Self {
            canvas,
            faces,
            by_pixel,
            used,
        }
    }

    pub fn of(canvas: Canvas) -> &'static Self {
        static CLASSIC: LazyLock<Layout> = LazyLock::new(|| Layout::new(Canvas::Skin(SkinVariant::Classic)));
        static SLIM: LazyLock<Layout> = LazyLock::new(|| Layout::new(Canvas::Skin(SkinVariant::Slim)));
        static CAPES: [LazyLock<Layout>; Canvas::SCALES.len()] = [
            LazyLock::new(|| Layout::new(Canvas::Cape { scale: 1 })),
            LazyLock::new(|| Layout::new(Canvas::Cape { scale: 2 })),
            LazyLock::new(|| Layout::new(Canvas::Cape { scale: 4 })),
            LazyLock::new(|| Layout::new(Canvas::Cape { scale: 8 })),
        ];
        // They're small enough for all of them to be there once one is
        static EARS: LazyLock<[Layout; ears::MAX_SCALE as usize]> = LazyLock::new(|| {
            std::array::from_fn(|index| {
                Layout::new(Canvas::Ears {
                    scale: index as i32 + 1,
                })
            })
        });
        match canvas {
            Canvas::Skin(SkinVariant::Slim) => &SLIM,
            Canvas::Skin(_) => &CLASSIC,
            Canvas::Cape { scale } => {
                let index = Canvas::SCALES.iter().position(|known| *known == scale);
                &CAPES[index.expect("only capes of these sizes are drawn")]
            },
            Canvas::Ears { scale } => &EARS[scale as usize - 1],
        }
    }

    pub fn canvas(&self) -> Canvas {
        self.canvas
    }

    /// The part of the canvas that has all of the faces. There's nothing on the rest of a cape.
    pub fn used(&self) -> PixelRect {
        self.used
    }

    pub fn faces(&self) -> &[Face] {
        &self.faces
    }

    pub fn face(&self, part: BodyPartType, side: Side) -> Option<&Face> {
        self.faces.iter().find(|face| face.part == part && face.side == side)
    }

    /// The face a pixel is on, or nothing for what the game never shows.
    pub fn face_at(&self, x: i32, y: i32) -> Option<&Face> {
        let width = self.canvas.size().0;
        let index = self.canvas.contains(x, y).then(|| self.by_pixel[(y * width + x) as usize]).flatten()?;
        Some(&self.faces[index as usize])
    }

    /// The pixel in the same place on the player's other side.
    pub fn mirrored(&self, x: i32, y: i32) -> Option<(i32, i32)> {
        let face = self.face_at(x, y)?;
        if face.part == BodyPartType::Elytra {
            // Both wings show the same drawing, so it's already on the other one
            return Some((x, y));
        }
        let other = self.face(face.part.mirrored(), face.side.mirrored())?;
        let across = x - face.rect.x;
        Some((other.rect.x + other.rect.width - 1 - across, other.rect.y + y - face.rect.y))
    }
}

/// The faces of a cape or the wings. A cape is turned around to hang on the player's back, which
/// makes its front the outside and its right the player's left.
fn cape_faces(cape: SkinBox, scale: i32) -> impl Iterator<Item = Face> {
    box_faces(cape).into_iter().map(move |face| {
        let side = match (face.part, face.side) {
            (BodyPartType::Cape, Side::Front) => Side::Back,
            (BodyPartType::Cape, Side::Back) => Side::Front,
            (BodyPartType::Cape, side) => side.mirrored(),
            (_, side) => side,
        };
        Face { side, ..face }.scaled(scale)
    })
}

/// Where to take each column of a face from when its arm is made this wide.
fn arm_column(width: i32, across: i32) -> i32 {
    if width == 3 {
        // Dropping an inner column keeps both edges, where cuffs and outlines are
        [0, 1, 3][across as usize]
    } else {
        [0, 1, 1, 2][across as usize]
    }
}

/// Calls `copy` with where each pixel of the arms comes from and goes to when switching to
/// `variant` from the other one.
pub fn convert_arms(variant: SkinVariant, mut copy: impl FnMut((i32, i32), (i32, i32))) {
    let skin = |variant| Layout::of(Canvas::Skin(variant));
    let (from, to) = match variant {
        SkinVariant::Slim => (skin(SkinVariant::Classic), skin(SkinVariant::Slim)),
        _ => (skin(SkinVariant::Slim), skin(SkinVariant::Classic)),
    };
    for (from, to) in from.faces.iter().zip(&to.faces).filter(|(from, _)| is_arm(from.part)) {
        for (x, y) in to.rect.pixels() {
            let (across, down) = (x - to.rect.x, y - to.rect.y);
            let across = if from.rect.width == to.rect.width {
                across
            } else {
                arm_column(to.rect.width, across)
            };
            copy((from.rect.x + across, from.rect.y + down), (x, y));
        }
    }
}

pub fn is_arm(part: BodyPartType) -> bool {
    matches!(
        part,
        BodyPartType::RightArm | BodyPartType::LeftArm | BodyPartType::RightArmOverlay | BodyPartType::LeftArmOverlay
    )
}

#[cfg(test)]
mod tests {
    use super::{Canvas, Layout, PixelRect, Side, convert_arms, is_arm};
    use crate::skin_renderer::BodyPartType;
    use schema::minecraft_profile::SkinVariant;

    #[test]
    fn faces_never_overlap_and_match_known_places() {
        let skins = [SkinVariant::Classic, SkinVariant::Slim].map(Canvas::Skin);
        let capes = Canvas::SCALES.map(|scale| Canvas::Cape { scale });
        let ears = [1, 3, 16].map(|scale| Canvas::Ears { scale });
        for canvas in skins.into_iter().chain(capes).chain(ears) {
            let layout = Layout::of(canvas);
            assert_eq!(layout.canvas(), canvas);
            let (width, height) = canvas.size();
            let covered: i32 = layout.faces().iter().map(|face| face.rect.width * face.rect.height).sum();
            let counted = (0..height)
                .flat_map(|y| (0..width).map(move |x| (x, y)))
                .filter(|(x, y)| layout.face_at(*x, *y).is_some())
                .count();
            assert_eq!(covered as usize, counted);
        }
        let classic = Layout::of(Canvas::Skin(SkinVariant::Classic));
        let at = |x, y| classic.face_at(x, y).map(|face| (face.part, face.side));
        assert_eq!(at(8, 8), Some((BodyPartType::Head, Side::Front)));
        assert_eq!(at(40, 8), Some((BodyPartType::HeadOverlay, Side::Front)));
        assert_eq!(at(44, 20), Some((BodyPartType::RightArm, Side::Front)));
        assert_eq!(at(54, 20), Some((BodyPartType::RightArm, Side::Back)));
        assert_eq!(at(0, 0), None);
        assert_eq!(at(-1, 5), None);
        assert_eq!(at(64, 5), None);
        // The game's own way of telling a slim skin apart is this pixel being empty
        assert_eq!(Layout::of(Canvas::Skin(SkinVariant::Slim)).face_at(54, 20), None);
    }

    #[test]
    fn mirroring_swaps_sides_and_undoes_itself() {
        for variant in [SkinVariant::Classic, SkinVariant::Slim] {
            let layout = Layout::of(Canvas::Skin(variant));
            for face in layout.faces() {
                for (x, y) in face.rect.pixels() {
                    let (mx, my) = layout.mirrored(x, y).unwrap();
                    assert_eq!(layout.face_at(mx, my).unwrap().part, face.part.mirrored());
                    assert_eq!(layout.mirrored(mx, my), Some((x, y)));
                }
            }
        }
        let classic = Layout::of(Canvas::Skin(SkinVariant::Classic));
        // The right eye's place on the face is the left one's, flipped
        assert_eq!(classic.mirrored(9, 12), Some((14, 12)));
        // The front of the right arm's outer edge is the front of the left arm's
        assert_eq!(classic.mirrored(44, 20), Some((39, 52)));
        assert_eq!(classic.mirrored(0, 0), None);
    }

    #[test]
    fn capes_are_seen_from_the_player() {
        let layout = Layout::of(Canvas::Cape { scale: 2 });
        let at = |x, y| layout.face_at(x, y).map(|face| (face.part, face.side));
        assert_eq!(at(2, 2), Some((BodyPartType::Cape, Side::Back)), "the outside");
        assert_eq!(at(24, 2), Some((BodyPartType::Cape, Side::Front)), "the lining");
        assert_eq!(at(0, 10), Some((BodyPartType::Cape, Side::Left)));
        assert_eq!(at(72, 4), Some((BodyPartType::Elytra, Side::Back)));
        assert_eq!(at(127, 63), None);

        assert_eq!(layout.mirrored(2, 5), Some((21, 5)));
        assert_eq!(layout.mirrored(0, 5), Some((23, 5)));
        assert_eq!(layout.mirrored(80, 9), Some((80, 9)), "wings mirror each other");
        for (x, y) in layout.faces().iter().flat_map(|face| face.rect.pixels()) {
            let (mx, my) = layout.mirrored(x, y).unwrap();
            assert_eq!(layout.mirrored(mx, my), Some((x, y)));
        }
    }

    #[test]
    fn ears_have_a_front_and_a_back_with_edges_around_them() {
        let layout = Layout::of(Canvas::Ears { scale: 2 });
        assert_eq!(layout.canvas().size(), (28, 14));
        let at = |x, y| layout.face_at(x, y).map(|face| face.side);
        assert_eq!([at(2, 2), at(13, 13)], [Some(Side::Front); 2]);
        assert_eq!([at(16, 2), at(27, 13)], [Some(Side::Back); 2]);
        assert_eq!([at(0, 2), at(14, 2)], [Some(Side::Right), Some(Side::Left)]);
        assert_eq!([at(2, 0), at(14, 0)], [Some(Side::Top), Some(Side::Bottom)]);
        assert_eq!([at(0, 0), at(27, 1)], [None; 2], "the corners aren't on anything");

        // Both ears are the same, so each half of one is the other's mirror image
        assert_eq!(layout.mirrored(2, 5), Some((13, 5)));
        assert_eq!(layout.mirrored(0, 5), Some((15, 5)));
        for (x, y) in layout.faces().iter().flat_map(|face| face.rect.pixels()) {
            let (mx, my) = layout.mirrored(x, y).unwrap();
            assert_eq!(layout.mirrored(mx, my), Some((x, y)));
        }
    }

    #[test]
    fn arms_convert_within_their_own_faces() {
        for (variant, other) in [
            (SkinVariant::Slim, SkinVariant::Classic),
            (SkinVariant::Classic, SkinVariant::Slim),
        ] {
            let mut copied = 0;
            convert_arms(variant, |from, to| {
                let from = Layout::of(Canvas::Skin(other)).face_at(from.0, from.1).unwrap();
                let to = Layout::of(Canvas::Skin(variant)).face_at(to.0, to.1).unwrap();
                assert_eq!((from.part, from.side), (to.part, to.side));
                assert!(is_arm(to.part));
                copied += 1;
            });
            let arms = Layout::of(Canvas::Skin(variant)).faces().iter().filter(|face| is_arm(face.part));
            assert_eq!(copied, arms.map(|face| face.rect.width * face.rect.height).sum::<i32>());
        }
    }

    #[test]
    fn rectangles_go_either_way_and_stay_on_the_skin() {
        let rect = PixelRect::between((5, 7), (2, 3));
        assert_eq!((rect.x, rect.y, rect.width, rect.height), (2, 3, 4, 5));
        assert!(rect.contains(5, 7) && !rect.contains(6, 7));
        let skin = Canvas::Skin(SkinVariant::Classic);
        assert_eq!(PixelRect::between((-3, -3), (1, 0)).on(skin), Some(PixelRect::between((0, 0), (1, 0))));
        assert_eq!(PixelRect::between((70, 0), (80, 4)).on(skin), None);
    }
}
