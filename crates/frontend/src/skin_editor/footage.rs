//! Pictures and animations from elsewhere, and putting them on a cape.

use std::{
    io::Cursor,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

use image::{
    AnimationDecoder, Delay, Frame, ImageDecoder, ImageFormat, ImageResult, RgbaImage,
    codecs::{gif::GifDecoder, png::PngDecoder, webp::WebPDecoder},
    metadata::Orientation,
};

use super::{
    color::{Rgba, TRANSPARENT},
    frames::{draw_wings, fill_around},
    layout::{Canvas, Layout, PixelRect, Side},
    picture::Picture,
    wings,
};
use crate::{
    cape::{
        self, Cape, CapeFrame, DEFAULT_DURATION, DURATIONS, is_background, is_surely_one, laid_out, most_frames,
        scale_of,
    },
    skin_renderer::BodyPartType,
};

/// The shorter side of the pictures that are kept, which is as much as the largest cape can show.
const SHORTER_SIDE: i32 = 160;
const LONGER_SIDE: i32 = 640;
/// How wide the outside of a cape is for its height.
const OUTSIDE_SHAPE: f32 = 10.0 / 16.0;
/// How many frames are kept. There can't be as many in a cape, but some may be left out.
const MOST_FRAMES: usize = 512;
/// Frames that ask to be shown for less than this are shown for longer, as browsers do.
const SHORTEST_DURATION: u32 = 20;

/// The frames of a GIF or another animation, or a single picture. They're made smaller as they're
/// read, as all of them at their full size could take more memory than there is.
pub struct Footage {
    pub frames: Vec<(Arc<Picture>, u32)>,
    /// Whether the frames are capes, rather than pictures to put on one.
    pub capes: Capes,
    /// The colour around the capes where nothing is used, if that isn't see-through.
    background: Option<Rgba>,
    /// The part that something's in, if there's nothing around that in any of the frames.
    content: Option<PixelRect>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Capes {
    No,
    /// They have the shape of one, as other pictures may too.
    Possibly,
    Surely,
}

impl Footage {
    /// Reads what's in a file, noting how many frames have been read so far.
    pub fn read(bytes: &[u8], read: &AtomicUsize, cancelled: &AtomicBool) -> Option<Self> {
        Self::read_if(bytes, read, cancelled, |_| true)
    }

    /// Reads what's in a file, unless the first frame shows that it's not what's asked for.
    fn read_if(bytes: &[u8], read: &AtomicUsize, cancelled: &AtomicBool, is_wanted: fn(Capes) -> bool) -> Option<Self> {
        let source = || Cursor::new(bytes);
        let animation = match image::guess_format(bytes).ok()? {
            ImageFormat::Gif => Some(GifDecoder::new(source()).ok()?.into_frames()),
            ImageFormat::WebP => {
                let decoder = WebPDecoder::new(source()).ok()?;
                decoder.has_animation().then(|| decoder.into_frames())
            },
            ImageFormat::Png => {
                let decoder = PngDecoder::new(source()).ok()?;
                let is_animated = decoder.is_apng().unwrap_or(false);
                is_animated.then(|| decoder.apng().ok()).flatten().map(|decoder| decoder.into_frames())
            },
            _ => None,
        };
        if let Some(frames) = animation {
            return Self::keep(frames, read, cancelled, is_wanted);
        }
        // Some have the frames one under another, which only says so by what's on it
        let strip = Cape::is_one(bytes).then(|| Cape::read(bytes)).flatten();
        if let Some(strip) = strip.filter(|strip| strip.frames.len() > 1) {
            let frames = strip.frames.iter().map(|CapeFrame { picture, duration }| {
                let delay = Delay::from_numer_denom_ms(*duration, 1);
                Ok(Frame::from_parts((**picture).clone(), 0, 0, delay))
            });
            return Self::keep(frames, read, cancelled, is_wanted);
        }
        let mut decoder = image::ImageReader::new(source()).with_guessed_format().ok()?.into_decoder().ok()?;
        let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
        let mut picture = image::DynamicImage::from_decoder(decoder).ok()?;
        picture.apply_orientation(orientation);
        let frame = Frame::new(picture.into_rgba8());
        Self::keep([Ok(frame)].into_iter(), read, cancelled, is_wanted)
    }

    /// Reads a file with the frames of a cape in it, if that's certain.
    pub fn read_cape(bytes: &[u8]) -> Option<Cape> {
        // Others may take long to read
        let size = image::ImageReader::new(Cursor::new(bytes))
            .with_guessed_format()
            .ok()?
            .into_dimensions()
            .ok()?;
        scale_of(size)?;
        let is_wanted = |capes| capes == Capes::Surely;
        let footage = Self::read_if(bytes, &AtomicUsize::new(0), &AtomicBool::new(false), is_wanted)?;
        let (canvas, placing) = (footage.canvas(), footage.placing());
        let frame = |(picture, duration): &(Arc<Picture>, u32)| CapeFrame {
            picture: Arc::new(on_cape(picture, canvas, &placing, false, false).to_image()),
            duration: (*duration).clamp(*DURATIONS.start(), *DURATIONS.end()),
        };
        Some(Cape {
            frames: footage.frames.iter().map(frame).collect(),
            overlay: Vec::new(),
            from_pandora: true,
        })
    }

    /// The size of cape that has as many pixels as the frames, if those are capes.
    pub fn canvas(&self) -> Canvas {
        canvas_for(self.frames[0].0.size().0 as u32)
    }

    /// Whether the frames have wings on them already, taking them for capes.
    pub fn has_wings(&self) -> bool {
        let placing = Placing {
            fit: Fit::Cape,
            ..self.placing()
        };
        let canvas = self.canvas();
        wings::are_drawn(&on_cape(&self.frames[0].0, canvas, &placing, false, false), canvas)
    }

    /// How the frames go on a cape as far as can be told from them.
    pub fn placing(&self) -> Placing {
        Placing {
            fit: if self.capes == Capes::Surely {
                Fit::Cape
            } else {
                Fit::Fill
            },
            background: self.background,
            content: self.content,
            ..Placing::default()
        }
    }

    fn keep(
        frames: impl Iterator<Item = ImageResult<Frame>>,
        read: &AtomicUsize,
        cancelled: &AtomicBool,
        is_wanted: fn(Capes) -> bool,
    ) -> Option<Self> {
        let (mut capes, mut background, mut size) = (Capes::No, None, Size::Any);
        let mut kept: Vec<(Arc<Picture>, u32)> = Vec::new();
        // One of this many is kept, each shown for as long as those left out after it too
        let mut every = 1;
        // One that breaks off still has the frames up to there
        for (index, frame) in frames.map_while(Result::ok).enumerate() {
            if cancelled.load(Ordering::Relaxed) {
                break;
            }
            read.store(index + 1, Ordering::Relaxed);
            let (numerator, denominator) = frame.delay().numer_denom_ms();
            let duration = match numerator / denominator.max(1) {
                duration if duration < SHORTEST_DURATION => DEFAULT_DURATION,
                duration => duration,
            };
            if index % every != 0 {
                kept.last_mut().expect("the first is always kept").1 += duration;
                continue;
            }
            if kept.len() == size.most_frames() {
                // An even number of them, so this one still comes after a whole pair
                kept = thinned(&kept, 2);
                every *= 2;
            }
            let picture = frame.into_buffer();
            if index == 0 {
                capes = Capes::on(&picture);
                if !is_wanted(capes) {
                    return None;
                }
                if capes == Capes::Surely {
                    size = Size::Cape(canvas_for(laid_out_width(picture.dimensions())));
                }
                background = cape::background(&picture).filter(|background| background[3] > 0);
            }
            kept.push((Arc::new(size.fitted(picture)), duration));
        }
        let content = if capes == Capes::Surely { None } else { content(&kept) };
        (!kept.is_empty()).then_some(Self {
            frames: kept,
            capes,
            background,
            content,
        })
    }
}

impl Capes {
    fn on(frame: &RgbaImage) -> Self {
        match scale_of(frame.dimensions()) {
            None => Self::No,
            Some(_) if is_surely_one(frame) => Self::Surely,
            Some(_) => Self::Possibly,
        }
    }
}

/// The smallest cape that's at least this wide, or the largest there is.
fn canvas_for(width: u32) -> Canvas {
    let largest = Canvas::SCALES[Canvas::SCALES.len() - 1];
    let scale = Canvas::SCALES.into_iter().find(|scale| *scale as u32 * cape::WIDTH >= width);
    Canvas::Cape {
        scale: scale.unwrap_or(largest),
    }
}

/// How wide a cape is with everything on it, if this is the size of one that may have less.
fn laid_out_width(size: (u32, u32)) -> u32 {
    scale_of(size).map_or(size.0, |scale| scale * cape::WIDTH)
}

/// The part of the frames that something's in, if there's anything around that to leave out. One
/// that's shaped like a cape has been placed on it already.
fn content(frames: &[(Arc<Picture>, u32)]) -> Option<PixelRect> {
    let (width, height) = frames.first()?.0.size();
    if (width as f32 / height as f32 - OUTSIDE_SHAPE).abs() < 0.02 {
        return None;
    }
    let mut corners: Option<((i32, i32), (i32, i32))> = None;
    for (frame, _) in frames {
        let drawn = frame.pixels().iter().enumerate().filter(|(_, pixel)| pixel[3] > 0);
        for (x, y) in drawn.map(|(index, _)| (index as i32 % width, index as i32 / width)) {
            let (from, to) = corners.unwrap_or(((x, y), (x, y)));
            corners = Some(((from.0.min(x), from.1.min(y)), (to.0.max(x), to.1.max(y))));
        }
    }
    let content = corners.map(|(from, to)| PixelRect::between(from, to))?;
    ((content.width, content.height) != (width, height)).then_some(content)
}

/// The size that frames are kept in.
#[derive(Clone, Copy)]
enum Size {
    /// That of a whole cape, for frames that are one.
    Cape(Canvas),
    /// As large as it can be of use.
    Any,
}

impl Size {
    fn fitted(self, frame: RgbaImage) -> Picture {
        match self {
            Self::Any => shrunk(Picture::from_image(&frame)),
            // Resized only once, whatever size it is
            Self::Cape(canvas) if frame.width() == frame.height() * 2 => {
                whole_cape(&Picture::from_image(&frame), canvas)
            },
            Self::Cape(canvas) => whole_cape(&Picture::from_image(&laid_out(frame)), canvas),
        }
    }

    fn most_frames(self) -> usize {
        match self {
            Self::Any => MOST_FRAMES,
            Self::Cape(canvas) => most_frames(canvas.size().0 as u32),
        }
    }
}

fn whole_cape(picture: &Picture, canvas: Canvas) -> Picture {
    if picture.size() == canvas.size() {
        return picture.clone();
    }
    picture.resized(canvas.size())
}

/// Leaves nothing where a cape without transparency only has its background. The wings are told
/// from that by their shape, as they may have the same colour on them.
fn without_background(cape: &mut Picture, canvas: Canvas, background: Rgba) {
    let mut is_on_wing = vec![false; cape.pixels().len()];
    let width = canvas.size().0;
    let (mut drawn, mut size) = (0, 0);
    for (x, y) in wings::pixels(canvas) {
        is_on_wing[(y * width + x) as usize] = true;
        drawn += !is_background(cape[(x, y)], background) as usize;
        size += 1;
    }
    let has_wings = drawn * 10 > size;
    // Those that are drawn finer may be a little smaller
    let scale = canvas.scale();
    let is_well_on_wing = |x: i32, y: i32| {
        let around = [(0, 0), (scale, 0), (-scale, 0), (0, scale), (0, -scale)].map(|by| (x + by.0, y + by.1));
        around
            .iter()
            .all(|(x, y)| canvas.contains(*x, *y) && is_on_wing[(y * width + x) as usize])
    };
    let layout = Layout::of(canvas);
    for (index, pixel) in cape.pixels_mut().iter_mut().enumerate() {
        let (x, y) = (index as i32 % width, index as i32 / width);
        let is_kept = match layout.face_at(x, y).map(|face| face.part) {
            Some(BodyPartType::Cape) => true,
            Some(_) => has_wings && (is_well_on_wing(x, y) || !is_background(*pixel, background)),
            None => false,
        };
        if !is_kept {
            *pixel = TRANSPARENT;
        }
    }
}

/// Keeps one frame of this many, shown for as long as all of them were.
pub fn thinned(frames: &[(Arc<Picture>, u32)], every: usize) -> Vec<(Arc<Picture>, u32)> {
    let kept = frames.chunks(every.max(1));
    kept.map(|frames| (frames[0].0.clone(), frames.iter().map(|(_, duration)| duration).sum()))
        .collect()
}

fn shrunk(picture: Picture) -> Picture {
    let (width, height) = picture.size();
    let scale = (SHORTER_SIDE as f64 / width.min(height) as f64).min(LONGER_SIDE as f64 / width.max(height) as f64);
    if scale >= 1.0 {
        return picture;
    }
    let scaled = |length: i32| ((length as f64 * scale).round() as i32).max(1);
    picture.resized((scaled(width), scaled(height)))
}

/// How a picture is made to go on a cape of another shape.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Fit {
    /// Covers all of it, cutting off what's too much.
    #[default]
    Fill,
    /// Shows the whole picture, leaving some of the cape empty.
    Whole,
    Stretch,
    /// It's a cape already, with everything where it goes.
    Cape,
}

/// Which part of a picture is shown.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placing {
    pub fit: Fit,
    pub zoom: f32,
    /// How far to the right and down, from 0 to 1.
    pub position: (f32, f32),
    /// The part of the picture that this is about, if that's not all of it.
    pub content: Option<PixelRect>,
    /// What a whole cape has around it that's left out.
    pub background: Option<Rgba>,
}

