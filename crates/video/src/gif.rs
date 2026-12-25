//! GIFs, unpacked a few frames ahead. All of the frames of a long one can take up gigabytes.

use std::{
    fs::File,
    io::{Seek, SeekFrom},
    path::Path,
    sync::mpsc,
    time::Duration,
};

use ::gif::{ColorOutput, DecodeOptions, Decoder, DisposalMethod, Frame};
use anyhow::{Context as _, bail, ensure};
use image::RgbaImage;
use weezl::{BitOrder, LzwStatus};

use crate::{VideoFrame, shrink_by, threads};

/// 8K. Nothing needs larger ones, and without a limit a tiny file could ask for gigabytes.
const MAX_PIXELS: usize = 7680 * 4320;

/// In BGRA order. All zero where nothing has been drawn, and otherwise the last byte is 255.
type Pixel = [u8; 4];

/// Plays the GIF over and over, until `emit` returns `false`.
pub fn play(path: &Path, emit: &mut dyn FnMut(VideoFrame) -> bool) -> anyhow::Result<()> {
    let file = File::open(path)?;
    let mut packed_frames = PackedFrames::open(&file)?;
    let mut canvas = Canvas::new(packed_frames.decoder.width().into(), packed_frames.decoder.height().into())?;

    std::thread::scope(|scope| {
        // Unpacking a frame can take as long as it's shown for, but unlike drawing it doesn't need
        // the frames before it. So the threads take turns, and several are unpacked at once
        let threads: Vec<_> = (0..threads())
            .map(|_| {
                let (to_unpack, packed) = mpsc::channel::<NextFrame>();
                let (unpacked_sender, unpacked) = mpsc::channel();
                scope.spawn(move || {
                    for mut next in packed {
                        next.unpack();
                        if unpacked_sender.send(next).is_err() {
                            break;
                        }
                    }
                });
                (to_unpack, unpacked)
            })
            .collect();

        let mut read = 0;
        let mut drawn = 0;
        let mut spare_buffers = Vec::new();
        for position in 0.. {
            while read < position + threads.len()
                && let Some(mut packed) = packed_frames.next()?
            {
                packed.indices = spare_buffers.pop().unwrap_or_default();
                threads[read % threads.len()].0.send(packed).context("unpacking a frame failed")?;
                read += 1;
            }
            if position == read {
                break;
            }
            let next = threads[position % threads.len()].1.recv().context("unpacking a frame failed")?;
            if next.is_first {
                ensure!(position == 0 || drawn > 0, "all of its frames are damaged");
                drawn = 0;
                canvas.clear();
            }
            if next.indices.is_empty() {
                continue;
            }
            canvas.draw(&next.frame, &next.indices, &next.colors);
            spare_buffers.push(next.indices);
            drawn += 1;
            let frame = VideoFrame {
                image: canvas.to_image(),
                duration: duration(next.frame.delay),
                resume_at: None,
                is_shrunk: shrink_by(canvas.width, canvas.height) > 1,
            };
            if !emit(frame) {
                return Ok(());
            }
        }
        ensure!(drawn > 0, "its only frame is damaged");
        Ok(())
    })
}

fn options() -> DecodeOptions {
    let mut options = DecodeOptions::new();
    options.set_color_output(ColorOutput::Indexed);
    options.skip_frame_decoding(true);
    options.allow_unknown_blocks(true);
    options
}

/// How long to show a frame that asks for `delay` hundredths of a second. Like in browsers, that
/// isn't taken literally when it's too short to have been meant.
fn duration(delay: u16) -> Duration {
    let delay = if delay <= 1 { 10 } else { delay };
    Duration::from_millis(u64::from(delay) * 10)
}

struct NextFrame {
    frame: Frame<'static>,
    /// Which of the colors each pixel has, once it's been unpacked. None if the frame is damaged.
    indices: Vec<u8>,
    colors: [Pixel; 256],
    /// Whether the GIF starts over with this one.
    is_first: bool,
}

