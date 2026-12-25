//! Pictures and animations from elsewhere, and putting them on a cape.

use std::{
    io::Cursor,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

use image::{
    AnimationDecoder, Frames, ImageDecoder, ImageFormat, RgbaImage,
    codecs::{gif::GifDecoder, png::PngDecoder, webp::WebPDecoder},
    metadata::Orientation,
};

use super::{
    color::{Rgba, TRANSPARENT},
    frames::fill_around,
    layout::{Canvas, Layout, Side},
    picture::Picture,
};
use crate::{
    cape::{Cape, CapeFrame, DEFAULT_DURATION, DURATIONS, is_surely_one, laid_out, most_frames, scale_of},
    skin_renderer::BodyPartType,
};

/// The shorter side of the pictures that are kept, which is as much as the largest cape can show.
const SHORTER_SIDE: i32 = 160;
const LONGER_SIDE: i32 = 640;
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
        let source = || Cursor::new(bytes);
        let animation = match image::guess_format(bytes).ok()? {
            ImageFormat::Gif => {
                let decoder = GifDecoder::new(source()).ok()?;
                Some((decoder.dimensions(), decoder.into_frames()))
            },
            ImageFormat::WebP => {
                let decoder = WebPDecoder::new(source()).ok()?;
                decoder.has_animation().then(|| (decoder.dimensions(), decoder.into_frames()))
            },
            ImageFormat::Png => {
                let decoder = PngDecoder::new(source()).ok()?;
                let (animated, size) = (decoder.is_apng().unwrap_or(false), decoder.dimensions());
                let animation = animated.then(|| decoder.apng().ok()).flatten();
                animation.map(|decoder| (size, decoder.into_frames()))
            },
            _ => None,
        };
        let footage = match animation {
            Some((size, frames)) => Self::keep(frames, Size::kept(size), read, cancelled),
            None => {
                let mut decoder = image::ImageReader::new(source()).with_guessed_format().ok()?.into_decoder().ok()?;
                let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
                let mut picture = image::DynamicImage::from_decoder(decoder).ok()?;
                picture.apply_orientation(orientation);
                let picture = picture.into_rgba8();
                let size = Size::kept(picture.dimensions());
                Self {
                    capes: size.capes(&picture),
                    frames: vec![(Arc::new(size.fitted(picture)), DEFAULT_DURATION)],
                }
            },
        };
        (!footage.frames.is_empty()).then_some(footage)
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
        let footage = Self::read(bytes, &AtomicUsize::new(0), &AtomicBool::new(false))?;
        (footage.capes == Capes::Surely).then(|| Cape {
            frames: footage
                .frames
                .iter()
                .map(|(picture, duration)| CapeFrame {
                    picture: Arc::new(picture.to_image()),
                    duration: (*duration).clamp(*DURATIONS.start(), *DURATIONS.end()),
                })
                .collect(),
            overlay: Vec::new(),
            from_pandora: true,
        })
    }

    fn keep(frames: Frames, size: Size, read: &AtomicUsize, cancelled: &AtomicBool) -> Self {
        let mut capes = Capes::No;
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
                capes = size.capes(&picture);
            }
            kept.push((Arc::new(size.fitted(picture)), duration));
        }
        Self { frames: kept, capes }
    }
}

/// The size that frames are kept in.
#[derive(Clone, Copy)]
enum Size {
    /// That of a whole cape, for frames that have the shape of one.
    Cape(Canvas),
    /// As large as it can be of use.
    Any,
}

impl Size {
    fn kept(size: (u32, u32)) -> Self {
        let Some(scale) = scale_of(size) else {
            return Self::Any;
        };
        let largest = Canvas::SCALES[Canvas::SCALES.len() - 1];
        let scale = Canvas::SCALES.into_iter().find(|known| *known as u32 >= scale).unwrap_or(largest);
        Self::Cape(Canvas::Cape { scale })
    }

    fn capes(self, frame: &RgbaImage) -> Capes {
        match self {
            Self::Any => Capes::No,
            Self::Cape(_) if is_surely_one(frame) => Capes::Surely,
            Self::Cape(_) => Capes::Possibly,
        }
    }

    fn fitted(self, frame: RgbaImage) -> Picture {
        match self {
            Self::Any => shrunk(Picture::from_image(&frame)),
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
}

impl Default for Placing {
    fn default() -> Self {
        Self {
            fit: Fit::default(),
            zoom: 1.0,
            position: (0.5, 0.5),
        }
    }
}

impl Placing {
    /// Draws the picture in this size.
    fn draw(&self, picture: &Picture, (width, height): (i32, i32)) -> Picture {
        let (of_width, of_height) = picture.size();
        let (of_width, of_height) = (of_width as f32, of_height as f32);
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
        let left = (of_width - across) * self.position.0;
        let top = (of_height - down) * self.position.1;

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
/// a cape already covers all of it.
pub fn on_cape(picture: &Picture, canvas: Canvas, placing: &Placing, overlay: bool, wings: bool) -> Picture {
    if placing.fit == Fit::Cape {
        return whole_cape(picture, canvas);
    }
    let mut cape = Picture::empty(canvas.size());
    let parts = [Some(BodyPartType::Cape), wings.then_some(BodyPartType::Elytra)];
    for part in parts.into_iter().flatten() {
        let rect = Layout::of(canvas).face(part, Side::Back).expect("both have an outside").rect;
        let drawn = placing.draw(picture, (rect.width, rect.height));
        for (x, y) in rect.pixels() {
            cape[(x, y)] = drawn[(x - rect.x, y - rect.y)];
        }
        if !overlay {
            fill_around(&mut cape, canvas, part);
        }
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
    use crate::skin_editor::{layout::Canvas, picture::Picture};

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
        assert_eq!((cape[(72, 10)], cape[(91, 10)]), (RED, BLUE), "the wing");

        let overlay = on_cape(&picture, canvas, &placing, true, false);
        assert_eq!((overlay[(2, 2)], overlay[(0, 10)][3], overlay[(72, 10)][3]), (RED, 0, 0));
    }
}
