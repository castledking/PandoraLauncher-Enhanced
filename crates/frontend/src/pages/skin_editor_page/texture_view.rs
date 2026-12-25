//! The skin or cape laid out flat: where its pixels are on screen, and drawing them.

use std::sync::Arc;

use gpui::*;
use image::RgbaImage;
use rustc_hash::FxHashSet;

use crate::{
    skin_editor::{
        color::Rgba,
        layout::{Layout, PixelRect},
        picture::Picture,
    },
    skin_renderer::BodyPartType,
};

/// How many screen pixels a pixel of the drawing can take, going from one zoom step to the next.
const ZOOM_STEPS: [f32; 17] = [
    0.25, 0.5, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 8.0, 10.0, 12.0, 16.0, 20.0, 24.0, 32.0, 40.0, 48.0,
];
/// The least a pixel of an ordinary skin or cape is drawn at.
const SMALLEST: f32 = 2.0;
/// Kept free around the drawing when it's fitted to the view.
const MARGIN: f32 = 12.0;
/// The least a pixel must take for a grid between them to be of use.
const GRID_FROM: f32 = 5.0;

/// The steps for a drawing with `scale` times as many pixels as an ordinary one.
fn zoom_steps(scale: i32) -> impl DoubleEndedIterator<Item = f32> {
    ZOOM_STEPS.into_iter().filter(move |step| *step >= SMALLEST / scale as f32)
}

/// The size all of it fits at.
pub fn fitting_zoom(bounds: Bounds<Pixels>, layout: &Layout) -> f32 {
    let PixelRect { width, height, .. } = layout.used();
    let space = |length: Pixels| length.as_f32() - MARGIN * 2.0;
    let fitting = (space(bounds.size.width) / width as f32).min(space(bounds.size.height) / height as f32);
    if fitting >= SMALLEST {
        return fitting.floor();
    }
    let mut steps = zoom_steps(layout.canvas().scale());
    let smallest = steps.next().unwrap_or(SMALLEST);
    steps.take_while(|step| *step <= fitting).last().unwrap_or(smallest)
}

pub fn next_zoom(zoom: f32, closer: bool, layout: &Layout) -> f32 {
    let mut steps = zoom_steps(layout.canvas().scale());
    let next = if closer {
        steps.find(|step| *step > zoom)
    } else {
        steps.rev().find(|step| *step < zoom)
    };
    next.unwrap_or(zoom)
}

/// Where the drawing is on screen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    x: f32,
    y: f32,
    zoom: f32,
}

impl Placement {
    /// `pan` is how far the drawing's middle is from the view's, or nothing for all of it to fit.
    pub fn new(bounds: Bounds<Pixels>, layout: &Layout, zoom: Option<f32>, pan: Point<Pixels>) -> Self {
        let zoom = zoom.unwrap_or_else(|| fitting_zoom(bounds, layout));
        let middle = bounds.center() + pan;
        let PixelRect { width, height, .. } = layout.used();
        Self {
            x: (middle.x.as_f32() - zoom * width as f32 / 2.0).round(),
            y: (middle.y.as_f32() - zoom * height as f32 / 2.0).round(),
            zoom,
        }
    }

    pub fn pixel_at(&self, position: Point<Pixels>) -> (i32, i32) {
        let pixel = |position: Pixels, start: f32| ((position.as_f32() - start) / self.zoom).floor() as i32;
        (pixel(position.x, self.x), pixel(position.y, self.y))
    }

    /// Where these pixels are. Every edge is on a pixel of the screen, so that neighbours meet
    /// without a seam whatever the display's scale.
    fn rect(&self, rect: PixelRect, scale: f32) -> Bounds<Pixels> {
        let edge = |start: f32, at: i32| px(self.edge(start, at, scale) as f32 / scale);
        Bounds::from_corners(
            point(edge(self.x, rect.x), edge(self.y, rect.y)),
            point(edge(self.x, rect.x + rect.width), edge(self.y, rect.y + rect.height)),
        )
    }

