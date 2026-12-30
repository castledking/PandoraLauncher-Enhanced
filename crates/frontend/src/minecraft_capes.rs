//! Capes for MinecraftCapes, whose mod shows them in game to everyone else who has it.
//!
//! It knows no overlays, and shows every frame equally long. Capes are uploaded as a
//! picture for one that isn't animated, and otherwise a GIF with the whole cape in every frame.

use std::time::Duration;

use image::{
    Delay, Frame, RgbaImage,
    codecs::gif::{GifEncoder, Repeat},
};

use bridge::capes::MinecraftCapesChange as Change;
use schema::unique_bytes::UniqueBytes;

use crate::{
    cape::{Cape, CapeFrame},
    ears,
    skin_editor::{color::drawn_over, picture::Picture},
};

pub const GALLERY_PAGE: &str = "https://minecraftcapes.net/gallery";
pub const UPLOAD_PAGE: &str = "https://minecraftcapes.net/account/profile";
/// Its mod on Modrinth.
pub const MOD: &str = "9gNVPfzw";
pub const MOD_NAME: &str = "MinecraftCapes";

/// How long the mod shows each frame, in milliseconds.
const FRAME: u64 = 100;
/// How many frames MinecraftCapes' own tools make at most.
const MOST_FRAMES: u64 = 64;

/// Animated capes can also be worn as a still without MinecraftCapes Premium.
pub struct Upload {
    png: UniqueBytes,
    gif: Option<UniqueBytes>,
    /// Whether it takes less time than the cape does, for all of it to be in there.
    pub is_faster: bool,
}

impl Upload {
    /// MinecraftCapes expects a 14×7 PNG. Leave the original in the library untouched.
    pub fn ears(picture: &RgbaImage) -> Self {
        let reduced = image::imageops::resize(picture, ears::WIDTH, ears::HEIGHT, image::imageops::FilterType::Nearest);
        Self {
            png: Picture::from_image(&reduced).to_png().into(),
            gif: None,
            is_faster: false,
        }
    }

    pub fn new(cape: &Cape) -> Self {
        let png = Picture::from_image(&seen_at(cape, Duration::ZERO)).to_png().into();
        let length = length(cape);
        if length == 0 {
            return Self {
                png,
                gif: None,
                is_faster: false,
            };
        }
        let count = ((length + FRAME / 2) / FRAME).clamp(2, MOST_FRAMES);
        let mut file = Vec::new();
        let mut encoder = GifEncoder::new_with_speed(&mut file, 10);
        encoder.set_repeat(Repeat::Infinite).expect("a Vec can be written to");
        for index in 0..count {
            // What's seen halfway through it
            let picture = seen_at(cape, Duration::from_micros((index * 2 + 1) * length * 1000 / (count * 2)));
            let frame = Frame::from_parts(picture, 0, 0, Delay::from_numer_denom_ms(FRAME as u32, 1));
            encoder.encode_frame(frame).expect("every frame is as large as the first");
        }
        drop(encoder);
        Self {
            png,
            gif: Some(file.into()),
            is_faster: length > (count + 1) * FRAME,
        }
    }

    pub fn is_animated(&self) -> bool {
        self.gif.is_some()
    }

    pub fn file(&self, still: bool) -> (UniqueBytes, &'static str) {
        match &self.gif {
            Some(gif) if !still => (gif.clone(), "gif"),
            _ => (self.png.clone(), "png"),
        }
    }

    pub fn change(&self, ears: bool, still: bool) -> Change {
        if ears {
            return Change::Ears(self.png.clone());
        }
        match &self.gif {
            Some(gif) if !still => Change::AnimatedCape(gif.clone()),
            _ => Change::Cape(self.png.clone()),
        }
    }
}

/// How long it takes until a cape and its overlay are back where they started, in milliseconds. If
/// that would be too long, it's until the one that takes longer is.
fn length(cape: &Cape) -> u64 {
    let length = |frames: &[CapeFrame]| match frames {
        [] | [_] => 0,
        frames => frames.iter().map(|frame| frame.duration as u64).sum(),
    };
    match (length(&cape.frames), length(&cape.overlay)) {
        (0, length) | (length, 0) => length,
        (frames, overlay) => {
            let together = frames / divisor(frames, overlay) * overlay;
            if together <= MOST_FRAMES * FRAME {
                together
            } else {
                frames.max(overlay)
            }
        },
    }
}

fn divisor(a: u64, b: u64) -> u64 {
    if b == 0 { a } else { divisor(b, a % b) }
}

