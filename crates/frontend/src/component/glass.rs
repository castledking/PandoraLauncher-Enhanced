use std::{path::Path, sync::Arc};

use gpui::{prelude::*, *};
use gpui_component::ActiveTheme;
use image::Frame;

use crate::{component::background_media::launcher_picture, interface_config::InterfaceConfig};

/// How much of the launcher's background shows through glass, next to how much does without it.
const SEEN_THROUGH: f32 = 0.7;
/// The most that ever does, which keeps text readable over a bright background at full opacity.
const MOST_SEEN_THROUGH: f32 = 0.2;

/// What glass needs to know about the launcher's background.
#[derive(Default)]
struct Behind {
    /// The window the background is in, and where in there.
    window: Option<WindowId>,
    bounds: Bounds<Pixels>,
    /// The last picture that was frosted, by its ID, with what became of it.
    frosted: Option<(ImageId, Arc<RenderImage>)>,
}

impl Global for Behind {}

/// Goes along with the launcher's background, over the same place, for glass to know where that is.
pub fn behind_glass() -> impl IntoElement {
    let remember = |bounds, window: &mut Window, cx: &mut App| {
        let behind = cx.default_global::<Behind>();
        behind.window = Some(window.window_handle().window_id());
        behind.bounds = bounds;
    };
    canvas(remember, |_, _, _, _| {}).absolute().top_0().left_0().size_full()
}

/// Whether there's anything to see through glass in the launcher's window.
pub fn has_background(cx: &App) -> bool {
    InterfaceConfig::get(cx).background_image.is_some()
}

/// Frosted glass of a color that covers all of its parent, which has to be `relative`. It belongs
/// before the parent's other children, so it's drawn below them. There's none to be seen without a
/// background, or in any other window than the launcher's.
pub fn glass(tint: Hsla) -> impl IntoElement {
    pane(tint, Pixels::ZERO, Pixels::ZERO)
}

/// Glass that doesn't reach the edges of what it's on, and so has round corners and edges of its own.
pub fn glass_pane(cx: &App) -> impl IntoElement {
    pane(cx.theme().background, cx.theme().radius_lg, px(1.0))
}

fn pane(tint: Hsla, radius: Pixels, edge: Pixels) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, cx| paint_glass(bounds, tint, radius, edge, window, cx),
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

fn paint_glass(bounds: Bounds<Pixels>, tint: Hsla, radius: Pixels, edge: Pixels, window: &mut Window, cx: &mut App) {
    let config = InterfaceConfig::get(cx);
    let opacity = config.background_opacity as f32 / 100.0;
    let window_id = window.window_handle().window_id();
    let Some(path) = config.background_image.clone() else {
        return;
    };
    if cx.default_global::<Behind>().window != Some(window_id) {
        return;
    }

    if let Some((place, picture)) = frosted_background(Path::new(&path), window, cx) {
        let radius = radius.min(bounds.size.width / 2.0).min(bounds.size.height / 2.0);
        // Always all of the picture, cut off by the mask. Drawing only a part of it would have that
        // rounded to whole pixels of the picture, which are large, and so jump about while scrolling.
        for bounds in without_corners(bounds, radius) {
            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                _ = window.paint_image(place, place, Corners::default(), picture.clone(), 0, false);
            });
        }
        // A mask can't be round, but the picture hardly changes over the size of a corner
        for (corner, corner_radii) in round_corners(bounds, radius) {
            if let Some(color) = color_at(&picture, place, corner.center()) {
                window.paint_quad(fill(corner, color).corner_radii(corner_radii));
            }
        }
    }

    window.paint_quad(quad(
        bounds,
        radius,
        tint.opacity(1.0 - (opacity * SEEN_THROUGH).min(MOST_SEEN_THROUGH)),
        edge,
        cx.theme().foreground.opacity(0.1),
        BorderStyle::Solid,
    ));
}