impl NextFrame {
    /// The gif crate can do this too, but never returns if there's less in it than there should be.
    fn unpack(&mut self) {
        let size = usize::from(self.frame.width) * usize::from(self.frame.height);
        let mut unpacked = 0;
        if let Some((&code_size, mut packed)) = self.frame.buffer.split_first()
            && size <= MAX_PIXELS
            && (1..=11).contains(&code_size)
        {
            // Usually it has held another frame, and doesn't have to be filled
            self.indices.resize(size, 0);
            let mut decoder = weezl::decode::Decoder::new(BitOrder::Lsb, code_size);
            while unpacked < size {
                let result = decoder.decode_bytes(packed, &mut self.indices[unpacked..]);
                packed = &packed[result.consumed_in..];
                unpacked += result.consumed_out;
                if !matches!(result.status, Ok(LzwStatus::Ok)) {
                    break;
                }
            }
        }
        // As much as there is of it can still be drawn
        self.indices.truncate(unpacked);
    }
}

/// Where each row of a frame goes, in the order they're stored in.
fn row_order(frame: &Frame) -> impl Iterator<Item = usize> {
    let height = usize::from(frame.height);
    let (all, interlaced) = if frame.interlaced { (0, height) } else { (height, 0) };
    (0..all)
        .chain((0..interlaced).step_by(8))
        .chain((4..interlaced).step_by(8))
        .chain((2..interlaced).step_by(4))
        .chain((1..interlaced).step_by(2))
}

/// Reads the frames of a GIF over and over, without unpacking them.
struct PackedFrames<'a> {
    file: &'a File,
    decoder: Decoder<&'a File>,
    /// How many have been read since the beginning.
    read: usize,
}

impl<'a> PackedFrames<'a> {
    fn open(file: &'a File) -> anyhow::Result<Self> {
        Ok(Self {
            file,
            decoder: options().read_info(file)?,
            read: 0,
        })
    }

    /// `None` if there was only one, which is a picture then.
    fn next(&mut self) -> anyhow::Result<Option<NextFrame>> {
        let mut frame = self.decoder.read_next_frame().map(|frame| frame.cloned());
        if !matches!(frame, Ok(Some(_))) {
            // Either that was the last one, or it's damaged and only plays up to here
            match self.read {
                0 => {
                    frame?;
                    bail!("there are no frames in it");
                },
                1 => return Ok(None),
                _ => {},
            }
            self.file.seek(SeekFrom::Start(0))?;
            *self = Self::open(self.file)?;
            frame = self.decoder.read_next_frame().map(|frame| frame.cloned());
        }
        let frame = frame?.context("there are no frames in it")?;

        let palette = frame.palette.as_deref().or(self.decoder.global_palette()).unwrap_or_default();
        let mut colors = [[0; 4]; 256];
        for (index, (color, rgb)) in colors.iter_mut().zip(palette.chunks_exact(3)).enumerate() {
            if frame.transparent.map(usize::from) != Some(index) {
                *color = [rgb[2], rgb[1], rgb[0], 255];
            }
        }
        self.read += 1;
        Ok(Some(NextFrame {
            frame,
            indices: Vec::new(),
            colors,
            is_first: self.read == 1,
        }))
    }
}

/// A part of the canvas, all of it inside.
#[derive(Clone, Copy)]
struct Area {
    left: usize,
    top: usize,
    width: usize,
    height: usize,
}

/// What to do with a frame before the next one is drawn.
enum Disposal {
    Keep,
    Clear(Area),
    /// Put back what was there before.
    Restore(Area, Vec<Pixel>),
}

/// What the frames are drawn on, one over the other.
struct Canvas {
    width: usize,
    height: usize,
    pixels: Vec<Pixel>,
    disposal: Disposal,
}

impl Canvas {
    fn new(width: usize, height: usize) -> anyhow::Result<Self> {
        ensure!(width > 0 && height > 0, "it has no size");
        ensure!(width * height <= MAX_PIXELS, "{width}x{height} is too large");
        Ok(Self {
            width,
            height,
            pixels: vec![[0; 4]; width * height],
            disposal: Disposal::Keep,
        })
    }

    fn clear(&mut self) {
        self.pixels.fill([0; 4]);
        self.disposal = Disposal::Keep;
    }

    fn rows_mut(&mut self, area: Area) -> impl Iterator<Item = &mut [Pixel]> {
        let rows = self.pixels.chunks_exact_mut(self.width).skip(area.top).take(area.height);
        rows.map(move |row| &mut row[area.left..][..area.width])
    }

