//! Capes made with Pandora, which can have an overlay and be animated.
//!
//! They're ordinary cape pictures with more below: every frame of the cape, one under another, and
//! then every frame of its overlay. Each frame is twice as wide as it's high, laid out like any
//! cape, so whatever only knows those still finds one at the top. A text chunk marks the picture as
//! one of these and says what's in it.

use std::{io::Cursor, sync::Arc, time::Duration};

use image::{ImageFormat, RgbaImage};
use serde::{Deserialize, Serialize};

use crate::skin_editor::color::Rgba;

/// The text chunk that marks a cape as one of these.
const KEYWORD: &str = "pandora-cape";
const VERSION: u32 = 1;

/// The width of an ordinary cape. Larger ones are as many times as wide.
pub const WIDTH: u32 = 64;
pub const MAX_WIDTH: u32 = 512;
/// How many pixels a cape can have in all its frames together. Everyone who sees it needs memory
/// for them, for each cape around.
const MAX_PIXELS: u32 = 1 << 22;
const MAX_FRAMES: u32 = 256;

/// How long a frame is shown if the cape doesn't say, in milliseconds.
pub const DEFAULT_DURATION: u32 = 100;
pub const DURATIONS: std::ops::RangeInclusive<u32> = 20..=10_000;

/// The largest cape from elsewhere that's used as it is, as many times as large as an ordinary one.
/// Larger pictures may only happen to have the shape of a cape, like a scanned page.
const MAX_SCALE: u32 = 16;
/// The same for those with everything on them, which can be told from other pictures. They're made
/// smaller, as there's no use for that many pixels.
const MAX_WHOLE_SCALE: u32 = 64;

/// How many times as large as an ordinary cape a picture of this size is, if it has the shape of
/// one: with everything on it, with only the cape and its wings, or with only the cape. The first
/// may have been resized to something in between, which counts as the next larger one.
pub fn scale_of((width, height): (u32, u32)) -> Option<u32> {
    if is_whole((width, height)) {
        return (WIDTH..=WIDTH * MAX_WHOLE_SCALE).contains(&width).then(|| width.div_ceil(WIDTH));
    }
    [(46, 22), (22, 17)].into_iter().find_map(|(of_width, of_height)| {
        let scale = width / of_width;
        let is_shape = (width, height) == (of_width * scale, of_height * scale);
        (is_shape && (1..=MAX_SCALE).contains(&scale)).then_some(scale)
    })
}

/// Whether a picture of this size has room for everything on a cape.
fn is_whole((width, height): (u32, u32)) -> bool {
    width % 2 == 0 && width / 2 == height
}

/// Whether capes of this size are used as they are.
fn is_usual((width, height): (u32, u32)) -> bool {
    let is_even = !is_whole((width, height)) || width % WIDTH == 0;
    is_even && scale_of((width, height)).is_some_and(|scale| scale <= MAX_SCALE)
}

/// Whether a picture that has the shape of a cape is one for certain. One with everything on it is
/// as wide as many other pictures.
pub fn is_surely_one(picture: &RgbaImage) -> bool {
    !is_whole(picture.dimensions()) || picture.width() == WIDTH || background(picture).is_some()
}

/// What's in the middle of a pixel of an ordinary cape, on a larger one.
fn sample(picture: &RgbaImage, x: u32, y: u32) -> Rgba {
    let at = |at: u32| (at * 2 + 1) * picture.width() / (WIDTH * 2);
    picture.get_pixel(at(x), at(y)).0
}

/// Whether a colour is that of the background of a cape, or as good as.
pub fn is_background(color: Rgba, background: Rgba) -> bool {
    if background[3] == 0 {
        return color[3] == 0;
    }
    // Photos don't have the same colour all over
    color.iter().zip(background).all(|(channel, of)| channel.abs_diff(of) < 24)
}

