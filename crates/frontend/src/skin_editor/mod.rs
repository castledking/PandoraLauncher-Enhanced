//! Drawing skins, capes and ears: what's open in each editor, apart from the page it's drawn on.

use std::sync::Arc;

use gpui::{App, AppContext, Entity, Global, ParentElement, RenderImage, SharedString, Styled, Window};
use gpui_component::{
    WindowExt,
    button::{Button, ButtonVariants},
    h_flex, v_flex,
};
use image::RgbaImage;
use schema::{minecraft_profile::SkinVariant, unique_bytes::UniqueBytes};
use serde::{Deserialize, Serialize};

pub mod color;
pub mod document;
pub mod ears;
pub mod footage;
pub mod frames;
pub mod layout;
pub mod picture;
pub mod shortcuts;
pub mod wings;

use color::{Adjustment, Rgba};
use document::{Document, FillArea, Snapshot};
use layout::Kind;
use shortcuts::Shortcuts;

use crate::{pages::skins_page::DEFAULT_SKIN, ui::PageType};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tool {
    #[default]
    Brush,
    Noise,
    Fill,
    /// Copies one spot of the skin to another.
    Clone,
    Eraser,
    Eyedropper,
    Line,
    Rectangle,
    Select,
    /// Moves the view, rather than doing anything to the skin.
    Camera,
}

/// How the editors were left, for the next time one is opened.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SkinEditorPrefs {
    pub tool: Tool,
    /// Whether the player is there to paint on.
    pub show_model: bool,
    /// Whether the skin laid out flat is.
    pub show_texture: bool,
    /// Whether there's room for a picture to paint from.
    pub show_reference: bool,
    pub lighting: bool,
    pub primary: Rgba,
    pub secondary: Rgba,
    pub recent: Vec<Rgba>,
    pub size: i32,
    pub round: bool,
    pub noise: f32,
    /// Has the brush, fill and shapes shift the colours that are there, rather than paint over
    /// them.
    pub paint_shift: bool,
    pub shift: Adjustment,
    pub fill_area: FillArea,
    pub mirror: bool,
    /// Keeps a stroke on the side of the body part it started on.
    pub stay_on_face: bool,
    pub fill_rectangles: bool,
    pub grid: bool,
    /// Has the frame of a cape before the one being drawn show through faintly.
    pub show_previous_frame: bool,
    pub shortcuts: Shortcuts,
}

impl Default for SkinEditorPrefs {
    fn default() -> Self {
        Self {
            tool: Tool::default(),
            show_model: true,
            show_texture: true,
            show_reference: false,
            lighting: true,
            primary: [0x4a, 0x9e, 0x46, 0xff],
            secondary: color::TRANSPARENT,
            recent: Vec::new(),
            size: 1,
            round: false,
            noise: 0.15,
            paint_shift: false,
            shift: Adjustment {
                lightness: 0.1,
                ..Default::default()
            },
            fill_area: FillArea::default(),
            mirror: false,
            stay_on_face: true,
            fill_rectangles: false,
            grid: true,
            show_previous_frame: false,
            shortcuts: Shortcuts::default(),
        }
    }
}

impl SkinEditorPrefs {
    const MAX_RECENT: usize = 16;

    /// The largest brush. Capes and ears can have a lot more pixels to cover.
    pub fn max_size(kind: Kind) -> i32 {
        match kind {
            Kind::Skin => 8,
            Kind::Cape => 32,
            Kind::Ears => 16,
        }
    }

    pub fn remember(&mut self, color: Rgba) {
        if color[3] > 0 && self.recent.first() != Some(&color) {
            self.recent.retain(|recent| *recent != color);
            self.recent.insert(0, color);
            self.recent.truncate(Self::MAX_RECENT);
        }
    }
}

/// The skin, cape or ears open in an editor. It outlives the page, so looking at another page and coming
/// back loses nothing.
pub struct Session {
    pub document: Document,
    /// What it's saved as, without the extension.
    pub name: SharedString,
    /// What was last opened or saved.
    pub source: Option<UniqueBytes>,
    /// What that looked like, to compare the drawing with.
    pub baseline: Snapshot,
    /// The file in the library that was made for this, once it's been saved.
    pub file: Option<Arc<str>>,
    /// A picture that's still to be put on it.
    pub to_import: Option<Vec<u8>>,
}

impl Session {
    pub fn new(document: Document, name: SharedString, source: Option<UniqueBytes>) -> Self {
        Self {
            baseline: document.snapshot(),
            document,
            name,
            source,
            file: None,
            to_import: None,
        }
    }
}

/// The page this is drawn on, and the one that's gone back to from there.
pub fn pages(kind: Kind) -> (PageType, PageType) {
    match kind {
        Kind::Skin => (PageType::SkinEditor, PageType::Skins),
        Kind::Cape => (PageType::CapeEditor, PageType::Capes),
        Kind::Ears => (PageType::EarsEditor, PageType::Capes),
    }
}

