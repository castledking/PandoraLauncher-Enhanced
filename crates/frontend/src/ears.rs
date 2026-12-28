//! Ears, which MinecraftCapes puts on the head. Both are drawn from the same small picture, which
//! is that of a box: its front, its back, and the narrow sides around them.

use image::{GenericImageView, ImageFormat, Pixel, RgbaImage, imageops::crop_imm};

pub const WIDTH: u32 = 14;
pub const HEIGHT: u32 = 7;
/// How many times as large as an ordinary one a picture may be. It isn't mistaken for a cape up to
/// that.
pub const MAX_SCALE: u32 = 16;
/// What's fainter than this isn't seen in game, and everything else is as if it were opaque.
const LEAST_ALPHA: u8 = 26;

/// Where the front is on an ordinary picture: from the left and top, and how large.
const FRONT: (u32, u32) = (1, 6);

/// The size of a small view of the ears on a head, for picking some.
pub const VIEW_SIZE: (u32, u32) = (20 * UNIT, 13 * UNIT);
/// How large a pixel of the skin is on that.
const UNIT: u32 = 5;

/// Reads the picture of ears the way it's seen in game, if a file is one. It can only be told by
/// its size.
pub fn read(file: &[u8]) -> Option<RgbaImage> {
    let size = image::ImageReader::with_format(std::io::Cursor::new(file), ImageFormat::Png)
        .into_dimensions()
        .ok()?;
    let scale = size.1 / HEIGHT;
    if !(1..=MAX_SCALE).contains(&scale) || size != (WIDTH * scale, HEIGHT * scale) {
        return None;
    }
    let mut picture = image::load_from_memory_with_format(file, ImageFormat::Png).ok()?.into_rgba8();
    for pixel in picture.pixels_mut() {
        pixel.0 = seen(pixel.0);
    }
    Some(picture)
}

/// What a pixel looks like in game, where it's either solid or not there.
pub fn seen([red, green, blue, alpha]: [u8; 4]) -> [u8; 4] {
    if alpha < LEAST_ALPHA {
        [0; 4]
    } else {
        [red, green, blue, 255]
    }
}

/// The front of the head on a skin, with what's worn over it.
pub fn face(skin: &[u8]) -> RgbaImage {
    let mut face = RgbaImage::new(8, 8);
    let Ok(skin) = image::load_from_memory_with_format(skin, ImageFormat::Png) else {
        return face;
    };
    for left in [8, 40] {
        for (x, y, pixel) in face.enumerate_pixels_mut() {
            if skin.in_bounds(left + x, 8 + y) {
                pixel.blend(&skin.get_pixel(left + x, 8 + y));
            }
        }
    }
    face
}

/// Both ears and the face between them, seen from the front.
pub fn view(ears: &RgbaImage, face: &RgbaImage) -> RgbaImage {
    let mut view = RgbaImage::new(VIEW_SIZE.0, VIEW_SIZE.1);
    let mut draw = |picture: &RgbaImage, left: u32, top: u32| {
        let size = 8 * UNIT;
        for (x, y) in (0..size).flat_map(|y| (0..size).map(move |x| (x, y))) {
            let from = picture.get_pixel(x * picture.width() / size, y * picture.height() / size);
            view.get_pixel_mut(left * UNIT + x, top * UNIT + y).blend(from);
        }
    };
    let scale = ears.width() / WIDTH;
    let (start, size) = (FRONT.0 * scale, FRONT.1 * scale);
    let front = crop_imm(ears, start, start, size, size).to_image();
    // They're drawn larger than they are on their picture, and reach behind the head
    draw(&front, 0, 0);
    draw(&front, 12, 0);
    draw(face, 6, 5);
    view
}

#[cfg(test)]
mod tests {
    use image::Rgba;

    use super::*;

    fn png(picture: &RgbaImage) -> Vec<u8> {
        let mut png = std::io::Cursor::new(Vec::new());
        picture.write_to(&mut png, ImageFormat::Png).unwrap();
        png.into_inner()
    }

    #[test]
    fn ears_are_told_by_their_size() {
        let of_size = |width, height| read(&png(&RgbaImage::from_pixel(width, height, Rgba([9, 9, 9, 255])))).is_some();
        assert!(of_size(14, 7) && of_size(28, 14) && of_size(224, 112));
        for (width, height) in [
            (7, 14),
            (14, 14),
            (15, 7),
            (14, 8),
            (64, 32),
            (448, 224),
            (28, 7),
            (1, 1),
        ] {
            assert!(!of_size(width, height), "{width}x{height}");
        }
        assert!(read(b"not a picture").is_none());
    }

    #[test]
    fn ears_are_solid_or_not_there() {
        let mut picture = RgbaImage::new(14, 7);
        picture.put_pixel(2, 2, Rgba([10, 20, 30, 10]));
        picture.put_pixel(3, 3, Rgba([10, 20, 30, 128]));
        let ears = read(&png(&picture)).unwrap();
        assert_eq!((ears.get_pixel(2, 2).0, ears.get_pixel(3, 3).0), ([0; 4], [10, 20, 30, 255]));
    }

    #[test]
    fn the_face_is_in_front_of_the_ears() {
        let (red, skin, hat) = ([255, 0, 0, 255], [200, 150, 100, 255], [0, 0, 255, 255]);
        let face = face(&png(&RgbaImage::from_fn(64, 64, |x, y| {
            Rgba(match (x, y) {
                (40..48, 8) => hat,
                (8..16, 8..16) => skin,
                _ => [0; 4],
            })
        })));
        for scale in [1, 3] {
            let ears = RgbaImage::from_fn(14 * scale, 7 * scale, |x, y| {
                let is_front = (scale..7 * scale).contains(&x) && y >= scale;
                Rgba(if is_front { red } else { [0; 4] })
            });
            let view = view(&ears, &face);
            let at = |x: u32, y: u32| view.get_pixel(x * UNIT + 2, y * UNIT + 2).0;
            assert_eq!([at(0, 0), at(7, 0), at(12, 0), at(19, 7)], [red; 4]);
            assert_eq!([at(6, 5), at(13, 5), at(6, 6), at(10, 12)], [hat, hat, skin, skin]);
            assert_eq!([at(9, 0), at(0, 8), at(19, 12)], [[0; 4]; 3]);
        }
    }
}