impl Default for Placing {
    fn default() -> Self {
        Self {
            fit: Fit::default(),
            zoom: 1.0,
            position: (0.5, 0.5),
            content: None,
            background: None,
        }
    }
}

impl Placing {
    /// Draws the picture in this size.
    fn draw(&self, picture: &Picture, (width, height): (i32, i32)) -> Picture {
        let content = self.content.unwrap_or_else(|| {
            let (width, height) = picture.size();
            PixelRect::between((0, 0), (width - 1, height - 1))
        });
        let (of_width, of_height) = (content.width as f32, content.height as f32);
        let shape = width as f32 / height as f32;
        let across = match self.fit {
            Fit::Fill => of_width.min(of_height * shape),
            Fit::Whole => of_width.max(of_height * shape),
            Fit::Stretch | Fit::Cape => of_width,
        };
        let down = if matches!(self.fit, Fit::Stretch | Fit::Cape) {
            of_height
        } else {
            across / shape
        };
        let (across, down) = (across / self.zoom, down / self.zoom);
        let left = content.x as f32 + (of_width - across) * self.position.0;
        let top = content.y as f32 + (of_height - down) * self.position.1;

        let mut drawn = Picture::empty((width, height));
        for y in 0..height {
            for x in 0..width {
                let span = |start: f32, length: f32, at: i32, of: i32| {
                    let each = length / of as f32;
                    (start + at as f32 * each, start + (at + 1) as f32 * each)
                };
                drawn[(x, y)] = blend(picture, span(left, across, x, width), span(top, down, y, height));
            }
        }
        drawn
    }
}