pub fn default_name(kind: Kind) -> &'static str {
    match kind {
        Kind::Skin => t::skins::editor::default_name(),
        Kind::Cape => t::capes::editor::default_name(),
        Kind::Ears => t::capes::ears::editor::default_name(),
    }
}

/// A picture to paint from, and to take colours out of.
#[derive(Clone)]
pub struct Reference {
    pub pixels: Arc<RgbaImage>,
    pub image: Arc<RenderImage>,
}

impl Reference {
    /// Pictures larger than this are scaled down, as that's more than there's room to show.
    const MAX_SIZE: u32 = 2048;

    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let mut image = image::load_from_memory(bytes).ok()?;
        if image.width().max(image.height()) > Self::MAX_SIZE {
            image = image.resize(Self::MAX_SIZE, Self::MAX_SIZE, image::imageops::FilterType::Triangle);
        }
        let pixels = image.into_rgba8();
        let mut shown = pixels.clone();
        for pixel in shown.pixels_mut() {
            pixel.0.swap(0, 2);
        }
        Some(Self {
            pixels: Arc::new(pixels),
            image: Arc::new(RenderImage::new([image::Frame::new(shown)])),
        })
    }
}

#[derive(Default)]
struct Open {
    reference: Option<Reference>,
    skin: Option<Entity<Session>>,
    cape: Option<Entity<Session>>,
    ears: Option<Entity<Session>>,
    /// A skin the editor hands back for the skins page to select.
    selected: Option<(UniqueBytes, SkinVariant)>,
    /// The account's skin, once that's known.
    wearer: Option<(UniqueBytes, SkinVariant)>,
}

impl Global for Open {}

impl Open {
    fn session(&mut self, kind: Kind) -> &mut Option<Entity<Session>> {
        match kind {
            Kind::Skin => &mut self.skin,
            Kind::Cape => &mut self.cape,
            Kind::Ears => &mut self.ears,
        }
    }
}

pub fn session(kind: Kind, cx: &mut App) -> Option<Entity<Session>> {
    cx.default_global::<Open>().session(kind).clone()
}

pub fn open(session: Session, cx: &mut App) {
    let kind = session.document.kind();
    let session = cx.new(|_| session);
    *cx.default_global::<Open>().session(kind) = Some(session);
}

pub fn reference(cx: &mut App) -> Option<Reference> {
    cx.default_global::<Open>().reference.clone()
}

pub fn set_reference(reference: Option<Reference>, cx: &mut App) {
    if let Some(old) = std::mem::replace(&mut cx.default_global::<Open>().reference, reference) {
        cx.drop_image(old.image, None);
    }
}

pub fn select_on_skins_page(skin: UniqueBytes, variant: SkinVariant, cx: &mut App) {
    cx.default_global::<Open>().selected = Some((skin, variant));
}

pub fn take_selected(cx: &mut App) -> Option<(UniqueBytes, SkinVariant)> {
    cx.default_global::<Open>().selected.take()
}

/// Who capes and ears are shown on.
pub fn wearer(cx: &mut App) -> (UniqueBytes, SkinVariant) {
    let wearer = cx.default_global::<Open>().wearer.clone();
    wearer.unwrap_or_else(|| (DEFAULT_SKIN.clone(), SkinVariant::Classic))
}

pub fn set_wearer(wearer: Option<(UniqueBytes, SkinVariant)>, cx: &mut App) {
    cx.default_global::<Open>().wearer = wearer;
}

/// Goes ahead with something that replaces what's open in an editor, asking first if that would lose
/// changes to it.
pub fn when_discardable(
    kind: Kind,
    window: &mut Window,
    cx: &mut App,
    go_ahead: impl Fn(&mut Window, &mut App) + 'static,
) {
    let unsaved = session(kind, cx).is_some_and(|session| session.read(cx).document.has_unsaved_changes());
    if !unsaved {
        go_ahead(window, cx);
        return;
    }
    let go_ahead = std::rc::Rc::new(go_ahead);
    window.open_dialog(cx, move |dialog, _, _| {
        let go_ahead = go_ahead.clone();
        let (title, message) = match kind {
            Kind::Skin => (t::skins::editor::discard::title(), t::skins::editor::discard::message()),
            Kind::Cape => (t::capes::editor::discard::title(), t::capes::editor::discard::message()),
            Kind::Ears => (t::capes::ears::editor::discard::title(), t::capes::ears::editor::discard::message()),
        };
        dialog.title(title).child(
            v_flex().gap_3().child(message).child(
                h_flex()
                    .gap_2()
                    .justify_end()
                    .child(
                        Button::new("keep")
                            .label(t::common::cancel())
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(Button::new("resume").label(t::skins::editor::discard::resume()).on_click(
                        move |_, window, cx| {
                            window.close_dialog(cx);
                            let (editor, back) = pages(kind);
                            crate::root::switch_page(editor, &[back], window, cx);
                        },
                    ))
                    .child(Button::new("discard").danger().label(t::skins::editor::discard::confirm()).on_click(
                        move |_, window, cx| {
                            window.close_dialog(cx);
                            go_ahead(window, cx);
                        },
                    )),
            ),
        )
    });
}