/// What a picture that's a cape has where nothing is used, which is either nothing or a colour. If
/// there's more than that, or if it's not on what's seen of a cape as well, it's another picture.
pub fn background(picture: &RgbaImage) -> Option<Rgba> {
    if !is_whole(picture.dimensions()) || picture.width() < WIDTH {
        return None;
    }
    let background = match sample(picture, 0, WIDTH / 2 - 1) {
        color if color[3] == 0 => [0; 4],
        color if color[3] == 255 => color,
        _ => return None,
    };
    let is_empty = |x: u32, y: u32| is_background(sample(picture, x, y), background);
    // Some capes have more around the wings, but only what's certain can be this large or have a
    // colour there
    let is_strict = background[3] > 0 || picture.width() > WIDTH * MAX_SCALE;
    let is_unused = |x: u32, y: u32| x < 22 && y >= 17 || is_strict && (x >= 46 || y >= 22);
    if (0..32).any(|y| (0..WIDTH).any(|x| is_unused(x, y) && !is_empty(x, y))) {
        return None;
    }
    let [left, top, width, height] = OUTSIDE;
    let drawn = (top..top + height).flat_map(|y| (left..left + width).map(move |x| (x, y)));
    let drawn = drawn.filter(|(x, y)| !is_empty(*x, *y)).count() as u32;
    (drawn * 4 >= width * height).then_some(background)
}

/// Whether what's below the cape is empty, as it's not used for anything.
fn has_nothing_below(picture: &RgbaImage) -> bool {
    (0..22).all(|x| (17..32).all(|y| sample(picture, x, y)[3] == 0))
}

/// Whether a picture is a skin rather than a cape. Those without a second layer are as large as a
/// cape, but have a leg where that has nothing.
pub fn is_skin(png: &[u8]) -> bool {
    if is_from_pandora(png) {
        return false;
    }
    image::load_from_memory_with_format(png, ImageFormat::Png).is_ok_and(|picture| {
        matches!((picture.width(), picture.height()), (WIDTH, 32 | 64)) && !has_nothing_below(&picture.into_rgba8())
    })
}

/// How many frames there's room for in a cape this wide, those of its overlay included.
pub fn most_frames(width: u32) -> usize {
    (MAX_PIXELS / (width * width / 2).max(1)).min(MAX_FRAMES) as usize
}

/// What the text chunk holds, as JSON.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Schema {
    version: u32,
    /// How many frames of the cape there are, which is one for a cape that isn't animated.
    frames: u32,
    /// How many frames of the overlay there are, none if it doesn't have one.
    #[serde(default)]
    overlay_frames: u32,
    /// How long each frame is shown in milliseconds, those of the overlay after the cape's. The
    /// two repeat on their own, so they needn't take equally long.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    durations: Vec<u32>,
}

impl Schema {
    /// Reads what a picture says it holds, if it's one of these and has room for that.
    fn read(png: &[u8]) -> Option<Self> {
        let reader = png::Decoder::new(Cursor::new(png)).read_info().ok()?;
        let info = reader.info();
        let chunk = info.uncompressed_latin1_text.iter().find(|chunk| chunk.keyword == KEYWORD)?;
        let schema: Self = serde_json::from_str(&chunk.text).ok()?;

        let frames = schema.frames.checked_add(schema.overlay_frames)?;
        let fits = info.width % WIDTH == 0
            && (WIDTH..=MAX_WIDTH).contains(&info.width)
            && frames as usize <= most_frames(info.width)
            && info.width / 2 * frames == info.height;
        (schema.version == VERSION && schema.frames > 0 && fits).then_some(schema)
    }
}

/// Whether a cape is one of these, rather than one from Minecraft, OptiFine or elsewhere.
pub fn is_from_pandora(png: &[u8]) -> bool {
    Schema::read(png).is_some()
}

#[derive(Clone, Debug, PartialEq)]
pub struct CapeFrame {
    pub picture: Arc<RgbaImage>,
    /// How long it's shown, in milliseconds.
    pub duration: u32,
}

