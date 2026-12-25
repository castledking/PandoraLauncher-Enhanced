//! H.264 video in MP4 files. Sound is ignored.

use std::{
    borrow::Cow,
    fmt,
    fs::File,
    io::{BufReader, Read, Seek, SeekFrom},
    path::Path,
    time::Duration,
};

use anyhow::{Context as _, bail, ensure};
use image::{RgbaImage, imageops};
use re_mp4::{Mp4, Sample, StsdBoxContent, TrackKind};
use rust_h264::{
    decoder::{ChromaFormat, Frame},
    nal::{SpsInfo, parse_avcc, parse_avcc_config, parse_sps_info},
    threading::ThreadedDecoder,
};

use crate::{VideoFrame, shrink_by, threads};

/// 4K, in the wider of its two shapes. Decoding needs memory for many frames at once.
const MAX_PIXELS: u32 = 4096 * 2304;

/// Plays the video over and over from the frame at `start`, until `emit` returns `false`.
pub fn play(path: &Path, start: usize, emit: &mut dyn FnMut(VideoFrame) -> bool) -> anyhow::Result<()> {
    let video = Video::open(path)?;
    // Carrying on after the last frame means starting over
    let mut start = if start < video.timestamps.len() { start } else { 0 };
    loop {
        let mut emitted = 0;
        let mut stopped = false;
        let result = video.decode(start, |frame| {
            emitted += 1;
            stopped = !emit(frame);
            !stopped
        });
        if stopped {
            return Ok(());
        }
        if start == 0 && emitted == 0 {
            result?;
            bail!("there are no frames in it");
        }
        if start == 0 && emitted == 1 {
            // It's a picture, which is done once it's been shown
            return Ok(());
        }
        // Either it's damaged further in, or it can't be picked up from the middle. The part from
        // the beginning still plays
        if let Err(error) = result {
            log::debug!("Restarting {} early: {error:#}", path.display());
        }
        start = 0;
    }
}

/// What a video is encoded with when it isn't H.264, the only codec that can be decoded.
#[derive(Debug)]
pub struct OtherCodec(pub &'static str);

impl fmt::Display for OtherCodec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "it's {}, not H.264", self.0)
    }
}

impl std::error::Error for OtherCodec {}

struct Video {
    file: File,
    file_size: u64,
    /// In the order they're decoded, which isn't always the order they're shown.
    samples: Vec<Sample>,
    /// When each frame is shown, in order.
    timestamps: Vec<i64>,
    /// The `avcC` box, with what the decoder has to know before the first sample.
    config: Vec<u8>,
    info: SpsInfo,
    rotation: Rotation,
}

impl Video {
    fn open(path: &Path) -> anyhow::Result<Self> {
        let file = File::open(path)?;
        let file_size = file.metadata()?.len();
        let mp4 = Mp4::read(BufReader::new(&file), file_size)?;
        let track = mp4
            .tracks()
            .values()
            .find(|track| track.kind == Some(TrackKind::Video))
            .context("there's no video in it")?;
        let header = track.trak(&mp4);

        let codec = match header.mdia.minf.stbl.stsd.contents {
            StsdBoxContent::Avc1(_) => None,
            StsdBoxContent::Hvc1(_) | StsdBoxContent::Hev1(_) => Some("HEVC (H.265)"),
            StsdBoxContent::Av01(_) => Some("AV1"),
            StsdBoxContent::Vp08(_) => Some("VP8"),
            StsdBoxContent::Vp09(_) => Some("VP9"),
            _ => bail!(
                "it's {}, not H.264",
                track.codec_string(&mp4).unwrap_or_else(|| "an unknown format".into())
            ),
        };
        if let Some(codec) = codec {
            bail!(OtherCodec(codec));
        }
        let config = track.raw_codec_config(&mp4).context("its H.264 configuration is missing")?;
        let info = {
            let config = parse_avcc_config(&config).map_err(anyhow::Error::msg)?;
            let sps = config.sps_nals.first().context("its H.264 configuration is incomplete")?;
            parse_sps_info(sps).map_err(|error| anyhow::anyhow!("{error:?}"))?
        };
        ensure!(info.width > 1 && info.height > 1, "it has no size");
        ensure!(
            info.coded_width.saturating_mul(info.coded_height) <= MAX_PIXELS,
            "{}x{} is too large",
            info.width,
            info.height
        );

        let samples = track.samples.clone();
        ensure!(!samples.is_empty(), "there are no frames in it");
        let mut timestamps: Vec<_> = samples.iter().map(|sample| sample.composition_timestamp).collect();
        timestamps.sort_unstable();
        let matrix = &header.tkhd.matrix;
        let rotation = Rotation::from_matrix(matrix.a, matrix.b, matrix.c, matrix.d);

        Ok(Self {
            file,
            file_size,
            samples,
            timestamps,
            config,
            info,
            rotation,
        })
    }