    fn draw(&mut self, frame: &Frame, indices: &[u8], colors: &[Pixel; 256]) {
        match std::mem::replace(&mut self.disposal, Disposal::Keep) {
            Disposal::Keep => {},
            Disposal::Clear(area) => self.rows_mut(area).for_each(|row| row.fill([0; 4])),
            Disposal::Restore(area, before) => {
                for (row, before) in self.rows_mut(area).zip(before.chunks_exact(area.width)) {
                    row.copy_from_slice(before);
                }
            },
        }

        // Whatever sticks out is cut off
        let (left, top) = (usize::from(frame.left), usize::from(frame.top));
        let area = Area {
            left,
            top,
            width: usize::from(frame.width).min(self.width.saturating_sub(left)),
            height: usize::from(frame.height).min(self.height.saturating_sub(top)),
        };
        if area.width == 0 || area.height == 0 {
            return;
        }
        self.disposal = match frame.dispose {
            DisposalMethod::Any | DisposalMethod::Keep => Disposal::Keep,
            DisposalMethod::Background => Disposal::Clear(area),
            DisposalMethod::Previous => {
                let before = self.rows_mut(area).flat_map(|row| row.iter().copied()).collect();
                Disposal::Restore(area, before)
            },
        };
        for (row, indices) in row_order(frame).zip(indices.chunks_exact(frame.width.into())) {
            if row >= area.height {
                continue;
            }
            let pixels = &mut self.pixels[(top + row) * self.width + left..][..area.width];
            for (pixel, index) in pixels.iter_mut().zip(indices) {
                // See-through ones leave what's there. Often there's no telling which comes next,
                // so it's a lot quicker without branching
                let color = u32::from_le_bytes(colors[usize::from(*index)]);
                let covers = (color.cast_signed() >> 31).cast_unsigned();
                *pixel = (u32::from_le_bytes(*pixel) & !covers | color).to_le_bytes();
            }
        }
    }

    /// What's on it, shrunk by a whole number if it's very large.
    fn to_image(&self) -> RgbaImage {
        let by = shrink_by(self.width, self.height);
        let pixels = match by {
            1 => self.pixels.clone(),
            // Known sizes are compiled into much quicker code
            2 => self.shrunk(2),
            3 => self.shrunk(3),
            _ => self.shrunk(by),
        };
        RgbaImage::from_raw((self.width / by) as u32, (self.height / by) as u32, pixels.into_flattened())
            .expect("there are as many pixels as in the image")
    }

    /// Averages each square of `by` by `by` pixels into one.
    #[inline(always)]
    fn shrunk(&self, by: usize) -> Vec<Pixel> {
        let (width, height) = (self.width / by, self.height / by);
        let count = (by * by) as u16;
        let mut shrunk = vec![[0; 4]; width * height];
        let mut sums = vec![[0u16; 4]; width];
        let squares = self.pixels.chunks_exact(self.width * by).zip(shrunk.chunks_exact_mut(width));
        for (rows, shrunk) in squares {
            sums.fill([0; 4]);
            for row in rows.chunks_exact(self.width) {
                for (sum, pixels) in sums.iter_mut().zip(row.chunks_exact(by)) {
                    for pixel in pixels {
                        for channel in 0..4 {
                            sum[channel] += u16::from(pixel[channel]);
                        }
                    }
                }
            }
            for (pixel, sum) in shrunk.iter_mut().zip(&sums) {
                for channel in 0..4 {
                    pixel[channel] = (sum[channel] / count) as u8;
                }
            }
            // Those that nothing has been drawn on have no color to add to the average
            for (pixel, sum) in shrunk.iter_mut().zip(&sums).filter(|(pixel, _)| pixel[3] != 255) {
                let drawn = (sum[3] / 255).max(1);
                for channel in 0..3 {
                    pixel[channel] = (sum[channel] / drawn) as u8;
                }
            }
        }
        shrunk
    }
}

#[cfg(test)]
mod tests {
    use std::{
        io::Cursor,
        path::{Path, PathBuf},
        time::Duration,
    };

    use ::gif::{DisposalMethod, Encoder, Frame};
    use image::{AnimationDecoder, codecs::gif::GifDecoder};
    use rand::{Rng, SeedableRng, rngs::StdRng};

    use super::Canvas;
    use crate::{VideoFrame, check, play};

    const PALETTE: &[u8] = &[0, 0, 0, 255, 0, 0, 0, 255, 0, 0, 0, 255, 10, 20, 30];

    struct TestFile(PathBuf);

    impl TestFile {
        fn new(name: &str, contents: &[u8]) -> Self {
            let path = std::env::temp_dir().join(format!("pandora-gif-{name}-{}", std::process::id()));
            std::fs::write(&path, contents).unwrap();
            Self(path)
        }
    }