/// Any cape, with all of its frames.
#[derive(Clone, Debug, PartialEq)]
pub struct Cape {
    pub frames: Vec<CapeFrame>,
    /// Worn over the cape, as with the overlay of a skin. Has no frames if there isn't one.
    pub overlay: Vec<CapeFrame>,
    pub from_pandora: bool,
}

impl Cape {
    pub fn read(png: &[u8]) -> Option<Self> {
        let schema = Schema::read(png);
        let picture = image::load_from_memory_with_format(png, ImageFormat::Png).ok()?.into_rgba8();
        let Some(schema) = schema else {
            return Some(Self::from_elsewhere(picture));
        };
        let mut frames = slice(&picture, schema.frames + schema.overlay_frames);
        for (frame, duration) in frames.iter_mut().zip(&schema.durations) {
            frame.duration = (*duration).clamp(*DURATIONS.start(), *DURATIONS.end());
        }
        let overlay = frames.split_off(schema.frames as usize);
        Some(Self {
            frames,
            overlay,
            from_pandora: true,
        })
    }

    /// Whether a picture is a cape that can be used as it is, rather than something to put on one.
    /// Capes that aren't from here can only be told by their size, and by what's empty on them.
    pub fn is_one(png: &[u8]) -> bool {
        if is_from_pandora(png) {
            return true;
        }
        let Ok(picture) = image::load_from_memory_with_format(png, ImageFormat::Png) else {
            return false;
        };
        let picture = picture.into_rgba8();
        let (width, height) = picture.dimensions();
        // The frames of an animated one are one under another, each as high as this
        let frame = (width / 2).max(1);
        let is_strip = width % WIDTH == 0 && height > frame && height % frame == 0;
        if is_strip && is_usual((width, frame)) {
            // A skin is as large as two frames of the smallest
            return has_nothing_below(&image::imageops::crop_imm(&picture, 0, 0, width, frame).to_image());
        }
        // One with a background of some colour is one as well, but only without that
        let is_as_it_should_be = || background(&picture).is_none_or(|background| background[3] == 0);
        is_usual((width, height)) && is_surely_one(&picture) && is_as_it_should_be()
    }

    fn from_elsewhere(picture: RgbaImage) -> Self {
        // Other mods have the frames of an animated cape one under another as well
        let height = (picture.width() / 2).max(1);
        let frames = picture.height() / height;
        let is_strip = picture.width() % WIDTH == 0 && picture.height() % height == 0 && frames > 1;
        Self {
            frames: if is_strip {
                slice(&picture, frames)
            } else {
                vec![CapeFrame {
                    picture: Arc::new(laid_out(picture)),
                    duration: DEFAULT_DURATION,
                }]
            },
            overlay: Vec::new(),
            from_pandora: false,
        }
    }

    /// Writes a cape whose frames are all the same size, which is what the editor makes.
    pub fn to_png(&self) -> Vec<u8> {
        let frames = || self.frames.iter().chain(&self.overlay);
        let (width, height) = self.frames[0].picture.dimensions();
        let schema = Schema {
            version: VERSION,
            frames: self.frames.len() as u32,
            overlay_frames: self.overlay.len() as u32,
            durations: if self.is_animated() {
                frames().map(|frame| frame.duration).collect()
            } else {
                Vec::new()
            },
        };
        let mut pixels = Vec::new();
        for frame in frames() {
            debug_assert_eq!(frame.picture.dimensions(), (width, height));
            pixels.extend_from_slice(frame.picture.as_raw());
        }

        let mut png = Vec::new();
        let mut encoder = png::Encoder::new(&mut png, width, height * frames().count() as u32);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_filter(png::Filter::Adaptive);
        encoder
            .add_text_chunk(KEYWORD.into(), serde_json::to_string(&schema).expect("a schema is always valid JSON"))
            .and_then(|_| encoder.write_header())
            .and_then(|mut writer| writer.write_image_data(&pixels))
            .expect("the frames add up to the picture");
        png
    }