    /// Decodes from the frame at `start` to the end, or until `emit` returns `false`.
    fn decode(&self, start: usize, mut emit: impl FnMut(VideoFrame) -> bool) -> anyhow::Result<()> {
        let start_time = self.timestamps[start];
        // Decoding can only begin at a key frame, so the frames between it and `start` are dropped
        let key_frame = self
            .samples
            .iter()
            .rposition(|sample| sample.is_sync && sample.composition_timestamp <= start_time)
            .unwrap_or(0);
        let skip = self.samples[key_frame..]
            .iter()
            .filter(|sample| sample.composition_timestamp < start_time)
            .count();

        let mut indices = start..self.timestamps.len();
        let mut skipped = 0;
        // Whether to go on decoding
        let mut take = |frames: Vec<Frame>| {
            frames.into_iter().all(|frame| {
                if skipped < skip {
                    skipped += 1;
                    return true;
                }
                indices.next().is_some_and(|index| {
                    emit(VideoFrame {
                        image: self.rotation.apply(to_bgra(&frame, &self.info)),
                        duration: self.duration(index),
                        resume_at: Some(index + 1),
                        is_shrunk: shrink_by(frame.width as usize, frame.height as usize) > 1,
                    })
                })
            })
        };

        // How many frames can be shown out of order. Most files say, and the fewer it is, the less
        // has to be decoded and kept before the first one can be shown
        let reordered = self.info.max_reorder_frames.unwrap_or(16) as usize;
        let mut decoder = ThreadedDecoder::with_max_depth(threads(), reordered);

        let config = parse_avcc_config(&self.config).map_err(anyhow::Error::msg)?;
        for nal in config.sps_nals.iter().chain(&config.pps_nals) {
            decoder.decode_nal(nal).map_err(|error| anyhow::anyhow!("{error:?}"))?;
        }

        let mut file = &self.file;
        let mut data = Vec::new();
        for sample in &self.samples[key_frame..] {
            ensure!(
                sample.offset.checked_add(sample.size).is_some_and(|end| end <= self.file_size),
                "it ends too early"
            );
            data.resize(sample.size as usize, 0);
            file.seek(SeekFrom::Start(sample.offset))?;
            file.read_exact(&mut data)?;

            for nal in parse_avcc(&data, config.length_size) {
                let frames = decoder.decode_nal(&nal).map_err(|error| anyhow::anyhow!("{error:?}"))?;
                if !take(frames) {
                    return Ok(());
                }
            }
        }
        take(decoder.flush());
        Ok(())
    }

    fn duration(&self, index: usize) -> Duration {
        let units = match self.timestamps.get(index + 1) {
            Some(next) => next - self.timestamps[index],
            // Nothing comes after the last one, so it lasts as long as its sample says
            None => self.samples.last().map_or(0, |sample| sample.duration as i64),
        };
        let timescale = self.samples[0].timescale.max(1);
        Duration::try_from_secs_f64(units as f64 / timescale as f64)
            .unwrap_or_default()
            .clamp(Duration::from_millis(1), Duration::from_secs(60))
    }
}

