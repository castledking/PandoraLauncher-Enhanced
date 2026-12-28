use std::{path::Path, sync::Arc};

use gpui::{prelude::*, *};
use gpui_component::ActiveTheme;
use image::Frame;

use crate::{component::background_media::launcher_picture, interface_config::InterfaceConfig};

/// How much of the launcher's background shows through glass, next to how much does without it.
const SEEN_THROUGH: f32 = 0.7;
/// The most that ever does, which keeps text readable over a bright background at full opacity.
const MOST_SEEN_THROUGH: f32 = 0.2;
/// The same for glass that has been made as clear as it can be.
const CLEAREST: f32 = 0.85;

/// What glass needs to know about the launcher's background.
#[derive(Default)]
struct Behind {
    /// The window the background is in, and where in there.
    window: Option<WindowId>,
    bounds: Bounds<Pixels>,
    /// Where something else goes in the place of the background, if it can be left out there.
    replaced: Option<Vec<Bounds<Pixels>>>,
    /// The last picture that was frosted, by its ID, with what became of it.
    frosted: Option<(ImageId, Arc<RenderImage>)>,
}

impl Global for Behind {}

impl Behind {
    fn is_in(window: &Window, cx: &mut App) -> bool {
        cx.default_global::<Self>().window == Some(window.window_handle().window_id())
    }
}

/// What a window looks like to the system.
#[derive(PartialEq)]
pub struct WindowLook {
    background: WindowBackgroundAppearance,
    opacity: f32,
}

impl Default for WindowLook {
    /// The way every window starts out.
    fn default() -> Self {
        Self {
            background: WindowBackgroundAppearance::Opaque,
            opacity: 1.0,
        }
    }
}

impl WindowLook {
    /// Has `window` be as see-through as the settings say.
    pub fn follow_settings(&mut self, window: &Window, cx: &App) {
        let config = InterfaceConfig::get(cx);
        let opacity = config.window_opacity();
        let look = Self {
            background: match config.background_solidity() < 1.0 {
                true if config.blur_behind_launcher => WindowBackgroundAppearance::Blurred,
                false if opacity == 1.0 => WindowBackgroundAppearance::Opaque,
                _ => WindowBackgroundAppearance::Transparent,
            },
            opacity,
        };
        if look.background != self.background {
            window.set_background_appearance(look.background);
        }
        if look.opacity != self.opacity {
            window.set_opacity(look.opacity);
        }
        *self = look;
    }
}

/// The launcher's background with the theme's color over it, behind everything in the window.
/// `media` is what's drawn of the picture at `path`.
pub fn launcher_background(
    path: Option<&Path>,
    media: Option<AnyElement>,
    window: &mut Window,
    cx: &mut App,
) -> impl IntoElement {
    let config = InterfaceConfig::get(cx);
    let solidity = config.background_solidity();
    let shown = if media.is_some() {
        config.background_opacity as f32 / 100.0
    } else {
        0.0
    };
    let (picture, tint) = layers(shown, solidity);
    let tint = cx.theme().background.opacity(tint);

    let layer = || div().absolute().top_0().left_0().size_full();

    // Only what's see-through can have something in its place, and only gpui knows which frame of
    // an animated image is up
    let path = path.filter(|_| media.is_some()).map(Arc::<Path>::from);
    let animated = path
        .as_ref()
        .is_some_and(|path| launcher_picture(path, window, cx).is_some_and(|picture| picture.frame_count() > 1));
    let whole = solidity == 1.0 || animated;
    let remember = move |bounds, window: &mut Window, cx: &mut App| {
        let behind = cx.default_global::<Behind>();
        behind.window = Some(window.window_handle().window_id());
        behind.bounds = bounds;
        // Whatever is in the place of it comes after this, and all of that before anything is drawn
        behind.replaced = (!whole).then(Vec::new);
    };
    let remember = everywhere(canvas(remember, |_, _, _, _| {}));
    if whole {
        return layer()
            .child(remember)
            .children(media.map(|media| layer().opacity(picture).child(media)))
            .child(layer().bg(tint));
    }

    let draw_picture = path.map(|path| {
        everywhere(canvas(
            |_, _, _| {},
            move |bounds, _, window, cx| {
                if let Some(picture) = launcher_picture(&path, window, cx) {
                    let place = ObjectFit::Cover.get_bounds(bounds, picture.size(0));
                    for bounds in visible_background(bounds, cx) {
                        window.with_content_mask(Some(ContentMask { bounds }), |window| {
                            _ = window.paint_image(place, place, Corners::default(), picture.clone(), 0, false);
                        });
                    }
                }
            },
        ))
    });
    let draw_tint = everywhere(canvas(
        |_, _, _| {},
        move |bounds, _, window, cx| {
            for part in visible_background(bounds, cx) {
                window.with_content_mask(Some(ContentMask { bounds: part }), |window| {
                    window.paint_quad(fill(bounds, tint));
                });
            }
        },
    ));
    layer()
        // A video only goes on when it's rendered
        .children(media.map(|media| layer().invisible().child(media)))
        .child(remember)
        .child(layer().opacity(picture).children(draw_picture))
        .child(draw_tint)
}