    pub fn is_animated(&self) -> bool {
        self.frames.len() > 1 || self.overlay.len() > 1
    }

    /// What's seen of it this long after it was put on, and for how long that stays the same.
    pub fn at(&self, elapsed: Duration) -> (CapeTextures, Option<Duration>) {
        let ((frame, overlay), left) = frames_at(&self.frames, &self.overlay, elapsed);
        let textures = CapeTextures {
            cape: self.frames[frame].picture.clone(),
            overlay: self.overlay.get(overlay).map(|frame| frame.picture.clone()),
            see_through: self.from_pandora,
        };
        (textures, left)
    }
}

/// The same as [`frame_at`], for a cape and its overlay together.
fn frames_at(cape: &[CapeFrame], overlay: &[CapeFrame], elapsed: Duration) -> ((usize, usize), Option<Duration>) {
    let durations = |frames: &[CapeFrame]| frames.iter().map(|frame| frame.duration).collect::<Vec<_>>();
    let (frame, left) = frame_at(&durations(cape), elapsed);
    let (overlay, overlay_left) = frame_at(&durations(overlay), elapsed);
    ((frame, overlay), left.into_iter().chain(overlay_left).min())
}

/// Which frame is shown after this long, and how long there is until the next one. Nothing comes
/// after the only frame.
pub fn frame_at(durations: &[u32], elapsed: Duration) -> (usize, Option<Duration>) {
    let total: u64 = durations.iter().map(|duration| *duration as u64).sum();
    if durations.len() < 2 || total == 0 {
        return (0, None);
    }
    let elapsed = Duration::from_micros((elapsed.as_micros() % (total as u128 * 1000)) as u64);
    let mut end = Duration::ZERO;
    for (index, duration) in durations.iter().enumerate() {
        end += Duration::from_millis(*duration as u64);
        if elapsed < end {
            return (index, Some(end - elapsed));
        }
    }
    (0, None)
}

/// Takes apart a picture with this many frames, one under another.
fn slice(picture: &RgbaImage, frames: u32) -> Vec<CapeFrame> {
    let (width, height) = (picture.width(), picture.height() / frames);
    let size = (width * height * 4) as usize;
    picture
        .as_raw()
        .chunks_exact(size)
        .map(|pixels| CapeFrame {
            picture: Arc::new(RgbaImage::from_raw(width, height, pixels.into()).expect("a whole frame")),
            duration: DEFAULT_DURATION,
        })
        .collect()
}

/// Puts a cape of an uncommon size where it goes on a picture twice as wide as it's high.
pub fn laid_out(source: RgbaImage) -> RgbaImage {
    let (src_w, src_h) = source.dimensions();
    if is_whole((src_w, src_h)) {
        let scale = src_w.div_ceil(WIDTH);
        let (width, height) = (WIDTH * scale, WIDTH / 2 * scale);
        return if (src_w, src_h) == (width, height) {
            source
        } else {
            image::imageops::resize(&source, width, height, image::imageops::FilterType::Nearest)
        };
    }

    // OptiFine capes are 46x22, or an integer scale of that. The left 22x17
    // region is the cape; the right 24x22 region is elytra data. Preserve that
    // layout by pasting the OptiFine image into a normal 64x32 cape
    // canvas instead of sampling the elytra half as cape texture.
    let scale = scale_of((src_w, src_h)).unwrap_or(1);
    let (mut width, mut height) = (WIDTH * scale, WIDTH / 2 * scale);
    while width < src_w || height < src_h {
        width *= 2;
        height *= 2;
    }
    if (width, height) == (src_w, src_h) {
        return source;
    }
    let mut picture = RgbaImage::new(width, height);
    image::imageops::replace(&mut picture, &source, 0, 0);
    picture
}

/// The size of a small view of a cape, for picking one.
pub const VIEW_SIZE: (u32, u32) = (80, 128);

/// Where the outside is on an ordinary cape: from the left and top, how wide, and how high.
const OUTSIDE: [u32; 4] = [1, 1, 10, 16];