    /// Where a pixel starts, in pixels of the screen.
    fn edge(&self, start: f32, at: i32, scale: f32) -> i32 {
        ((start + at as f32 * self.zoom) * scale).round() as i32
    }
}

/// What a picture of the drawing was made from.
#[derive(Clone)]
struct Drawn {
    pixels: Arc<Picture>,
    under: Option<Arc<RgbaImage>>,
    layout: &'static Layout,
    placement: Placement,
    bounds: Bounds<Pixels>,
    scale: f32,
    grid: bool,
}

impl Drawn {
    fn is_same(&self, other: &Self) -> bool {
        let under = match (&self.under, &other.under) {
            (Some(under), Some(other)) => Arc::ptr_eq(under, other),
            (None, None) => true,
            _ => false,
        };
        Arc::ptr_eq(&self.pixels, &other.pixels)
            && under
            && std::ptr::eq(self.layout, other.layout)
            && self.placement == other.placement
            && self.bounds == other.bounds
            && self.scale == other.scale
            && self.grid == other.grid
    }

    /// Which pixels of the screen show some of the drawing, from the first to past the last.
    fn visible(&self) -> [(i32, i32); 2] {
        let (width, height) = self.layout.canvas().size();
        let range = |start: f32, count: i32, from: Pixels, to: Pixels| {
            let first = self.placement.edge(start, 0, self.scale).max((from.as_f32() * self.scale).floor() as i32);
            let last = self
                .placement
                .edge(start, count, self.scale)
                .min((to.as_f32() * self.scale).ceil() as i32);
            (first, last.max(first))
        };
        [
            range(self.placement.x, width, self.bounds.left(), self.bounds.right()),
            range(self.placement.y, height, self.bounds.top(), self.bounds.bottom()),
        ]
    }

    /// The colour of each pixel of the drawing, over what shows where it's see-through.
    fn cells(&self) -> Vec<Rgba> {
        let (width, height) = self.layout.canvas().size();
        let square = self.layout.canvas().scale().min(2);
        let mut cells = Vec::with_capacity((width * height) as usize);
        for (x, y) in (0..height).flat_map(|y| (0..width).map(move |x| (x, y))) {
            let shown = self.layout.face_at(x, y).is_some();
            let mut cell = [128, 128, 128, if shown { 41 } else { 0 }];
            let color = self.pixels[(x, y)];
            if color[3] < 255 && shown {
                if (x / square + y / square) % 2 == 0 {
                    cell = over(cell, [128, 128, 128, 51], 1.0);
                }
                if let Some(under) = &self.under {
                    cell = over(cell, under.get_pixel(x as u32, y as u32).0, 0.3);
                }
            }
            // What the game never shows is only hinted at
            cells.push(over(cell, color, if shown { 1.0 } else { 0.25 }));
        }
        cells
    }

    /// Draws what's visible of it, a pixel for every one of the screen.
    fn draw(&self) -> Option<RgbaImage> {
        let [(left, right), (top, bottom)] = self.visible();
        if right <= left || bottom <= top {
            return None;
        }
        let (width, height) = self.layout.canvas().size();
        // The pixel of the drawing at each one of the screen, and whether it's the first of it
        let along = |from: i32, to: i32, start: f32, count: i32| {
            let mut at = 0;
            (from..to)
                .map(|screen| {
                    let mut starts = false;
                    while at + 1 < count && self.placement.edge(start, at + 1, self.scale) <= screen {
                        at += 1;
                        starts = self.placement.edge(start, at, self.scale) == screen;
                    }
                    (at, starts)
                })
                .collect::<Vec<_>>()
        };
        let columns = along(left, right, self.placement.x, width);
        let rows = along(top, bottom, self.placement.y, height);
        let cells = self.cells();
        let grid = self.grid && self.placement.zoom >= GRID_FROM;

        let row_length = columns.len() * 4;
        let mut screen: Vec<u8> = Vec::with_capacity(row_length * rows.len());
        let mut last_row = None;
        for (y, first_row) in rows {
            if !first_row && last_row == Some((y, false)) {
                screen.extend_from_within(screen.len() - row_length..);
                continue;
            }
            last_row = Some((y, first_row));
            for &(x, first_column) in &columns {
                let mut color = cells[(y * width + x) as usize];
                if grid && (first_row || first_column) {
                    // Lines go between the pixels of a face, and leave its edges alone
                    let is_line = self
                        .layout
                        .face_at(x, y)
                        .is_some_and(|face| (first_column && x > face.rect.x) || (first_row && y > face.rect.y));
                    if is_line {
                        color = over(color, [128, 128, 128, 77], 1.0);
                    }
                }
                screen.extend_from_slice(&[color[2], color[1], color[0], color[3]]);
            }
        }
        RgbaImage::from_raw((right - left) as u32, (bottom - top) as u32, screen)
    }