/// The launcher's background as it looks right now, but blurred, and where to draw it.
fn frosted_background(path: &Path, window: &mut Window, cx: &mut App) -> Option<(Bounds<Pixels>, Arc<RenderImage>)> {
    let picture = launcher_picture(path, window, cx)?;
    let size = picture.size(0);

    let behind = cx.default_global::<Behind>();
    let background = behind.bounds;
    let frosted = match &behind.frosted {
        Some((id, frosted)) if *id == picture.id => frosted.clone(),
        _ => {
            let frosted = video::frosted(picture.as_bytes(0)?, size.width.0 as usize, size.height.0 as usize)?;
            let frosted = Arc::new(RenderImage::new([Frame::new(frosted)]));
            if let Some((_, previous)) = behind.frosted.replace((picture.id, frosted.clone())) {
                cx.drop_image(previous, Some(window));
            }
            frosted
        },
    };

    // As large as the picture it was made from, with the margin around that
    let place = ObjectFit::Cover.get_bounds(background, size);
    let margin = |length: Pixels, pixels: DevicePixels| {
        let margin = video::FROSTED_MARGIN as f32;
        length * (margin / (pixels.0 as f32 - 2.0 * margin))
    };
    let pixels = frosted.size(0);
    let (across, down) = (margin(place.size.width, pixels.width), margin(place.size.height, pixels.height));
    let place = Bounds::new(
        place.origin - point(across, down),
        gpui::size(place.size.width + across * 2.0, place.size.height + down * 2.0),
    );
    Some((place, frosted))
}

/// All of `bounds` but for the squares its round corners are in.
fn without_corners(bounds: Bounds<Pixels>, radius: Pixels) -> [Bounds<Pixels>; 3] {
    let (left, right) = (bounds.left(), bounds.right());
    let (top, bottom) = (bounds.top() + radius, bounds.bottom() - radius);
    [
        Bounds::from_corners(point(left, top), point(left + radius, bottom)),
        Bounds::from_corners(point(left + radius, bounds.top()), point(right - radius, bounds.bottom())),
        Bounds::from_corners(point(right - radius, top), point(right, bottom)),
    ]
}

/// The squares left out by `without_corners`, each with the one corner of it that's round. They end
/// just short of the glass, or their smoothed edges would shine through those of the glass.
fn round_corners(bounds: Bounds<Pixels>, radius: Pixels) -> [(Bounds<Pixels>, Corners<Pixels>); 4] {
    let bounds = bounds.inset(px(1.0));
    let radius = (radius - px(1.0)).max(Pixels::ZERO);
    let (left, right) = (bounds.left(), bounds.right() - radius);
    let (top, bottom) = (bounds.top(), bounds.bottom() - radius);
    let square = |x, y| Bounds::new(point(x, y), gpui::size(radius, radius));
    let none = Corners::default();
    [
        (
            square(left, top),
            Corners {
                top_left: radius,
                ..none
            },
        ),
        (
            square(right, top),
            Corners {
                top_right: radius,
                ..none
            },
        ),
        (
            square(left, bottom),
            Corners {
                bottom_left: radius,
                ..none
            },
        ),
        (
            square(right, bottom),
            Corners {
                bottom_right: radius,
                ..none
            },
        ),
    ]
}

/// The color of a picture drawn at `place` where `position` is.
fn color_at(picture: &RenderImage, place: Bounds<Pixels>, position: Point<Pixels>) -> Option<Rgba> {
    let size = picture.size(0).map(|length| length.0 as usize);
    let along = |offset: Pixels, length: Pixels, pixels: usize| {
        ((offset / length * pixels as f32) as usize).min(pixels.saturating_sub(1))
    };
    let x = along(position.x - place.left(), place.size.width, size.width);
    let y = along(position.y - place.top(), place.size.height, size.height);
    let at = (y * size.width + x) * 4;
    let &[b, g, r, a] = picture.as_bytes(0)?.get(at..at + 4)? else {
        return None;
    };
    let [r, g, b, a] = [r, g, b, a].map(|channel| channel as f32 / 255.0);
    Some(Rgba { r, g, b, a })
}