/// Which way up the video goes. Phones record sideways and leave turning it to the player.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Rotation {
    None,
    Clockwise90,
    Clockwise180,
    Clockwise270,
}

impl Rotation {
    fn from_matrix(a: i32, b: i32, c: i32, d: i32) -> Self {
        match (a.signum(), b.signum(), c.signum(), d.signum()) {
            (0, 1, -1, 0) => Self::Clockwise90,
            (-1, 0, 0, -1) => Self::Clockwise180,
            (0, -1, 1, 0) => Self::Clockwise270,
            _ => Self::None,
        }
    }

    fn apply(self, image: RgbaImage) -> RgbaImage {
        match self {
            Self::None => image,
            Self::Clockwise90 => imageops::rotate90(&image),
            Self::Clockwise180 => imageops::rotate180(&image),
            Self::Clockwise270 => imageops::rotate270(&image),
        }
    }
}

/// How far each colour channel is from the luma, as fixed point numbers with 16 fractional bits.
struct Coefficients {
    luma: i32,
    luma_offset: i32,
    red_v: i32,
    green_u: i32,
    green_v: i32,
    blue_u: i32,
}

impl Coefficients {
    fn new(info: &SpsInfo) -> Self {
        let (red, blue) = match info.matrix {
            1 => (0.2126, 0.0722),
            5 | 6 => (0.299, 0.114),
            9 | 10 => (0.2627, 0.0593),
            // It doesn't say. HD video is nearly always BT.709, and anything smaller BT.601
            _ if info.width >= 1280 || info.height > 576 => (0.2126, 0.0722),
            _ => (0.299, 0.114),
        };
        let green = 1.0 - red - blue;
        let (luma_offset, luma_scale, chroma_scale) = if info.full_range {
            (0, 1.0, 1.0)
        } else {
            (16, 255.0 / 219.0, 255.0 / 224.0)
        };
        let fixed = |value: f64| (value * 65536.0).round() as i32;
        Self {
            luma: fixed(luma_scale),
            luma_offset,
            red_v: fixed(2.0 * (1.0 - red) * chroma_scale),
            green_u: fixed(-2.0 * blue * (1.0 - blue) / green * chroma_scale),
            green_v: fixed(-2.0 * red * (1.0 - red) / green * chroma_scale),
            blue_u: fixed(2.0 * (1.0 - blue) * chroma_scale),
        }
    }

    #[inline(always)]
    fn bgra(&self, y: u8, u: u8, v: u8) -> [u8; 4] {
        let y = (i32::from(y) - self.luma_offset) * self.luma + 0x8000;
        let u = i32::from(u) - 128;
        let v = i32::from(v) - 128;
        let channel = |value: i32| (value >> 16).clamp(0, 255) as u8;
        [
            channel(y + u * self.blue_u),
            channel(y + u * self.green_u + v * self.green_v),
            channel(y + v * self.red_v),
            255,
        ]
    }
}