    /// Where the picture goes, exactly on the pixels of the screen it has.
    fn area(&self) -> Bounds<Pixels> {
        let [(left, right), (top, bottom)] = self.visible();
        let at = |x: i32, y: i32| point(px(x as f32 / self.scale), px(y as f32 / self.scale));
        Bounds::from_corners(at(left, top), at(right, bottom))
    }
}

/// A colour with this much of another over it.
fn over(under: Rgba, color: Rgba, opacity: f32) -> Rgba {
    let above = color[3] as f32 / 255.0 * opacity;
    if above >= 1.0 {
        return color;
    }
    let below = under[3] as f32 / 255.0 * (1.0 - above);
    let alpha = above + below;
    if above <= 0.0 || alpha <= 0.0 {
        return under;
    }
    let mix = |channel: usize| ((color[channel] as f32 * above + under[channel] as f32 * below) / alpha).round() as u8;
    [mix(0), mix(1), mix(2), (alpha * 255.0).round() as u8]
}

/// The picture of the drawing that was last shown, which stays the same until something about it
/// changes.
#[derive(Default)]
pub struct DrawnTexture {
    drawn: Option<(Drawn, Option<Arc<RenderImage>>)>,
}

impl DrawnTexture {
    pub fn new(cx: &mut App) -> Entity<Self> {
        let entity = cx.new(|_| Self::default());
        cx.observe_release(&entity, |this, cx| {
            if let Some((_, Some(image))) = this.drawn.take() {
                cx.drop_image(image, None);
            }
        })
        .detach();
        entity
    }

    fn paint(&mut self, wanted: Drawn, window: &mut Window, cx: &mut App) {
        if self.drawn.as_ref().is_none_or(|(drawn, _)| !drawn.is_same(&wanted)) {
            let image = wanted.draw().map(|image| Arc::new(RenderImage::new([image::Frame::new(image)])));
            if let Some((_, Some(old))) = self.drawn.replace((wanted, image)) {
                cx.drop_image(old, Some(window));
            }
        }
        if let Some((drawn, Some(image))) = &self.drawn {
            let area = drawn.area();
            _ = window.paint_image(area, area, Default::default(), image.clone(), 0, false);
        }
    }
}

pub struct TextureView {
    pub drawn: Entity<DrawnTexture>,
    pub pixels: Arc<Picture>,
    /// Shows through faintly where nothing's drawn.
    pub under: Option<Arc<RgbaImage>>,
    pub layout: &'static Layout,
    pub zoom: Option<f32>,
    pub pan: Point<Pixels>,
    pub grid: bool,
    /// The pixels the tool in hand would change.
    pub brush: FxHashSet<(i32, i32)>,
    pub hovered_face: Option<PixelRect>,
    pub selection: Option<PixelRect>,
    pub clone_from: Option<(i32, i32)>,
    pub accent: Hsla,
    /// The parts whose faces stand out, as they're what's being drawn on.
    pub current: fn(BodyPartType) -> bool,
}

