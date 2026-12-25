//! Small blurred copies of pictures, to draw frosted glass over them with.

use image::RgbaImage;

/// How long the longer side of a copy gets. Stretched back to the size of a window, a pixel of it
/// covers less than the blur does.
const LONGER_SIDE: usize = 160;
/// How many pixels a copy repeats around its edges. What's next to a picture in the GPU's memory
/// is something else, and would be blended into the edges as the picture is stretched.
pub const FROSTED_MARGIN: usize = 1;
/// How far each pass of the blur reaches, and how many there are. Three come close to a Gaussian.
const REACH: usize = 2;
const PASSES: usize = 3;
/// How many pixels are looked at along each side of the area that one pixel of a copy stands for.
/// The blur evens out the ones that are missed.
const SAMPLES: usize = 4;

type Pixel = [f32; 4];

/// A blurred copy of a picture whose pixels are four bytes each, in any order. It's a lot smaller
/// than the picture, but for being `FROSTED_MARGIN` larger on every side.
pub fn frosted(pixels: &[u8], width: usize, height: usize) -> Option<RgbaImage> {
    if width == 0 || height == 0 || pixels.len() < width * height * 4 {
        return None;
    }
    let longer = width.max(height);
    let side = |length: usize| (length * LONGER_SIDE.min(longer) / longer).max(1);
    let (columns, rows) = (side(width), side(height));

    let mut small = shrink(pixels, (width, height), (columns, rows));
    for _ in 0..PASSES {
        // Turned on its side both times, which leaves it upright
        small = blur_rows_and_turn(&small, columns);
        small = blur_rows_and_turn(&small, rows);
    }

    let within = |position: u32, length: usize| (position as usize).saturating_sub(FROSTED_MARGIN).min(length - 1);
    let (outer_width, outer_height) = (columns + 2 * FROSTED_MARGIN, rows + 2 * FROSTED_MARGIN);
    Some(RgbaImage::from_fn(outer_width as u32, outer_height as u32, |x, y| {
        let pixel = small[within(y, rows) * columns + within(x, columns)];
        image::Rgba(pixel.map(|channel| channel.round() as u8))
    }))
}

fn shrink(pixels: &[u8], (width, height): (usize, usize), (columns, rows): (usize, usize)) -> Vec<Pixel> {
    // The middle of each of the samples, rather than their corners, so nothing is shifted
    let places = |length: usize, count: usize| -> Vec<usize> {
        let samples = count * SAMPLES;
        (0..samples).map(|sample| (2 * sample + 1) * length / (2 * samples)).collect()
    };
    let (xs, ys) = (places(width, columns), places(height, rows));

    let mut small = Vec::with_capacity(columns * rows);
    for ys in ys.chunks_exact(SAMPLES) {
        for xs in xs.chunks_exact(SAMPLES) {
            let mut sum = [0u32; 4];
            for y in ys {
                for x in xs {
                    let at = (y * width + x) * 4;
                    for (sum, channel) in sum.iter_mut().zip(&pixels[at..at + 4]) {
                        *sum += *channel as u32;
                    }
                }
            }
            small.push(sum.map(|sum| sum as f32 / (SAMPLES * SAMPLES) as f32));
        }
    }
    small
}

/// Averages every pixel with those beside it, and swaps rows with columns.
fn blur_rows_and_turn(pixels: &[Pixel], width: usize) -> Vec<Pixel> {
    let height = pixels.len() / width;
    let mut turned = vec![Pixel::default(); pixels.len()];
    for (y, row) in pixels.chunks_exact(width).enumerate() {
        for x in 0..width {
            let mut sum = Pixel::default();
            for offset in 0..=2 * REACH {
                let beside = row[(x + offset).saturating_sub(REACH).min(width - 1)];
                for (sum, channel) in sum.iter_mut().zip(beside) {
                    *sum += channel;
                }
            }
            turned[x * height + y] = sum.map(|sum| sum / (2 * REACH + 1) as f32);
        }
    }
    turned
}

#[cfg(test)]
mod tests {
    use super::{FROSTED_MARGIN, LONGER_SIDE, frosted};

    fn picture(width: usize, height: usize, pixel: impl Fn(usize, usize) -> [u8; 4]) -> Vec<u8> {
        (0..width * height).flat_map(|at| pixel(at % width, at / width)).collect()
    }

    #[test]
    fn a_plain_picture_stays_as_it_is() {
        let frosted = frosted(&picture(640, 360, |_, _| [10, 200, 90, 255]), 640, 360).unwrap();
        let margin = 2 * FROSTED_MARGIN as u32;
        assert_eq!(frosted.dimensions(), (LONGER_SIDE as u32 + margin, 90 + margin));
        assert!(frosted.pixels().all(|pixel| pixel.0 == [10, 200, 90, 255]));
    }

    #[test]
    fn an_edge_turns_into_a_gradient_in_the_same_place() {
        let half = |x: usize, y: usize| {
            if x + y < 500 {
                [0, 0, 0, 255]
            } else {
                [240, 240, 240, 255]
            }
        };
        let frosted = frosted(&picture(500, 500, half), 500, 500).unwrap();
        let along: Vec<u8> = (0..frosted.width()).map(|x| frosted.get_pixel(x, x)[0]).collect();
        assert!(along.is_sorted());
        assert_eq!((along[0], along[along.len() - 1]), (0, 240));
        // It's between the two in the middle, so they're as far from either side
        let middle = along.len() / 2;
        assert!((along[middle - 1] as i32 + along[middle] as i32 - 240).abs() <= 10, "{along:?}");
        // Neither side has bled all over the other
        assert_eq!((along[along.len() / 4], along[along.len() * 3 / 4]), (0, 240));
    }

    #[test]
    fn any_size_works() {
        for (width, height) in [(1, 1), (1, 400), (3000, 2), (161, 17), (7, 5)] {
            let frosted = frosted(&picture(width, height, |_, _| [7; 4]), width, height).unwrap();
            assert!(frosted.pixels().all(|pixel| pixel.0 == [7; 4]), "{width}×{height}");
        }
        assert!(frosted(&[], 0, 0).is_none() && frosted(&[0; 12], 2, 2).is_none());
    }
}