/// The outside of a cape, or of one of its wings.
fn outside(cape: &RgbaImage, wings: bool) -> RgbaImage {
    let part = if wings { [36, 2, 10, 20] } else { OUTSIDE };
    let scale = (cape.width() / WIDTH).max(1);
    let [left, top, width, height] = part.map(|length| length * scale);
    image::imageops::crop_imm(cape, left, top, width, height).to_image()
}

/// The outside of both wings, next to each other and flat.
pub fn wings_outside(cape: &RgbaImage) -> RgbaImage {
    let scale = (cape.width() / WIDTH).max(1);
    // It goes on around the narrow sides, one of which is at the other end of the picture
    let (sheet, side) = ((34 * scale, 12 * scale), (22 * scale, scale));
    let (width, height) = (sheet.1 + side.1, 20 * scale);
    let mut outside = RgbaImage::new(width * 2, height);
    for (x, y, pixel) in outside.enumerate_pixels_mut() {
        // The left one is as it's drawn, and they meet in the middle
        let across = if x < width { x } else { width * 2 - 1 - x };
        let from = across.checked_sub(sheet.1).map_or(sheet.0 + across, |across| side.0 + across);
        if let Some(color) = cape.get_pixel_checked(from, 2 * scale + y) {
            *pixel = *color;
        }
    }
    outside
}

/// Draws pictures over each other, each as large as [`VIEW_SIZE`] says.
fn view<'a>(pictures: impl IntoIterator<Item = &'a RgbaImage>) -> RgbaImage {
    let mut view = RgbaImage::new(VIEW_SIZE.0, VIEW_SIZE.1);
    for picture in pictures {
        for (x, y, pixel) in view.enumerate_pixels_mut() {
            let from = (x * picture.width() / VIEW_SIZE.0, y * picture.height() / VIEW_SIZE.1);
            if let Some(color) = picture.get_pixel_checked(from.0, from.1) {
                image::Pixel::blend(pixel, color);
            }
        }
    }
    view
}

/// The outside of a cape or of one of its wings, as large as [`VIEW_SIZE`] says.
pub fn small_view(cape: &RgbaImage, wings: bool) -> RgbaImage {
    view([&outside(cape, wings)])
}

/// Only the outside of a cape, which is all that's seen of it in a list. That's a small part of the
/// whole, so there can be many of these.
pub struct CapePreview {
    frames: Vec<CapeFrame>,
    overlay: Vec<CapeFrame>,
    pub from_pandora: bool,
}

impl CapePreview {
    pub fn new(cape: &Cape) -> Self {
        let outsides = |frames: &[CapeFrame]| {
            let of = |frame: &CapeFrame| CapeFrame {
                picture: Arc::new(outside(&frame.picture, false)),
                duration: frame.duration,
            };
            frames.iter().map(of).collect()
        };
        Self {
            frames: outsides(&cape.frames),
            overlay: outsides(&cape.overlay),
            from_pandora: cape.from_pandora,
        }
    }

    pub fn has_overlay(&self) -> bool {
        !self.overlay.is_empty()
    }

    pub fn is_animated(&self) -> bool {
        self.frames.len() > 1 || self.overlay.len() > 1
    }

    /// Which frames of the cape and its overlay are seen after this long, and for how long those
    /// stay the same.
    pub fn at(&self, elapsed: Duration) -> ((usize, usize), Option<Duration>) {
        frames_at(&self.frames, &self.overlay, elapsed)
    }

    pub fn draw(&self, (frame, overlay): (usize, usize)) -> RgbaImage {
        let pictures = [self.frames.get(frame), self.overlay.get(overlay)];
        view(pictures.into_iter().flatten().map(|frame| &*frame.picture))
    }
}

/// What's drawn of a cape.
#[derive(Clone, Debug)]
pub struct CapeTextures {
    pub cape: Arc<RgbaImage>,
    pub overlay: Option<Arc<RgbaImage>>,
    /// Whether what's empty on the cape can be seen through. It's black on Minecraft's own.
    pub see_through: bool,
}