impl TextureView {
    pub fn paint(self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        let scale = window.scale_factor();
        let placement = Placement::new(bounds, self.layout, self.zoom, self.pan);
        let wanted = Drawn {
            pixels: self.pixels.clone(),
            under: self.under.clone(),
            layout: self.layout,
            placement,
            bounds,
            scale,
            grid: self.grid,
        };
        self.drawn.clone().update(cx, |drawn, cx| drawn.paint(wanted, window, cx));

        // One layer for all of it, over the picture
        window.paint_layer(bounds, |window| {
            let (current, other) = (hsla(0.0, 0.0, 0.85, 0.9), hsla(0.0, 0.0, 0.5, 0.5));
            for (is_current, color) in [(false, other), (true, current)] {
                // Those that stand out go last, for the lines faces share to be theirs
                for face in self.layout.faces().iter().filter(|face| (self.current)(face.part) == is_current) {
                    window.paint_quad(outline(placement.rect(face.rect, scale), color, BorderStyle::Solid));
                }
            }
            if let Some(face) = self.hovered_face {
                window.paint_quad(outline(placement.rect(face, scale), self.accent, BorderStyle::Solid));
            }
            if let Some(selection) = self.selection {
                let area = placement.rect(selection, scale);
                window.paint_quad(outline(area.dilate(px(1.0)), black(), BorderStyle::Solid));
                window.paint_quad(outline(area, white(), BorderStyle::Dashed));
            }
            if let Some((x, y)) = self.clone_from {
                let from = PixelRect {
                    x,
                    y,
                    width: 1,
                    height: 1,
                };
                let area = placement.rect(from, scale);
                window.paint_quad(outline(area.dilate(px(2.0)), black(), BorderStyle::Solid));
                window.paint_quad(outline(area.dilate(px(1.0)), self.accent, BorderStyle::Solid));
            }
            self.paint_brush(&placement, scale, window);
        });
    }

    /// Outlines the brush, in black and white to stand out on any colour.
    fn paint_brush(&self, placement: &Placement, scale: f32, window: &mut Window) {
        let line = px(1.0);
        for &(x, y) in &self.brush {
            let area = placement.rect(
                PixelRect {
                    x,
                    y,
                    width: 1,
                    height: 1,
                },
                scale,
            );
            let Bounds { origin, size: cell } = area;
            let far = area.bottom_right();
            let covered = |x: i32, y: i32| self.brush.contains(&(x, y));
            let mut edge = |outer: Bounds<Pixels>, inner: Bounds<Pixels>| {
                window.paint_quad(fill(outer, black().opacity(0.8)));
                window.paint_quad(fill(inner, white()));
            };
            if !covered(x, y - 1) {
                let strip = size(cell.width, line);
                edge(Bounds::new(point(origin.x, origin.y - line), strip), Bounds::new(origin, strip));
            }
            if !covered(x, y + 1) {
                let strip = size(cell.width, line);
                edge(
                    Bounds::new(point(origin.x, far.y), strip),
                    Bounds::new(point(origin.x, far.y - line), strip),
                );
            }
            if !covered(x - 1, y) {
                let strip = size(line, cell.height);
                edge(Bounds::new(point(origin.x - line, origin.y), strip), Bounds::new(origin, strip));
            }
            if !covered(x + 1, y) {
                let strip = size(line, cell.height);
                edge(
                    Bounds::new(point(far.x, origin.y), strip),
                    Bounds::new(point(far.x - line, origin.y), strip),
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::{Drawn, Placement, fitting_zoom, next_zoom};
    use crate::skin_editor::{
        layout::{Canvas, Layout, PixelRect},
        picture::Picture,
    };
    use gpui::{Bounds, Pixels, point, px, size};
    use schema::minecraft_profile::SkinVariant;

    fn view(width: f32, height: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(100.0), px(50.0)), size(px(width), px(height)))
    }

    fn skin() -> &'static Layout {
        Layout::of(Canvas::Skin(SkinVariant::Classic))
    }

    fn cape(scale: i32) -> &'static Layout {
        Layout::of(Canvas::Cape { scale })
    }