/// What part of a picture looks like as a single pixel, with what's only partly in it counting for
/// less.
fn blend(picture: &Picture, across: (f32, f32), down: (f32, f32)) -> Rgba {
    let covered = |(from, to): (f32, f32), at: i32| (to.min(at as f32 + 1.0) - from.max(at as f32)).max(0.0);
    let pixels = |(from, to): (f32, f32)| from.floor() as i32..to.ceil() as i32;
    let (mut color, mut alpha, mut area) = ([0.0; 3], 0.0, 0.0);
    for y in pixels(down) {
        for x in pixels(across) {
            let part = covered(across, x) * covered(down, y);
            area += part;
            let Some(pixel) = picture.get(x, y) else {
                continue;
            };
            let weight = part * pixel[3] as f32 / 255.0;
            alpha += weight;
            for (sum, channel) in color.iter_mut().zip(pixel) {
                *sum += channel as f32 * weight;
            }
        }
    }
    if alpha <= 0.0 || area <= 0.0 {
        return TRANSPARENT;
    }
    let [red, green, blue] = color.map(|sum| (sum / alpha).round() as u8);
    [red, green, blue, (alpha / area * 255.0).round() as u8]
}

/// Draws a picture on the outside of a cape, or of its overlay, and if asked on its wings too. The
/// other sides of a cape take on its colours, while those of an overlay stay empty. A picture that's
/// a cape already covers all of it, and is only given wings if it has none.
pub fn on_cape(picture: &Picture, canvas: Canvas, placing: &Placing, overlay: bool, with_wings: bool) -> Picture {
    if placing.fit == Fit::Cape {
        let mut cape = whole_cape(picture, canvas);
        if let Some(background) = placing.background {
            without_background(&mut cape, canvas, background);
        }
        if with_wings && !wings::are_drawn(&cape, canvas) {
            draw_wings(&mut cape, canvas);
        }
        return cape;
    }
    let mut cape = Picture::empty(canvas.size());
    let parts = [Some(BodyPartType::Cape), with_wings.then_some(BodyPartType::Elytra)];
    for part in parts.into_iter().flatten() {
        let rect = Layout::of(canvas).face(part, Side::Back).expect("both have an outside").rect;
        let drawn = placing.draw(picture, (rect.width, rect.height));
        for (x, y) in rect.pixels() {
            cape[(x, y)] = drawn[(x - rect.x, y - rect.y)];
        }
    }
    if !overlay {
        fill_around(&mut cape, canvas);
    }
    if with_wings {
        wings::shape(&mut cape, canvas, !overlay);
    }
    cape
}