fn everywhere<T: 'static>(canvas: Canvas<T>) -> Canvas<T> {
    canvas.absolute().top_0().left_0().size_full()
}

/// The parts of the background that nothing is in the place of.
fn visible_background(bounds: Bounds<Pixels>, cx: &mut App) -> Vec<Bounds<Pixels>> {
    let replaced = &cx.default_global::<Behind>().replaced;
    replaced.iter().flatten().fold(vec![bounds], |parts, hole| {
        parts.into_iter().flat_map(|part| without(part, *hole)).collect()
    })
}

/// What's left of `bounds` around `hole`.
fn without(bounds: Bounds<Pixels>, hole: Bounds<Pixels>) -> impl Iterator<Item = Bounds<Pixels>> {
    let hole = if hole.intersects(&bounds) {
        hole.intersect(&bounds)
    } else {
        Bounds::new(bounds.origin, Size::default())
    };
    let rows = Bounds::from_corners;
    [
        rows(bounds.origin, point(bounds.right(), hole.top())),
        rows(point(bounds.left(), hole.top()), hole.bottom_left()),
        rows(hole.top_right(), point(bounds.right(), hole.bottom())),
        rows(point(bounds.left(), hole.bottom()), bounds.bottom_right()),
    ]
    .into_iter()
    .filter(|part| part.size.width > Pixels::ZERO && part.size.height > Pixels::ZERO)
}

/// Goes below something that has a background of its own, all over its parent. Were the launcher's
/// still there too, little of the desktop would be left to see through the two of them.
pub fn instead_of_background() -> impl IntoElement {
    everywhere(canvas(replace_background, |_, _, _, _| {}))
}

fn replace_background(bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
    if Behind::is_in(window, cx)
        && let Some(replaced) = &mut cx.default_global::<Behind>().replaced
    {
        replaced.push(window.content_mask().bounds.intersect(&bounds));
    }
}

/// How opaque a picture, and a color on top of it, have to be for `shown` of the picture to be seen
/// next to that color, and for the two of them to cover `solidity` of what's behind.
pub fn layers(shown: f32, solidity: f32) -> (f32, f32) {
    let color = solidity * (1.0 - shown);
    let picture = if solidity == 1.0 {
        1.0
    } else {
        solidity * shown / (1.0 - color)
    };
    (picture, color)
}

/// How much of a picture that has an opacity of `opacity` is seen through glass, which can have a
/// transparency from 0 to 1.
fn seen_through(opacity: f32, transparency: f32) -> f32 {
    let usual = (opacity * SEEN_THROUGH).min(MOST_SEEN_THROUGH);
    if transparency <= 0.5 {
        usual * transparency * 2.0
    } else {
        usual + (opacity.min(CLEAREST) - usual) * (transparency * 2.0 - 1.0)
    }
}

/// Whether there's anything to see through glass in the launcher's window.
pub fn has_background(cx: &App) -> bool {
    InterfaceConfig::get(cx).background_image.is_some()
}