impl PartialEq for CapeTextures {
    /// Whether they're the very same, without looking at every pixel to find out.
    fn eq(&self, other: &Self) -> bool {
        let overlays = match (&self.overlay, &other.overlay) {
            (Some(overlay), Some(other)) => Arc::ptr_eq(overlay, other),
            (None, None) => true,
            _ => false,
        };
        Arc::ptr_eq(&self.cape, &other.cape) && overlays && self.see_through == other.see_through
    }
}

#[cfg(test)]
pub mod tests {
    use image::Rgba;

    use super::*;

    /// A cape whose frames are each filled with one colour, from the top down.
    pub fn cape(schema: Option<&str>, width: u32, frames: &[[u8; 4]]) -> Vec<u8> {
        let mut png = Vec::new();
        let mut encoder = png::Encoder::new(&mut png, width, width / 2 * frames.len() as u32);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        if let Some(schema) = schema {
            encoder.add_text_chunk(KEYWORD.into(), schema.into()).unwrap();
        }
        let pixels: Vec<u8> = frames.iter().flat_map(|color| color.repeat((width * width / 2) as usize)).collect();
        encoder.write_header().unwrap().write_image_data(&pixels).unwrap();
        png
    }

    const RED: [u8; 4] = [255, 0, 0, 255];
    const GREEN: [u8; 4] = [0, 255, 0, 255];
    const BLUE: [u8; 4] = [0, 0, 255, 255];

    fn frame(color: [u8; 4], duration: u32) -> CapeFrame {
        CapeFrame {
            picture: Arc::new(RgbaImage::from_pixel(64, 32, Rgba(color))),
            duration,
        }
    }

    fn colors(frames: &[CapeFrame]) -> Vec<[u8; 4]> {
        frames.iter().map(|frame| frame.picture.get_pixel(5, 5).0).collect()
    }