    impl Drop for TestFile {
        fn drop(&mut self) {
            _ = std::fs::remove_file(&self.0);
        }
    }

    fn encode(width: u16, height: u16, frames: &[Frame]) -> Vec<u8> {
        let mut encoded = Vec::new();
        let mut encoder = Encoder::new(&mut encoded, width, height, PALETTE).unwrap();
        for frame in frames {
            encoder.write_frame(frame).unwrap();
        }
        drop(encoder);
        encoded
    }

    fn solid(width: u16, height: u16, index: u8) -> Frame<'static> {
        Frame {
            width,
            height,
            delay: 5,
            buffer: vec![index; usize::from(width) * usize::from(height)].into(),
            ..Frame::default()
        }
    }

    fn first_pixel(frame: &VideoFrame) -> [u8; 4] {
        frame.image.as_raw()[..4].try_into().unwrap()
    }

    /// Frames of every kind, from the whole canvas down to a corner of it.
    fn random_frames(random: &mut StdRng, width: u16, height: u16) -> Vec<Frame<'static>> {
        (0..40)
            .map(|_| {
                let is_whole = random.gen_bool(0.3);
                // Some of them stick out
                let (left, top) = if is_whole {
                    (0, 0)
                } else {
                    (random.gen_range(0..width), random.gen_range(0..height))
                };
                let frame_width = if is_whole { width } else { random.gen_range(1..=width) };
                let frame_height = if is_whole { height } else { random.gen_range(1..=height) };
                let palette = random.gen_bool(0.3).then(|| (0..15).map(|_| random.r#gen()).collect());
                Frame {
                    left,
                    top,
                    width: frame_width,
                    height: frame_height,
                    delay: random.gen_range(2..20),
                    transparent: random.gen_bool(0.7).then(|| random.gen_range(0..5)),
                    dispose: match random.gen_range(0..4) {
                        0 => DisposalMethod::Any,
                        1 => DisposalMethod::Keep,
                        2 => DisposalMethod::Background,
                        _ => DisposalMethod::Previous,
                    },
                    palette,
                    buffer: (0..usize::from(frame_width) * usize::from(frame_height))
                        .map(|_| random.gen_range(0..5))
                        .collect(),
                    ..Frame::default()
                }
            })
            .collect()
    }

    /// The same frame, with its rows stored in four passes: every eighth, those halfway between
    /// them, and so on.
    fn interlaced(frame: &Frame<'static>) -> Frame<'static> {
        let mut rows: Vec<_> = frame.buffer.chunks_exact(frame.width.into()).enumerate().collect();
        rows.sort_by_key(|(row, _)| match row % 8 {
            0 => 0,
            4 => 1,
            2 | 6 => 2,
            _ => 3,
        });
        Frame {
            interlaced: true,
            buffer: rows.into_iter().flat_map(|(_, row)| row).copied().collect(),
            ..frame.clone()
        }
    }

    #[test]
    fn frames_look_the_same_as_when_all_are_loaded_at_once() {
        let mut random = StdRng::seed_from_u64(7);
        for round in 0..10 {
            let frames = random_frames(&mut random, 23, 17);
            // The image crate can't read narrow ones that are interlaced
            let expected = GifDecoder::new(Cursor::new(encode(23, 17, &frames)))
                .unwrap()
                .into_frames()
                .collect_frames()
                .unwrap();
            assert_eq!(expected.len(), frames.len());

            let frames: Vec<_> = frames
                .iter()
                .map(|frame| {
                    if random.gen_bool(0.3) {
                        interlaced(frame)
                    } else {
                        frame.clone()
                    }
                })
                .collect();
            let file = TestFile::new(&format!("random-{round}"), &encode(23, 17, &frames));
            let playing = play(file.0.as_path().into(), 0);
            // It has to start over with an empty canvas
            for (index, expected) in expected.iter().enumerate().chain(expected.iter().enumerate()) {
                let frame = playing.recv().unwrap();
                assert_eq!(frame.duration, Duration::from(expected.delay()));
                let mut expected = expected.buffer().clone();
                for pixel in expected.chunks_exact_mut(4) {
                    pixel.swap(0, 2);
                    if pixel[3] == 0 {
                        pixel.fill(0);
                    }
                }
                assert!(frame.image == expected, "frame {index} of round {round} is different");
            }
        }
    }

    #[test]
    fn a_single_frame_is_a_picture() {
        let file = TestFile::new("single", &encode(4, 4, &[solid(4, 4, 1)]));
        let playing = play(file.0.as_path().into(), 0);
        assert_eq!(first_pixel(&playing.recv().unwrap()), [0, 0, 255, 255]);
        assert!(playing.recv().is_err());
    }

    #[test]
    fn frames_without_a_sensible_duration_are_slowed_down() {
        let frames: Vec<_> = [0, 1, 2, 300]
            .map(|delay| Frame {
                delay,
                ..solid(4, 4, 1)
            })
            .into();
        let file = TestFile::new("delays", &encode(4, 4, &frames));
        let durations: Vec<_> = play(file.0.as_path().into(), 0)
            .iter()
            .take(4)
            .map(|frame| frame.duration.as_millis())
            .collect();
        assert_eq!(durations, [100, 100, 20, 3000]);
    }

    #[test]
    fn a_damaged_ending_is_left_out() {
        let whole = encode(64, 64, &[solid(64, 64, 1), solid(64, 64, 2), solid(64, 64, 3)]);
        let file = TestFile::new("ending", &whole[..whole.len() - 20]);
        let colors: Vec<_> = play(file.0.as_path().into(), 0).iter().take(5).map(|frame| first_pixel(&frame)).collect();
        let (red, green) = ([0, 0, 255, 255], [0, 255, 0, 255]);
        assert_eq!(colors, [red, green, red, green, red]);
    }

    #[test]
    fn frames_are_drawn_as_far_as_they_go() {
        // Blue from top to bottom, then red but for the bottom half
        let mut half = solid(8, 8, 1);
        half.buffer = vec![1; 32].into();
        half.make_lzw_pre_encoded();
        let mut encoded = Vec::new();
        let mut encoder = Encoder::new(&mut encoded, 8, 8, PALETTE).unwrap();
        encoder.write_frame(&solid(8, 8, 3)).unwrap();
        encoder.write_lzw_pre_encoded_frame(&half).unwrap();
        drop(encoder);

        let file = TestFile::new("half", &encoded);
        let second = play(file.0.as_path().into(), 0).iter().nth(1).unwrap();
        let (top, bottom) = second.image.as_raw().split_at(32 * 4);
        assert!(top.chunks_exact(4).all(|pixel| pixel == [0, 0, 255, 255]));
        assert!(bottom.chunks_exact(4).all(|pixel| pixel == [255, 0, 0, 255]));
    }

    #[test]
    fn damaged_files_never_hang_or_crash() {
        let mut random = StdRng::seed_from_u64(3);
        let frames = random_frames(&mut random, 9, 7);
        let whole = encode(9, 7, &frames[..6]);
        assert!(check(&TestFile::new("whole", &whole).0).is_ok());
        for position in 0..whole.len() {
            let mut damaged = whole.clone();
            damaged[position] ^= 0xff;
            for contents in [&damaged[..], &whole[..position]] {
                let file = TestFile::new("damaged", contents);
                _ = play(file.0.as_path().into(), 0).iter().take(20).count();
            }
        }
        // None of the frames can be unpacked, but there's no end to them either
        let broken = Frame {
            buffer: vec![2, 0xff, 0xff].into(),
            ..solid(4, 4, 0)
        };
        let mut encoded = Vec::new();
        let mut encoder = Encoder::new(&mut encoded, 4, 4, PALETTE).unwrap();
        for _ in 0..3 {
            encoder.write_lzw_pre_encoded_frame(&broken).unwrap();
        }
        drop(encoder);
        let error = check(&TestFile::new("broken", &encoded).0).unwrap_err().to_string();
        assert!(error.contains("damaged"), "{error}");
        assert!(check(Path::new(file!())).is_err());
    }

    #[test]
    fn very_large_frames_are_averaged_down() {
        let red = [0, 0, 200, 255];
        let blue = [100, 0, 0, 255];
        let canvas = Canvas {
            pixels: [
                red, blue, red, [0; 4], red, blue, blue, [0; 4], [0; 4], [0; 4], red, red,
            ]
            .into(),
            ..Canvas::new(4, 3).unwrap()
        };
        // What nothing was drawn on makes the square see-through, not darker, and the last row
        // doesn't fill one
        assert_eq!(canvas.shrunk(2), [[50, 0, 100, 255], [50, 0, 100, 127]]);
        assert!(Canvas::new(7680, 4321).is_err());
        assert!(Canvas::new(0, 5).is_err());
    }
}