/// Glass of a color that covers all of its parent, which has to be `relative`. It belongs before the
/// parent's other children, so it's drawn below them. There's only glass in the launcher's window.
pub fn glass(tint: Hsla) -> impl IntoElement {
    Glass {
        tint,
        radius: Pixels::ZERO,
        edge: Pixels::ZERO,
    }
}

/// Glass that doesn't reach the edges of what it's on, and so has round corners and edges of its own.
pub fn glass_pane(cx: &App) -> impl IntoElement {
    Glass {
        tint: cx.theme().background,
        radius: cx.theme().radius_lg,
        edge: px(1.0),
    }
}

/// Glass within the edges of a card.
pub fn glass_card(cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    Glass {
        tint: theme.background.blend(theme.group_box.opacity(0.4)),
        radius: (theme.radius_lg - px(1.0)).max(Pixels::ZERO),
        edge: Pixels::ZERO,
    }
}

#[derive(IntoElement)]
struct Glass {
    tint: Hsla,
    radius: Pixels,
    edge: Pixels,
}

impl RenderOnce for Glass {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self { tint, radius, edge } = self;
        let config = InterfaceConfig::get(cx);
        let solidity = config.background_solidity();
        let path = config.background_image.as_deref().map(|path| Arc::<Path>::from(Path::new(path)));
        let shown = if path.is_some() {
            seen_through(config.background_opacity as f32 / 100.0, config.panel_transparency())
        } else {
            0.0
        };
        let (picture, color) = layers(shown, solidity);
        let tint = tint.opacity(color);

        let frosted = config.frosted_panels;

        let picture_path = path.clone();
        let draw_picture = canvas(replace_background, move |bounds, _, window, cx| {
            if let Some(path) = picture_path
                && Behind::is_in(window, cx)
                // There's no need for it where the background itself is still there
                && (frosted || cx.default_global::<Behind>().replaced.is_some())
            {
                paint_picture(&path, frosted, bounds, radius, window, cx);
            }
        });
        let draw_color = canvas(
            |_, _, _| {},
            move |bounds, _, window, cx| {
                if Behind::is_in(window, cx) {
                    let edge_color = cx.theme().foreground.opacity(0.1);
                    let radius = radius_within(radius, bounds);
                    if radius > Pixels::ZERO && cx.default_global::<Behind>().replaced.is_some() {
                        paint_around_corners(path.as_deref(), bounds, radius, window, cx);
                    }
                    window.paint_quad(quad(bounds, radius, tint, edge, edge_color, BorderStyle::Solid));
                }
            },
        );
        let picture = div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .opacity(picture)
            .child(everywhere(draw_picture));
        div().absolute().top_0().left_0().size_full().child(picture).child(everywhere(draw_color))
    }
}

/// Puts back the background that's around the round corners of glass, which was left out with all
/// that's behind it.
fn paint_around_corners(
    path: Option<&Path>,
    bounds: Bounds<Pixels>,
    radius: Pixels,
    window: &mut Window,
    cx: &mut App,
) {
    let picture = path.and_then(|path| launcher_picture(path, window, cx));
    let background = cx.default_global::<Behind>().bounds;
    let config = InterfaceConfig::get(cx);
    let (shown, solidity) = (config.background_opacity as f32 / 100.0, config.background_solidity());
    let theme_color = cx.theme().background;

    // How far the ends of a curve reach for it to be a quarter of a circle
    let reach = radius * (1.0 - 0.5523);
    let (left, right) = (bounds.left(), bounds.right());
    let (top, bottom) = (bounds.top(), bounds.bottom());
    for (corner, across, down) in [
        (point(left, top), 1.0, 1.0),
        (point(right, top), -1.0, 1.0),
        (point(left, bottom), 1.0, -1.0),
        (point(right, bottom), -1.0, -1.0),
    ] {
        // It's far too little of the picture for more than one color
        let color = picture.as_ref().and_then(|picture| {
            let place = ObjectFit::Cover.get_bounds(background, picture.size(0));
            color_at(picture, place, corner)
        });
        let color = match color {
            Some(color) => theme_color.blend(Hsla::from(color).opacity(shown)),
            None => theme_color,
        };
        let at = |x: Pixels, y: Pixels| corner + point(x * across, y * down);
        let mut path = PathBuilder::fill();
        path.move_to(corner);
        path.line_to(at(radius, Pixels::ZERO));
        path.cubic_bezier_to(at(Pixels::ZERO, radius), at(reach, Pixels::ZERO), at(Pixels::ZERO, reach));
        path.close();
        if let Ok(path) = path.build() {
            window.paint_path(path, color.opacity(solidity));
        }
    }
}