/// The frame as BGRA pixels, shrunk by a whole number if it's very large.
fn to_bgra(frame: &Frame, info: &SpsInfo) -> RgbaImage {
    let (y_width, y_height) = (frame.width as usize, frame.height as usize);
    let shrink = shrink_by(y_width, y_height);
    let (width, height) = ((y_width / shrink).max(1), (y_height / shrink).max(1));

    let y_plane = shrink_plane(to_8_bit(&frame.y, frame.bit_depth), y_width, width, height, shrink);
    let u_plane = to_8_bit(&frame.u, frame.bit_depth);
    let v_plane = to_8_bit(&frame.v, frame.bit_depth);
    let chroma_width = frame.chroma_width() as usize;
    let chroma_height = frame.chroma_height() as usize;
    let rows_per_chroma_row = if frame.chroma_format == ChromaFormat::Yuv420 {
        2
    } else {
        1
    };

    let coefficients = Coefficients::new(info);
    let mut pixels = vec![0; width * height * 4];
    let rows = pixels.chunks_exact_mut(width * 4).zip(y_plane.chunks_exact(width));
    for (row, (pixels, luma)) in rows.enumerate() {
        let chroma_row = (row * shrink / rows_per_chroma_row).min(chroma_height - 1) * chroma_width;
        let u_row = &u_plane[chroma_row..][..chroma_width];
        let v_row = &v_plane[chroma_row..][..chroma_width];
        if shrink == 1 {
            // Two pixels for each chroma sample, which is much quicker than looking every one up
            let pairs = pixels.chunks_mut(8).zip(luma.chunks(2)).zip(u_row.iter().zip(v_row));
            for ((pixels, luma), (u, v)) in pairs {
                for (pixel, y) in pixels.chunks_exact_mut(4).zip(luma) {
                    pixel.copy_from_slice(&coefficients.bgra(*y, *u, *v));
                }
            }
        } else {
            for (column, (pixel, y)) in pixels.chunks_exact_mut(4).zip(luma).enumerate() {
                let chroma = (column * shrink / 2).min(chroma_width - 1);
                pixel.copy_from_slice(&coefficients.bgra(*y, u_row[chroma], v_row[chroma]));
            }
        }
    }
    RgbaImage::from_raw(width as u32, height as u32, pixels).expect("the buffer is exactly as large as the image")
}

/// Drops the extra bits of 10-bit samples, which are stored as two bytes each.
fn to_8_bit(plane: &[u8], bit_depth: u8) -> Cow<'_, [u8]> {
    if bit_depth <= 8 {
        return Cow::Borrowed(plane);
    }
    let samples = plane.chunks_exact(2);
    Cow::Owned(
        samples
            .map(|sample| (u16::from_le_bytes([sample[0], sample[1]]) >> (bit_depth - 8)) as u8)
            .collect(),
    )
}