fn seen_at(cape: &Cape, elapsed: Duration) -> RgbaImage {
    let (textures, _) = cape.at(elapsed);
    let mut picture = (*textures.cape).clone();
    if let Some(over) = &textures.overlay {
        for (under, over) in picture.pixels_mut().zip(over.pixels()) {
            under.0 = drawn_over(under.0, over.0, 1.0);
        }
    }
    picture
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use image::Rgba;

    use super::*;
    use crate::skin_editor::footage::Footage;

    const RED: [u8; 4] = [255, 0, 0, 255];
    const GREEN: [u8; 4] = [0, 255, 0, 255];
    const BLUE: [u8; 4] = [0, 0, 255, 255];

    /// Frames with a cape of this colour, and nothing below it.
    fn frames(colors: &[[u8; 4]], duration: u32) -> Vec<CapeFrame> {
        let draw = |color: [u8; 4]| RgbaImage::from_fn(128, 64, |_, y| Rgba(if y < 34 { color } else { [0; 4] }));
        colors
            .iter()
            .map(|color| CapeFrame {
                picture: Arc::new(draw(*color)),
                duration,
            })
            .collect()
    }

    fn colors(upload: &Upload) -> Vec<[u8; 4]> {
        let cape = Footage::read_cape(&upload.file(false).0).unwrap();
        assert!(cape.frames.iter().all(|frame| frame.duration == FRAME as u32 || cape.frames.len() == 1));
        cape.frames.iter().map(|frame| frame.picture.get_pixel(9, 9).0).collect()
    }

    fn cape(frames: Vec<CapeFrame>, overlay: Vec<CapeFrame>) -> Cape {
        Cape {
            frames,
            overlay,
            from_pandora: true,
        }
    }

    #[test]
    fn ears_are_uploaded_at_the_size_the_site_accepts() {
        for scale in [1, 4] {
            let original = RgbaImage::from_pixel(14 * scale, 7 * scale, Rgba(GREEN));
            let upload = Upload::ears(&original);
            let uploaded = ears::read(&upload.png).unwrap();
            assert_eq!(uploaded.dimensions(), (14, 7));
            assert_eq!(uploaded.get_pixel(0, 0).0, GREEN);
        }
    }

    #[test]
    fn overlays_become_part_of_the_cape() {
        let still = Upload::new(&cape(frames(&[RED], 100), frames(&[[0, 0, 255, 128]], 100)));
        assert_eq!((still.file(false).1, still.is_faster), ("png", false));
        assert!(!crate::cape::is_from_pandora(&still.png), "it's a cape like any other");
        let [red, green, blue, alpha] = colors(&still)[0];
        assert_eq!((red, green, blue, alpha), (127, 0, 128, 255));
    }

    #[test]
    fn every_frame_is_shown_equally_long() {
        let upload = Upload::new(&cape(frames(&[RED, GREEN], 200), Vec::new()));
        assert_eq!((upload.file(false).1, upload.is_faster), ("gif", false));
        assert_eq!(colors(&upload), [RED, RED, GREEN, GREEN]);

        // The overlay comes around twice as often
        let overlay = frames(&[BLUE, [0; 4]], 100);
        assert_eq!(colors(&Upload::new(&cape(frames(&[RED, GREEN], 200), overlay))), [BLUE, RED, BLUE, GREEN]);
        assert_eq!(colors(&Upload::new(&cape(frames(&[RED, GREEN], 30), Vec::new()))), [RED, GREEN]);
    }

    #[test]
    fn still_choice_saves_and_uploads_the_first_frame_with_the_overlay() {
        let upload = Upload::new(&cape(frames(&[RED, GREEN], 200), frames(&[BLUE, [0; 4]], 100)));
        let (png, extension) = upload.file(true);
        assert_eq!(extension, "png");
        let picture = image::load_from_memory(&png).unwrap().into_rgba8();
        assert_eq!(picture.get_pixel(9, 9).0, BLUE);
        assert!(matches!(upload.change(false, true), Change::Cape(file) if file == png));
        let (gif, extension) = upload.file(false);
        assert_eq!(extension, "gif");
        assert!(matches!(upload.change(false, false), Change::AnimatedCape(file) if file == gif));
        assert!(matches!(Upload::ears(&picture).change(true, false), Change::Ears(_)));
    }

    #[test]
    fn long_capes_are_sped_up_to_fit() {
        let upload = Upload::new(&cape(frames(&[RED, GREEN], 10_000), frames(&[BLUE, [0; 4]], 9_999)));
        assert!(upload.is_faster);
        let colors = colors(&upload);
        assert_eq!(colors.len(), MOST_FRAMES as usize);
        assert_eq!((colors[0], colors[40]), (BLUE, GREEN));
    }
}