fn radius_within(radius: Pixels, bounds: Bounds<Pixels>) -> Pixels {
    radius.min(bounds.size.width / 2.0).min(bounds.size.height / 2.0)
}

/// Draws the part of the launcher's background that's behind `bounds` there.
fn paint_picture(
    path: &Path,
    frosted: bool,
    bounds: Bounds<Pixels>,
    radius: Pixels,
    window: &mut Window,
    cx: &mut App,
) {
    let picture = if frosted {
        frosted_background(path, window, cx)
    } else {
        launcher_picture(path, window, cx).map(|picture| {
            let background = cx.default_global::<Behind>().bounds;
            (ObjectFit::Cover.get_bounds(background, picture.size(0)), picture)
        })
    };
    let Some((place, picture)) = picture else {
        return;
    };

    let radius = radius_within(radius, bounds);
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

#[cfg(test)]
mod tests {
    // Not all of `super`, which has gpui's own `test`
    use gpui::{Bounds, Pixels, point, px};

    use super::{CLEAREST, layers, seen_through, without};

    #[test]
    fn glass_is_as_clear_as_asked_for() {
        // Unless it's changed, it is what it has always been
        for (opacity, seen) in [(0.0, 0.0), (0.2, 0.14), (0.5, 0.2), (1.0, 0.2)] {
            assert!((seen_through(opacity, 0.5) - seen).abs() < 1e-6);
        }
        for opacity in [0.0, 0.2, 0.5, 1.0] {
            assert_eq!(seen_through(opacity, 0.0), 0.0);
            assert_eq!(seen_through(opacity, 1.0), opacity.min(CLEAREST));
            let steps = [0.0, 0.25, 0.5, 0.75, 1.0].map(|transparency| seen_through(opacity, transparency));
            assert!(steps.is_sorted());
        }
    }

    #[test]
    fn a_see_through_window_shows_as_much_of_its_picture() {
        assert_eq!(layers(0.4, 1.0), (1.0, 0.6));
        assert_eq!(layers(0.0, 1.0), (1.0, 1.0));
        for (shown, solidity) in [(0.4, 0.5), (0.0, 0.5), (1.0, 0.3), (0.2, 0.0)] {
            let (picture, color) = layers(shown, solidity);
            let picture_seen = picture * (1.0 - color);
            assert!((picture_seen - solidity * shown).abs() < 1e-6);
            assert!((picture_seen + color - solidity).abs() < 1e-6);
        }
    }

    #[test]
    fn the_background_goes_around_what_replaces_it() {
        let rect = |x: f32, y: f32, width: f32, height: f32| {
            Bounds::new(point(px(x), px(y)), gpui::size(px(width), px(height)))
        };
        let area = |parts: &[Bounds<Pixels>]| -> f32 {
            parts.iter().map(|part| part.size.width.as_f32() * part.size.height.as_f32()).sum()
        };
        let window = rect(0.0, 0.0, 100.0, 50.0);
        let around = |hole| without(window, hole).collect::<Vec<_>>();

        assert_eq!(around(rect(0.0, 0.0, 20.0, 50.0)), [rect(20.0, 0.0, 80.0, 50.0)]);
        assert_eq!(area(&around(rect(10.0, 10.0, 30.0, 20.0))), 5000.0 - 600.0);
        assert_eq!(area(&around(rect(90.0, 40.0, 30.0, 20.0))), 5000.0 - 100.0);
        assert_eq!(area(&around(rect(200.0, 0.0, 10.0, 10.0))), 5000.0);
        assert!(around(window).is_empty());
    }
}