/// Averages each square of `shrink` by `shrink` samples into one.
fn shrink_plane(plane: Cow<'_, [u8]>, stride: usize, width: usize, height: usize, shrink: usize) -> Cow<'_, [u8]> {
    if shrink == 1 {
        return plane;
    }
    let mut shrunk = Vec::with_capacity(width * height);
    let mut sums = vec![0u32; width];
    for row in 0..height {
        sums.fill(0);
        for source_row in plane[row * shrink * stride..].chunks_exact(stride).take(shrink) {
            for (sum, samples) in sums.iter_mut().zip(source_row.chunks_exact(shrink)) {
                *sum += samples.iter().map(|sample| u32::from(*sample)).sum::<u32>();
            }
        }
        shrunk.extend(sums.iter().map(|sum| (sum / (shrink * shrink) as u32) as u8));
    }
    Cow::Owned(shrunk)
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::{Coefficients, OtherCodec, Rotation, Video, shrink_plane};
    use crate::{VideoFrame, check, play};

    fn clip(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("test_data").join(name)
    }

    /// The green of a frame's first pixel. Each of the 12 frames in `steps.mp4` is a step brighter.
    fn brightness(frame: &VideoFrame) -> i32 {
        i32::from(frame.image.as_raw()[1])
    }

    fn expected_brightness(index: usize) -> i32 {
        ((40 + 15 * index as i32 - 16) * 255 + 109) / 219
    }

    #[test]
    fn frames_come_in_the_order_they_are_shown_and_start_over() {
        let frames = play(clip("steps.mp4").into(), 0);
        for index in (0..12).chain(0..12).chain(0..1) {
            let frame = frames.recv().unwrap();
            assert_eq!(frame.resume_at, Some(index + 1));
            assert_eq!(frame.duration.as_millis(), 100);
            let difference = brightness(&frame) - expected_brightness(index);
            assert!(difference.abs() <= 2, "frame {index} is off by {difference}");
        }
    }

    #[test]
    fn playing_picks_up_from_any_frame() {
        // Frames 0 and 6 are key frames, and the others can only be reached through them
        for start in 0..12 {
            let frame = play(clip("steps.mp4").into(), start).recv().unwrap();
            assert_eq!(frame.resume_at, Some(start + 1));
            assert!((brightness(&frame) - expected_brightness(start)).abs() <= 2);
        }
        // After the last one comes the first
        assert_eq!(play(clip("steps.mp4").into(), 12).recv().unwrap().resume_at, Some(1));
    }

    #[test]
    fn colours_survive() {
        let frame = play(clip("steps.mp4").into(), 0).recv().unwrap();
        let bytes = frame.image.as_raw();
        assert_eq!(bytes.len(), 64 * 48 * 4);
        // Grey is only grey if no channel is off
        for pixel in bytes.chunks_exact(4) {
            assert!(pixel[0].abs_diff(pixel[1]) <= 2 && pixel[1].abs_diff(pixel[2]) <= 2);
            assert_eq!(pixel[3], 255);
        }

        let info = Video::open(&clip("steps.mp4")).unwrap().info;
        // Pure red and blue, in BT.601 with limited range
        assert_eq!(Coefficients::new(&info).bgra(81, 90, 240), [0, 0, 254, 255]);
        assert_eq!(Coefficients::new(&info).bgra(41, 240, 110), [255, 0, 0, 255]);
    }

    #[test]
    fn large_frames_are_averaged_down() {
        let plane = [1, 3, 10, 20, 9, 5, 7, 30, 20, 0, 6, 8, 40, 0, 9, 50];
        // The last column doesn't fill a square, so it's left out
        assert_eq!(*shrink_plane(plane[..].into(), 5, 2, 1, 2), [4, 20]);
        assert_eq!(*shrink_plane(plane[..].into(), 4, 2, 2, 2), [4, 16, 15, 18]);
    }

    #[test]
    fn unplayable_files_are_turned_away() {
        assert!(!check(&clip("steps.mp4")).unwrap().is_shrunk);
        let error = check(&clip("hevc.mp4")).err().unwrap();
        assert_eq!(error.downcast_ref::<OtherCodec>().unwrap().0, "HEVC (H.265)");
        assert_eq!(error.to_string(), "it's HEVC (H.265), not H.264");
        assert!(check(&clip("missing.mp4")).is_err());
        assert!(check(Path::new(file!())).is_err());

        // Nothing arrives, and the thread is gone
        assert!(play(clip("hevc.mp4").into(), 0).recv().is_err());
    }

    #[test]
    fn damaged_files_never_hang_or_crash() {
        let whole = std::fs::read(clip("steps.mp4")).unwrap();
        let folder = std::env::temp_dir().join(format!("pandora-video-test-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        for position in (0..whole.len()).step_by(7) {
            let mut damaged = whole.clone();
            damaged[position] ^= 0xff;
            let path = folder.join("damaged.mp4");
            std::fs::write(&path, &damaged).unwrap();
            _ = check(&path);
            std::fs::write(&path, &whole[..position]).unwrap();
            _ = check(&path);
        }
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn sideways_recordings_are_turned() {
        const ONE: i32 = 1 << 16;
        assert_eq!(Rotation::from_matrix(ONE, 0, 0, ONE), Rotation::None);
        assert_eq!(Rotation::from_matrix(0, ONE, -ONE, 0), Rotation::Clockwise90);
        assert_eq!(Rotation::from_matrix(-ONE, 0, 0, -ONE), Rotation::Clockwise180);
        assert_eq!(Rotation::from_matrix(0, -ONE, ONE, 0), Rotation::Clockwise270);
    }
}
