//! Plays MP4 videos and GIFs for backgrounds, decoding each frame shortly before it's shown.

mod frost;
mod gif;
mod mp4;

pub use frost::{FROSTED_MARGIN, frosted};

use std::{
    fs::File,
    io::Read,
    path::Path,
    sync::{Arc, mpsc},
    time::Duration,
};

use anyhow::bail;
use image::RgbaImage;

pub use mp4::OtherCodec;

/// Videos with more pixels than an ultrawide screen are drawn from smaller frames, which are
/// quicker to convert and to hand to the GPU.
const MAX_DRAWN_PIXELS: usize = 3440 * 1440;
/// How many frames wait ready to be shown, to ride out the ones that take longer to decode.
const READY_FRAMES: usize = 3;

pub struct VideoFrame {
    /// Its pixels are in BGRA order, the one gpui draws.
    pub image: RgbaImage,
    pub duration: Duration,
    /// Where `play` has to start to carry on after this frame. A GIF can only be played from the
    /// beginning, as every frame of it is drawn over the ones before.
    pub resume_at: Option<usize>,
    /// Whether it was too large to be drawn as it is.
    pub is_shrunk: bool,
}

/// A video that can be played.
#[derive(Debug)]
pub struct Playable {
    /// Whether its frames are drawn smaller than they are. Decoding them takes as long as ever, so a
    /// smaller video would look the same and play more smoothly.
    pub is_shrunk: bool,
}

/// Whether the video can be played, found out by decoding its first frame. If all that's wrong with
/// it is how it's encoded, the error is an `OtherCodec`.
pub fn check(path: &Path) -> anyhow::Result<Playable> {
    let check = || {
        let mut is_shrunk = false;
        decode(path, 0, &mut |frame| {
            is_shrunk = frame.is_shrunk;
            false
        })?;
        Ok(Playable { is_shrunk })
    };
    // A broken file shouldn't be able to take down the thread it's checked on
    std::panic::catch_unwind(check).unwrap_or_else(|_| bail!("reading it failed"))
}

/// Plays the video over and over from the frame at `start`, on its own thread. Decoding stays just
/// ahead of what has been received, and ends once the receiver is dropped. If there's only a single
/// frame, nothing comes after it.
pub fn play(path: Arc<Path>, start: usize) -> mpsc::Receiver<VideoFrame> {
    let (sender, receiver) = mpsc::sync_channel(READY_FRAMES);
    let spawned = std::thread::Builder::new().name("background-video".into()).spawn(move || {
        if let Err(error) = decode(&path, start, &mut |frame| sender.send(frame).is_ok()) {
            log::warn!("Couldn't play {}: {error:#}", path.display());
        }
    });
    if let Err(error) = spawned {
        log::warn!("Couldn't start a thread to play a video on: {error}");
    }
    receiver
}

/// Passes on one frame after the other until `emit` returns `false`.
fn decode(path: &Path, start: usize, emit: &mut dyn FnMut(VideoFrame) -> bool) -> anyhow::Result<()> {
    // Going by what's in it, as plenty of files that are called GIFs are something else
    let mut signature = Vec::new();
    File::open(path)?.take(4).read_to_end(&mut signature)?;
    if signature == b"GIF8" {
        gif::play(path, emit)
    } else {
        mp4::play(path, start, emit)
    }
}

/// How many threads to decode on. The rest of the launcher, and the computer, needs some too.
fn threads() -> usize {
    std::thread::available_parallelism().map_or(1, |threads| threads.get() / 2).clamp(1, 6)
}

/// The whole number to divide both sides of a frame by before it's drawn.
fn shrink_by(width: usize, height: usize) -> usize {
    (1..).find(|by| (width / by) * (height / by) <= MAX_DRAWN_PIXELS).unwrap_or(1)
}

#[cfg(test)]
mod tests {
    use super::shrink_by;

    #[test]
    fn only_very_large_frames_are_shrunk() {
        assert_eq!(shrink_by(1, 1), 1);
        assert_eq!(shrink_by(1920, 1080), 1);
        assert_eq!(shrink_by(3440, 1440), 1);
        assert_eq!(shrink_by(3840, 2160), 2);
        assert_eq!(shrink_by(2160, 3840), 2);
        assert_eq!(shrink_by(7680, 4320), 3);
    }
}
