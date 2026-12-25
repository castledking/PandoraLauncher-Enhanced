use std::{
    path::Path,
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};

use gpui::{prelude::*, *};

use video::VideoFrame;

use crate::backgrounds;

/// How long a video can stay still before its decoder is shut down. It holds on to a lot of memory,
/// which is better left to the game the launcher is waiting behind. A GIF's needs less, and has to
/// be kept, since it could only start from the beginning.
const SHUT_DOWN_AFTER: Duration = Duration::from_secs(10);
/// How soon to look again for a frame that hasn't been decoded yet.
const RETRY_AFTER: Duration = Duration::from_millis(8);
/// How far behind a video may fall and still skip frames to catch up. Any further and it has been
/// paused or hidden rather than slow, so it carries on from where it was.
const MAX_LAG: Duration = Duration::from_millis(250);

/// The places that can have an image or a video as their background.
#[derive(Clone, Copy)]
pub enum BackgroundSlot {
    Launcher,
    Quickplay,
}

/// The videos and GIFs being played, one for each slot. Kept here rather than in the views that draw them so
/// that a video carries on when its page is left and returned to.
#[derive(Default)]
struct BackgroundVideos([Option<Entity<BackgroundVideo>>; 2]);

impl Global for BackgroundVideos {}

/// The image or video at `path`, covering all of its parent. Call it on every render, without a
/// path too, so that a video no longer wanted is let go of.
pub fn background_media(slot: BackgroundSlot, path: Option<&Path>, cx: &mut App) -> Option<AnyElement> {
    let playing = cx.default_global::<BackgroundVideos>().0[slot as usize].clone();

    let Some(path) = path.filter(|path| backgrounds::is_animation(path)) else {
        if playing.is_some() {
            cx.global_mut::<BackgroundVideos>().0[slot as usize] = None;
        }
        return path.map(|path| image(path).into_any_element());
    };

    let video = playing.filter(|video| *video.read(cx).path == *path).unwrap_or_else(|| {
        let video = BackgroundVideo::new(path.into(), cx);
        cx.global_mut::<BackgroundVideos>().0[slot as usize] = Some(video.clone());
        video
    });
    Some(video.into_any_element())
}

/// The launcher's own background, once more in another place. A video shows the very frame that's
/// behind the rest of the window, which has already been drawn by the time a page is.
pub fn launcher_background_again(path: &Path, cx: &App) -> AnyElement {
    let video = cx
        .try_global::<BackgroundVideos>()
        .and_then(|videos| videos.0[BackgroundSlot::Launcher as usize].as_ref())
        .filter(|_| backgrounds::is_animation(path));
    match video {
        Some(video) => video.read(cx).picture().into_any_element(),
        None => image(path).into_any_element(),
    }
}

/// The picture that's up as the launcher's background right now, unless it hasn't loaded yet. For an
/// image gpui animates by itself, that's the first of its frames.
pub fn launcher_picture(path: &Path, window: &mut Window, cx: &mut App) -> Option<Arc<RenderImage>> {
    if backgrounds::is_animation(path) {
        let video = cx.try_global::<BackgroundVideos>()?.0[BackgroundSlot::Launcher as usize]
            .as_ref()?
            .read(cx);
        if let Some(shown) = &video.shown {
            return Some(shown.image.clone());
        }
        if !video.shows_image() {
            return None;
        }
    }
    window.get_asset::<ImgResourceLoader>(&Resource::Path(path.into()), cx)?.ok()
}

/// An image that gpui loads. It can be an animated WebP, and the id is what lets gpui step through
/// the frames; without one it keeps (and repaints) frame zero only.
fn image(path: &Path) -> Stateful<Img> {
    cover(img(path)).id("background-image")
}

fn cover(image: Img) -> Img {
    image.absolute().size_full().object_fit(ObjectFit::Cover)
}

struct ShownFrame {
    image: Arc<RenderImage>,
    /// Where to start playing again if the decoder is shut down, unless it has to be kept.
    resume_at: Option<usize>,
}