    #[test]
    fn the_skin_fits_and_zooms_in_steps() {
        assert_eq!(fitting_zoom(view(640.0, 420.0), skin()), 6.0);
        assert_eq!(fitting_zoom(view(30.0, 30.0), skin()), 2.0, "never too small to see");
        assert_eq!((next_zoom(6.0, true, skin()), next_zoom(6.0, false, skin())), (8.0, 5.0));
        assert_eq!(next_zoom(7.0, false, skin()), 6.0, "a fitted size may be between steps");
        assert_eq!((next_zoom(48.0, true, skin()), next_zoom(2.0, false, skin())), (48.0, 2.0));
    }

    #[test]
    fn large_capes_fit_too() {
        assert_eq!(fitting_zoom(view(640.0, 420.0), cape(1)), 13.0, "only what's used has to fit");
        assert_eq!(fitting_zoom(view(640.0, 420.0), cape(8)), 1.0);
        assert_eq!(fitting_zoom(view(300.0, 420.0), cape(8)), 0.5);
        assert_eq!((next_zoom(0.5, false, cape(8)), next_zoom(0.25, false, cape(8))), (0.25, 0.25));
    }

    #[test]
    fn pixels_are_found_where_they_are_drawn() {
        for (zoom, pan, scale) in [
            (6.0, point(px(0.0), px(0.0)), 1.0),
            (5.0, point(px(-31.5), px(17.0)), 1.25),
            (20.0, point(px(400.0), px(-200.0)), 1.5),
        ] {
            let placement = Placement::new(view(640.0, 420.0), skin(), Some(zoom), pan);
            for (x, y) in [(0, 0), (8, 8), (63, 63), (31, 5)] {
                let square = PixelRect {
                    x,
                    y,
                    width: 1,
                    height: 1,
                };
                let drawn = placement.rect(square, scale);
                assert_eq!(placement.pixel_at(drawn.center()), (x, y));
                let next = placement.rect(PixelRect { x: x + 1, ..square }, scale);
                assert_eq!(drawn.right(), next.left(), "neighbours meet");
            }
        }
    }

    #[test]
    fn the_picture_has_every_pixel_where_it_is_found() {
        let mut pixels = Picture::empty((64, 64));
        for y in 0..64 {
            for x in 0..64 {
                pixels[(x, y)] = [x as u8, y as u8, 7, 255];
            }
        }
        let pixels = Arc::new(pixels);
        for (zoom, pan, scale) in [
            (6.0, point(px(0.0), px(0.0)), 1.0),
            (5.0, point(px(-31.5), px(17.0)), 1.25),
            (20.0, point(px(400.0), px(-200.0)), 1.5),
        ] {
            let placement = Placement::new(view(640.0, 420.0), skin(), Some(zoom), pan);
            let drawn = Drawn {
                pixels: pixels.clone(),
                under: None,
                layout: skin(),
                placement,
                bounds: view(640.0, 420.0),
                scale,
                grid: false,
            };
            let (image, area) = (drawn.draw().unwrap(), drawn.area());
            assert_eq!(image.width() as f32, (area.size.width.as_f32() * scale).round());
            for (x, y) in [
                (0, 0),
                (image.width() / 2, image.height() / 3),
                (image.width() - 1, image.height() - 1),
            ] {
                let middle = |at: u32| px((at as f32 + 0.5) / scale);
                let (column, row) = placement.pixel_at(area.origin + point(middle(x), middle(y)));
                let [_, green, red, alpha] = image.get_pixel(x, y).0;
                if skin().face_at(column, row).is_some() {
                    assert_eq!((red as i32, green as i32, alpha), (column, row, 255), "{x}, {y} at {zoom}");
                }
            }
        }
    }
}