    #[test]
    fn finds_the_overlay_after_the_frames() {
        let png = cape(Some(r#"{"version":1,"frames":2,"overlay_frames":1}"#), 128, &[RED, GREEN, BLUE]);
        assert!(is_from_pandora(&png));
        let cape = Cape::read(&png).unwrap();
        assert!(cape.from_pandora && cape.is_animated());
        assert_eq!((colors(&cape.frames), colors(&cape.overlay)), (vec![RED, GREEN], vec![BLUE]));
        assert_eq!(cape.frames[1].picture.dimensions(), (128, 64));
        assert_eq!(cape.overlay[0].duration, DEFAULT_DURATION, "for one that doesn't say");
    }

    #[test]
    fn skins_are_told_from_capes() {
        let skin = include_bytes!("../../../assets/images/default_skin.png");
        assert!(is_skin(skin));
        let picture = image::load_from_memory(skin).unwrap().into_rgba8();
        let png = |picture: &RgbaImage| {
            let mut png = Cursor::new(Vec::new());
            picture.write_to(&mut png, ImageFormat::Png).unwrap();
            png.into_inner()
        };
        // Without a second layer it's as large as a cape
        let old = image::imageops::crop_imm(&picture, 0, 0, 64, 32).to_image();
        assert!(is_skin(&png(&old)));

        // With the cape and its wings drawn on it, and two frames of that
        let cape_like = |frames: u32| {
            let drawn = |x: u32, y: u32| (x < 22 && y < 17) || ((22..46).contains(&x) && y < 22);
            RgbaImage::from_fn(64, 32 * frames, |x, y| Rgba(if drawn(x, y % 32) { RED } else { [0; 4] }))
        };
        assert!(!is_skin(&png(&cape_like(1))));
        assert!(!is_skin(&png(&cape_like(2))));
        assert!(!is_skin(&cape(Some(r#"{"version":1,"frames":2}"#), 64, &[RED, GREEN])));
        assert!(!is_skin(&png(&RgbaImage::new(128, 128))));
        assert!(!is_skin(b"not a picture"));
    }

    #[test]
    fn an_overlay_is_optional() {
        let png = cape(Some(r#"{"version":1,"frames":1}"#), 64, &[RED]);
        let cape = Cape::read(&png).unwrap();
        assert!(cape.from_pandora && !cape.is_animated());
        assert!(cape.at(Duration::ZERO).0.overlay.is_none());
    }

    #[test]
    fn capes_from_elsewhere_are_laid_out() {
        let still = Cape::read(&cape(None, 64, &[RED])).unwrap();
        assert!(!still.from_pandora);
        assert_eq!(still.frames.len(), 1);
        // One under another, as MinecraftCapes has them
        let animated = Cape::read(&cape(None, 64, &[RED, GREEN, BLUE])).unwrap();
        assert_eq!(colors(&animated.frames), [RED, GREEN, BLUE]);

        let optifine = Cape::from_elsewhere(RgbaImage::from_pixel(92, 44, Rgba(RED)));
        let picture = &optifine.frames[0].picture;
        assert_eq!(picture.dimensions(), (128, 64));
        assert_eq!((picture.get_pixel(91, 43).0, picture.get_pixel(92, 43).0), (RED, [0; 4]));
        assert_eq!(laid_out(RgbaImage::new(22, 17)).dimensions(), (64, 32));
        assert_eq!(laid_out(RgbaImage::new(66, 51)).dimensions(), (192, 96));
    }

    #[test]
    fn capes_are_told_from_other_pictures() {
        let is_one = |width: u32, height: u32, below: [u8; 4]| {
            let picture = RgbaImage::from_fn(width, height, |_, y| {
                let is_below = y % (width / 2) >= width / 64 * 17;
                Rgba(if is_below { below } else { RED })
            });
            let mut png = Vec::new();
            picture.write_to(&mut Cursor::new(&mut png), ImageFormat::Png).unwrap();
            Cape::is_one(&png)
        };
        for (width, height) in [(64, 32), (46, 22), (92, 44), (22, 17), (88, 68)] {
            assert!(is_one(width, height, RED), "{width}x{height}");
        }
        for (width, height) in [(128, 64), (1024, 512), (64, 96), (256, 1280)] {
            assert!(is_one(width, height, [0; 4]), "{width}x{height}");
        }
        for (width, height) in [
            (128, 64),
            (256, 512),
            (100, 50),
            (64, 69),
            (2048, 1024),
            (1100, 850),
            (32, 32),
        ] {
            assert!(!is_one(width, height, RED), "{width}x{height}");
        }
        assert!(!Cape::is_one(include_bytes!("../../../assets/images/default_skin.png")));
        assert!(!Cape::is_one(b"not a picture"));
    }

    #[test]
    fn whole_capes_are_told_by_what_is_around_them() {
        // The cape and its wings, at any size
        let drawn = |width: u32, around: [u8; 4]| {
            RgbaImage::from_fn(width, width / 2, |x, y| {
                let (x, y) = (x as f32 / width as f32 * 64.0, y as f32 / width as f32 * 64.0);
                let is_drawn = x < 22.0 && y < 17.0 || (22.0..46.0).contains(&x) && y < 22.0;
                Rgba(if is_drawn { RED } else { around })
            })
        };
        for width in [128, 500, 1024, 1500, 2048, 4096] {
            assert_eq!(background(&drawn(width, [0; 4])), Some([0; 4]), "{width}");
        }
        assert_eq!(background(&drawn(800, BLUE)), Some(BLUE));
        assert_eq!(background(&drawn(800, RED)), None, "it's the same all over");

        // Something in the middle, with nothing around it
        let logo = |width: u32, around: [u8; 4]| {
            RgbaImage::from_fn(width, width / 2, |x, y| {
                let (x, y) = (x as f32 / width as f32, y as f32 / width as f32);
                let is_drawn = (0.36..0.64).contains(&x) && (0.1..0.4).contains(&y);
                Rgba(if is_drawn { RED } else { around })
            })
        };
        for width in [128, 1024, 2048] {
            assert_eq!(background(&logo(width, [0; 4])), None);
            assert_eq!(background(&logo(width, BLUE)), None);
        }

        let sizes = [
            (64, 32),
            (1000, 500),
            (4096, 2048),
            (8192, 4096),
            (100, 51),
            (2200, 1700),
            (62, 31),
        ];
        assert_eq!(sizes.map(scale_of), [Some(1), Some(16), Some(64), None, None, None, None]);
        assert_eq!(laid_out(drawn(1000, [0; 4])).dimensions(), (1024, 512));
    }

    #[test]
    fn both_wings_are_seen_from_behind() {
        let mut picture = RgbaImage::new(128, 64);
        picture.put_pixel(68, 4, Rgba(RED));
        picture.put_pixel(44, 5, Rgba(BLUE));
        let wings = wings_outside(&picture);
        assert_eq!(wings.dimensions(), (52, 40));
        let at = |x, y| wings.get_pixel(x, y).0;
        assert_eq!((at(0, 0), at(51, 0)), (RED, RED), "their outer edges");
        assert_eq!((at(24, 1), at(27, 1), at(25, 1)), (BLUE, BLUE, [0; 4]), "where they meet");
    }

    #[test]
    fn written_capes_read_back_the_same() {
        let made = Cape {
            frames: vec![frame(RED, 40), frame(GREEN, 250)],
            overlay: vec![frame(BLUE, 1000), frame([0; 4], 30), frame([9, 8, 7, 60], 20)],
            from_pandora: true,
        };
        assert_eq!(Cape::read(&made.to_png()).unwrap(), made);

        let still = Cape {
            frames: vec![frame(RED, DEFAULT_DURATION)],
            overlay: Vec::new(),
            from_pandora: true,
        };
        assert_eq!(Cape::read(&still.to_png()).unwrap(), still);
    }

    #[test]
    fn frames_have_to_fit() {
        for schema in [
            r#"{"version":1,"frames":3}"#,
            r#"{"version":1,"frames":1}"#,
            r#"{"version":1,"frames":0,"overlay_frames":2}"#,
            r#"{"version":1,"frames":4294967295,"overlay_frames":3}"#,
            r#"{"version":2,"frames":2}"#,
            "not a schema",
        ] {
            assert!(!is_from_pandora(&cape(Some(schema), 64, &[RED, GREEN])), "{schema}");
        }
        assert!(!is_from_pandora(b"not a picture"));
        assert!(!is_from_pandora(&cape(Some(r#"{"version":1,"frames":1}"#), 1024, &[RED])), "too large");
        assert_eq!([64, 128, 256, 512].map(most_frames), [256, 256, 128, 32]);
    }

    #[test]
    fn the_cape_and_its_overlay_repeat_on_their_own() {
        let cape = Cape {
            frames: vec![frame(RED, 100), frame(GREEN, 50)],
            overlay: vec![frame(BLUE, 40), frame(RED, 40)],
            from_pandora: true,
        };
        let at = |millis| {
            let (textures, left) = cape.at(Duration::from_millis(millis));
            let color = |picture: &RgbaImage| picture.get_pixel(0, 0).0;
            (color(&textures.cape), color(&textures.overlay.unwrap()), left.unwrap().as_millis())
        };
        assert_eq!(at(0), (RED, BLUE, 40));
        assert_eq!(at(110), (GREEN, BLUE, 10));
        assert_eq!(at(120), (GREEN, RED, 30));
        assert_eq!(at(150), (RED, RED, 10));
        assert_eq!(frame_at(&[100], Duration::from_secs(5)), (0, None));
        assert_eq!(frame_at(&[], Duration::from_secs(5)), (0, None));
        assert_eq!(frame_at(&[100, 100], Duration::from_secs(1_000_000_000)).0, 0);
    }
}