struct BackgroundVideo {
    path: Arc<Path>,
    /// Where decoded frames arrive, unless the decoder isn't running.
    frames: Option<mpsc::Receiver<VideoFrame>>,
    shown: Option<ShownFrame>,
    /// When the shown frame has been up for long enough. `None` while paused.
    next_frame_at: Option<Instant>,
    /// Set once no more frames will come, because there's only one or it isn't playable. Then it
    /// isn't tried over and over.
    ended: bool,
    timer: Option<Task<()>>,
    /// Whether `timer` is only waiting to shut the decoder down.
    shutting_down: bool,
}

impl BackgroundVideo {
    fn new(path: Arc<Path>, cx: &mut App) -> Entity<Self> {
        let entity = cx.new(|_| Self {
            path,
            frames: None,
            shown: None,
            next_frame_at: None,
            ended: false,
            timer: None,
            shutting_down: false,
        });
        cx.observe_release(&entity, |video, cx| {
            if let Some(shown) = video.shown.take() {
                cx.drop_image(shown.image, None);
            }
        })
        .detach();
        entity
    }

    fn picture(&self) -> Div {
        div().absolute().top_0().left_0().size_full().map(|this| match &self.shown {
            Some(shown) => this.child(cover(img(shown.image.clone()))),
            None if self.shows_image() => this.child(image(&self.path)),
            None => this,
        })
    }

    /// Whether it's left to gpui, as plenty of files that are called GIFs are another kind of image.
    fn shows_image(&self) -> bool {
        self.shown.is_none() && self.ended && !backgrounds::is_video(&self.path)
    }

    /// Moves on to the frame that should be up at `now`, if it's time and it has been decoded.
    fn advance(&mut self, now: Instant, window: &mut Window, cx: &mut App) {
        let mut due = match self.next_frame_at {
            Some(due) if now < due => return,
            Some(due) if now - due <= MAX_LAG => due,
            _ => now,
        };

        let start = self.shown.as_ref().and_then(|shown| shown.resume_at).unwrap_or(0);
        let path = &self.path;
        let frames = self.frames.get_or_insert_with(|| video::play(path.clone(), start));

        let mut next = None;
        while due <= now {
            match frames.try_recv() {
                Ok(frame) => {
                    due += frame.duration;
                    next = Some(frame);
                },
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.ended = true;
                    break;
                },
            }
        }

        if let Some(next) = next {
            self.next_frame_at = Some(due);
            let shown = ShownFrame {
                image: Arc::new(RenderImage::new([image::Frame::new(next.image)])),
                resume_at: next.resume_at,
            };
            if let Some(previous) = self.shown.replace(shown) {
                cx.drop_image(previous.image, Some(window));
            }
        }
    }

    /// Draws again when the next frame is due. If that never comes, because the page was left or
    /// the window was hidden, the decoder is shut down.
    fn schedule(&mut self, redraw_after: Option<Duration>, cx: &mut Context<Self>) {
        let shutting_down = redraw_after.is_none();
        // The rest of the window can be drawn while the video is paused, which mustn't put this off
        if shutting_down && self.shutting_down {
            return;
        }
        self.shutting_down = shutting_down;
        self.timer = Some(cx.spawn(async move |this, cx| {
            if let Some(redraw_after) = redraw_after {
                cx.background_executor().timer(redraw_after).await;
                _ = this.update(cx, |_, cx| cx.notify());
            }
            cx.background_executor().timer(SHUT_DOWN_AFTER).await;
            _ = this.update(cx, |this, _| {
                if this.ended || this.shown.as_ref().is_none_or(|shown| shown.resume_at.is_some()) {
                    this.frames = None;
                }
            });
        }));
    }
}

impl Render for BackgroundVideo {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Still while the launcher isn't the focused window, like the other backgrounds
        let playing = window.is_window_active() && !cx.reduce_motion();
        let now = Instant::now();

        // Paused or not, there has to be a picture
        if !self.ended && (playing || self.shown.is_none()) {
            self.advance(now, window, cx);
        }
        let redraw_after = if self.ended || (!playing && self.shown.is_some()) {
            self.next_frame_at = None;
            None
        } else {
            let due = self.next_frame_at.and_then(|due| due.checked_duration_since(now));
            Some(due.unwrap_or(RETRY_AFTER))
        };
        self.schedule(redraw_after, cx);

        self.picture()
    }
}