#[cfg(test)]
mod tests {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    };

    use image::{Delay, Frame, RgbaImage, codecs::gif::GifEncoder};

    use super::{Capes, Fit, Footage, MOST_FRAMES, Placing, on_cape, shrunk};
    use crate::skin_editor::{layout::Canvas, picture::Picture, wings};

    const RED: [u8; 4] = [255, 0, 0, 255];
    const BLUE: [u8; 4] = [0, 0, 255, 255];

    fn gif(frames: &[([u8; 4], u32)]) -> Vec<u8> {
        gif_of(frames, |color| RgbaImage::from_pixel(4, 2, image::Rgba(color)))
    }

    fn gif_of(frames: &[([u8; 4], u32)], draw: impl Fn([u8; 4]) -> RgbaImage) -> Vec<u8> {
        let mut gif = Vec::new();
        let mut encoder = GifEncoder::new_with_speed(&mut gif, 30);
        for (color, duration) in frames {
            let picture = draw(*color);
            let delay = Delay::from_numer_denom_ms(*duration, 1);
            encoder.encode_frame(Frame::from_parts(picture, 0, 0, delay)).unwrap();
        }
        drop(encoder);
        gif
    }

    fn read(bytes: &[u8]) -> Option<Footage> {
        Footage::read(bytes, &AtomicUsize::new(0), &AtomicBool::new(false))
    }

    #[test]
    fn reads_every_frame_with_its_duration() {
        let count = AtomicUsize::new(0);
        let bytes = gif(&[(RED, 40), (BLUE, 200), (RED, 0)]);
        let footage = Footage::read(&bytes, &count, &AtomicBool::new(false)).unwrap();
        let frames: Vec<_> = footage.frames.iter().map(|(frame, duration)| (frame[(1, 1)], *duration)).collect();
        assert_eq!(frames, [(RED, 40), (BLUE, 200), (RED, 100)], "no time at all means as long as usual");
        assert_eq!(count.load(Ordering::Relaxed), 3);
        assert!(read(b"not a picture").is_none());
        assert!(Footage::read(&bytes, &count, &AtomicBool::new(true)).is_none());
    }

    #[test]
    fn long_animations_keep_their_length() {
        let bytes = gif(&vec![(RED, 30); MOST_FRAMES * 2 + 5]);
        let footage = read(&bytes).unwrap();
        assert!(footage.frames.len() <= MOST_FRAMES && footage.frames.len() > MOST_FRAMES / 4);
        let length: u32 = footage.frames.iter().map(|(_, duration)| duration).sum();
        assert_eq!(length, 30 * (MOST_FRAMES as u32 * 2 + 5));
    }

    #[test]
    fn animated_capes_are_told_from_other_animations() {
        // The way MinecraftCapes takes them, with a whole cape in every frame
        let draw = |width: u32, below: [u8; 4]| {
            move |color| {
                let color_at = |y| if y < width / 64 * 17 { color } else { below };
                RgbaImage::from_fn(width, width / 2, |_, y| image::Rgba(color_at(y)))
            }
        };
        let cape = Footage::read_cape(&gif_of(&[(RED, 100), (BLUE, 250)], draw(128, [0; 4]))).unwrap();
        let frames: Vec<_> = cape
            .frames
            .iter()
            .map(|frame| (frame.picture.dimensions(), frame.picture.get_pixel(9, 9).0, frame.duration))
            .collect();
        assert_eq!(frames, [((128, 64), RED, 100), ((128, 64), BLUE, 250)]);

        let filled = gif_of(&[(RED, 100)], draw(128, BLUE));
        assert!(Footage::read_cape(&filled).is_none(), "it could be any picture");
        let footage = read(&filled).unwrap();
        assert_eq!((footage.capes, footage.frames[0].0.size()), (Capes::Possibly, (128, 64)));
        assert_eq!(read(&gif(&[(RED, 40)])).unwrap().capes, Capes::No);

        // As many as there can be in a cape this large, which has to be one of the usual sizes
        let large = Footage::read_cape(&gif_of(&vec![(RED, 100); 40], draw(1024, [0; 4]))).unwrap();
        assert_eq!((large.frames.len(), large.frames[0].picture.dimensions()), (20, (512, 256)));
        let odd = Footage::read_cape(&gif_of(&[(RED, 100)], draw(192, [0; 4]))).unwrap();
        assert_eq!(odd.frames[0].picture.dimensions(), (256, 128));
    }

    #[test]
    fn a_photo_can_be_a_cape() {
        // SkinMC takes JPGs, in which nothing can be see-through
        let mut jpg = Vec::new();
        let picture = image::RgbImage::from_pixel(64, 32, image::Rgb([200, 30, 40]));
        picture.write_to(&mut std::io::Cursor::new(&mut jpg), image::ImageFormat::Jpeg).unwrap();
        let cape = Footage::read_cape(&jpg).unwrap();
        assert_eq!((cape.frames.len(), cape.frames[0].picture.dimensions()), (1, (64, 32)));
        assert!(crate::cape::is_from_pandora(&cape.to_png()));

        let canvas = Canvas::Cape { scale: 2 };
        let placing = Placing {
            fit: Fit::Cape,
            ..Placing::default()
        };
        let drawn = on_cape(&halves().resized((64, 32)), canvas, &placing, false, false);
        assert_eq!((drawn[(0, 63)], drawn[(127, 0)]), (RED, BLUE), "it covers all there is");
    }

    /// A cape with everything on it at any size, whose wings have the usual shape.
    fn whole_cape(width: u32, around: [u8; 4]) -> RgbaImage {
        let canvas = Canvas::Cape { scale: 1 };
        let wings: Vec<_> = wings::pixels(canvas).collect();
        RgbaImage::from_fn(width, width / 2, |x, y| {
            let at = ((x * 64 / width) as i32, (y * 64 / width) as i32);
            image::Rgba(match at {
                (..22, ..17) => RED,
                at if wings.contains(&at) => BLUE,
                _ => around,
            })
        })
    }

    fn png(picture: &RgbaImage) -> Vec<u8> {
        let mut png = std::io::Cursor::new(Vec::new());
        picture.write_to(&mut png, image::ImageFormat::Png).unwrap();
        png.into_inner()
    }

    #[test]
    fn whole_capes_of_any_size_are_recognised() {
        for (width, kept) in [(2048, 512), (1000, 512), (300, 512), (192, 256), (128, 128)] {
            let footage = read(&png(&whole_cape(width, [0; 4]))).unwrap();
            assert_eq!((footage.capes, footage.placing().fit), (Capes::Surely, Fit::Cape), "{width}");
            assert!(footage.has_wings());
            let cape = Footage::read_cape(&png(&whole_cape(width, [0; 4]))).unwrap();
            let picture = &cape.frames[0].picture;
            assert_eq!(picture.dimensions(), (kept, kept / 2));
            let at = |x: u32, y: u32| picture.get_pixel((x * 2 + 1) * kept / 128, (y * 2 + 1) * kept / 128).0;
            assert_eq!((at(5, 5), at(40, 10), at(45, 4)), (RED, BLUE, [0; 4]), "{width}");
        }
    }

    #[test]
    fn a_background_around_a_cape_is_left_out() {
        // A GIF or JPG that was made without transparency
        const WHITE: [u8; 4] = [255; 4];
        let cape = Footage::read_cape(&png(&whole_cape(256, WHITE))).unwrap();
        let picture = Picture::from_image(&cape.frames[0].picture);
        let canvas = Canvas::Cape { scale: 4 };
        assert_eq!((picture[(20, 20)], picture[(160, 40)]), (RED, BLUE));
        for at in [(255, 127), (0, 127), (120, 40), (183, 16)] {
            assert_eq!(picture[at][3], 0, "{at:?}");
        }
        assert!(wings::are_drawn(&picture, canvas) && !wings::are_boxes(&picture, canvas));

        // White isn't left out of the cape itself, and wings that are all white aren't there
        let mut plain = whole_cape(256, WHITE);
        plain.enumerate_pixels_mut().for_each(|(x, y, pixel)| {
            if x >= 88 || (x, y) == (20, 20) {
                pixel.0 = WHITE;
            }
        });
        let footage = read(&png(&plain)).unwrap();
        assert!(footage.capes == Capes::Surely && !footage.has_wings());
        let with_wings = on_cape(&footage.frames[0].0, canvas, &footage.placing(), false, true);
        assert_eq!((with_wings[(20, 20)], with_wings[(160, 40)], with_wings[(183, 16)][3]), (WHITE, RED, 0));
    }

    #[test]
    fn frames_can_be_one_under_another() {
        let frame = whole_cape(128, [0; 4]);
        let mut strip = RgbaImage::new(128, 64 * 3);
        for index in 0..3 {
            image::imageops::replace(&mut strip, &frame, 0, 64 * index);
        }
        let footage = read(&png(&strip)).unwrap();
        assert_eq!((footage.frames.len(), footage.capes), (3, Capes::Surely));
        assert_eq!(footage.frames[2].0.size(), (128, 64));
    }

    #[test]
    fn what_is_in_a_picture_fills_the_cape() {
        // Red and blue halves with nothing around them, in one corner of the picture
        let mut picture = RgbaImage::new(120, 90);
        image::imageops::replace(&mut picture, &halves().to_image(), 70, 60);
        let footage = read(&png(&picture)).unwrap();
        let canvas = Canvas::Cape { scale: 1 };
        let cape = on_cape(&footage.frames[0].0, canvas, &footage.placing(), false, true);
        assert_eq!((cape[(1, 1)], cape[(10, 16)], cape[(1, 16)]), (RED, BLUE, RED));

        // One that's as wide for its height as a cape is has been placed already
        let placed = RgbaImage::from_fn(100, 160, |_, y| image::Rgba(if y < 80 { RED } else { [0; 4] }));
        let footage = read(&png(&placed)).unwrap();
        let cape = on_cape(&footage.frames[0].0, canvas, &footage.placing(), false, true);
        assert_eq!((cape[(5, 8)], cape[(5, 9)][3]), (RED, 0));
    }

    #[test]
    fn large_pictures_are_made_smaller() {
        assert_eq!(shrunk(Picture::empty((640, 320))).size(), (320, 160));
        assert_eq!(shrunk(Picture::empty((4000, 100))).size(), (640, 16));
        assert_eq!(shrunk(Picture::empty((100, 90))).size(), (100, 90));
    }

    /// Red on the left half and blue on the right.
    fn halves() -> Picture {
        let mut picture = Picture::empty((40, 20));
        for y in 0..20 {
            for x in 0..40 {
                picture[(x, y)] = if x < 20 { RED } else { BLUE };
            }
        }
        picture
    }

    #[test]
    fn pictures_fill_fit_or_stretch() {
        let sides = |placing: Placing| {
            let drawn = placing.draw(&halves(), (10, 16));
            (drawn[(0, 8)], drawn[(9, 8)], drawn[(0, 0)][3])
        };
        let placing = Placing::default();
        assert_eq!(sides(placing), (RED, BLUE, 255));
        let left = Placing {
            position: (0.0, 0.5),
            ..placing
        };
        assert_eq!(sides(left), (RED, RED, 255), "only the left of it is seen");
        let whole = Placing {
            fit: Fit::Whole,
            ..placing
        };
        assert_eq!(sides(whole), (RED, BLUE, 0), "with nothing above");
        let stretched = Placing {
            fit: Fit::Stretch,
            zoom: 2.0,
            ..placing
        };
        assert_eq!(sides(stretched), (RED, BLUE, 255));
    }

    #[test]
    fn a_cape_takes_on_the_colours_around_its_outside() {
        let picture = Arc::new(halves());
        let canvas = Canvas::Cape { scale: 2 };
        let placing = Placing::default();
        let cape = on_cape(&picture, canvas, &placing, false, true);
        // The narrow sides, on either side of the outside
        assert_eq!((cape[(0, 10)], cape[(22, 10)]), (RED, BLUE));
        assert_eq!((cape[(2, 0)], cape[(21, 1)]), (RED, BLUE), "the top");
        assert_eq!(cape[(30, 10)], [128, 0, 128, 255], "the lining");
        assert_eq!((cape[(72, 10)], cape[(91, 30)]), (RED, BLUE), "the wing");
        assert_eq!((cape[(91, 6)][3], cape[(60, 30)][3]), (0, 0), "which has the shape of one, and no lining");

        let overlay = on_cape(&picture, canvas, &placing, true, false);
        assert_eq!((overlay[(2, 2)], overlay[(0, 10)][3], overlay[(72, 10)][3]), (RED, 0, 0));
        let overlay = on_cape(&picture, canvas, &placing, true, true);
        assert_eq!((overlay[(72, 10)], overlay[(91, 6)][3], overlay[(71, 10)][3]), (RED, 0, 0));
    }
}
