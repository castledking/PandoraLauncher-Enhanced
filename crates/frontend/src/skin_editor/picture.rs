//! The pixels of a whole skin, or of one frame of a cape.

use std::ops::{Index, IndexMut};

use image::{ImageEncoder, RgbaImage, codecs::png::PngEncoder};

use super::color::{Rgba, TRANSPARENT};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picture {
    width: i32,
    height: i32,
    pixels: Vec<Rgba>,
}

impl Picture {
    pub fn empty((width, height): (i32, i32)) -> Self {
        Self {
            width,
            height,
            pixels: vec![TRANSPARENT; (width * height) as usize],
        }
    }

    pub fn from_image(image: &RgbaImage) -> Self {
        Self {
            width: image.width() as i32,
            height: image.height() as i32,
            pixels: image.pixels().map(|pixel| pixel.0).collect(),
        }
    }

    pub fn to_image(&self) -> RgbaImage {
        RgbaImage::from_raw(self.width as u32, self.height as u32, self.pixels.as_flattened().to_vec())
            .expect("there's a pixel for each place")
    }

    pub fn to_png(&self) -> Vec<u8> {
        let mut png = Vec::new();
        PngEncoder::new(&mut png)
            .write_image(
                self.pixels.as_flattened(),
                self.width as u32,
                self.height as u32,
                image::ExtendedColorType::Rgba8,
            )
            .expect("there's a pixel for each place");
        png
    }

    pub fn size(&self) -> (i32, i32) {
        (self.width, self.height)
    }

    pub fn pixels(&self) -> &[Rgba] {
        &self.pixels
    }

    pub fn pixels_mut(&mut self) -> &mut [Rgba] {
        &mut self.pixels
    }

    pub fn get(&self, x: i32, y: i32) -> Option<Rgba> {
        let inside = (0..self.width).contains(&x) && (0..self.height).contains(&y);
        inside.then(|| self[(x, y)])
    }

    pub fn is_empty(&self) -> bool {
        self.pixels.iter().all(|pixel| pixel[3] == 0)
    }

    /// The same in another size. Pixels stay sharp when there are more of them, and are averaged
    /// when there are fewer.
    pub fn resized(&self, size: (i32, i32)) -> Self {
        let mut resized = Self::empty(size);
        for y in 0..size.1 {
            for x in 0..size.0 {
                let from = |at: i32, size: i32, of: i32| {
                    let start = (at as i64 * of as i64 / size as i64) as i32;
                    let end = ((at + 1) as i64 * of as i64 / size as i64) as i32;
                    start..end.max(start + 1)
                };
                let (across, down) = (from(x, size.0, self.width), from(y, size.1, self.height));
                resized[(x, y)] = average(down.flat_map(|y| across.clone().map(move |x| self[(x, y)])));
            }
        }
        resized
    }
}

/// The colour a number of pixels look like together, those more solid counting for more.
pub fn average(pixels: impl Iterator<Item = Rgba>) -> Rgba {
    let (mut sum, mut alpha, mut count) = ([0u32; 3], 0u32, 0u32);
    for pixel in pixels {
        let weight = pixel[3] as u32;
        for (sum, channel) in sum.iter_mut().zip(pixel) {
            *sum += channel as u32 * weight;
        }
        alpha += weight;
        count += 1;
    }
    if alpha == 0 {
        return TRANSPARENT;
    }
    let [red, green, blue] = sum.map(|sum| ((sum + alpha / 2) / alpha) as u8);
    [red, green, blue, ((alpha + count / 2) / count) as u8]
}

impl Index<(i32, i32)> for Picture {
    type Output = Rgba;

    fn index(&self, (x, y): (i32, i32)) -> &Rgba {
        &self.pixels[(y * self.width + x) as usize]
    }
}

impl IndexMut<(i32, i32)> for Picture {
    fn index_mut(&mut self, (x, y): (i32, i32)) -> &mut Rgba {
        &mut self.pixels[(y * self.width + x) as usize]
    }
}

#[cfg(test)]
mod tests {
    use super::Picture;

    #[test]
    fn resizing_keeps_pixels_sharp_or_averages_them() {
        let mut small = Picture::empty((2, 1));
        small[(0, 0)] = [100, 0, 0, 255];
        let large = small.resized((4, 2));
        assert_eq!((large[(1, 1)], large[(2, 0)]), ([100, 0, 0, 255], [0; 4]));
        assert_eq!(large.resized((2, 1)), small);
        // An empty pixel has no colour to darken the others with
        assert_eq!(large.resized((1, 1))[(0, 0)], [100, 0, 0, 128]);
        assert!(!large.is_empty() && Picture::empty((3, 3)).is_empty());
        assert_eq!((large.get(3, 1), large.get(4, 0), large.get(0, -1)), (Some([0; 4]), None, None));
        assert_eq!(Picture::from_image(&large.to_image()), large);
    }
}
