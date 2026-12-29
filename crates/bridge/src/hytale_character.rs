//! A Hytale player put together for drawing, and the Hytale account whose player it is.
//!
//! The backend reads the parts out of the game's own assets and resolves which of them show, how
//! they hang off the body and what colour they are. What reaches the frontend is only geometry,
//! coloured textures and the idle animation, ready to be posed and drawn.

use std::{path::Path, sync::Arc};

use uuid::Uuid;

/// A player's model: a tree of nodes in drawing order, every parent before its children.
#[derive(Debug, Clone)]
pub struct HytaleCharacter {
    pub nodes: Arc<[CharacterNode]>,
    pub textures: Arc<[CharacterTexture]>,
    /// The animation the player stands still with, if the assets had one.
    pub idle: Option<Arc<CharacterAnimation>>,
}

#[derive(Debug, Clone)]
pub struct CharacterNode {
    pub name: Arc<str>,
    /// The node whose frame this one's position is in. That frame is the parent's pivot moved by
    /// its [`Self::child_origin`].
    pub parent: Option<u16>,
    /// A node that stands in for one of the player's own bones goes wherever that bone is, its
    /// own position and orientation unused.
    pub snap_to: Option<u16>,
    pub position: [f32; 3],
    /// A quaternion, `x, y, z, w`.
    pub orientation: [f32; 4],
    /// Where this node's children start from, relative to its pivot: its shape's centre.
    pub child_origin: [f32; 3],
    pub shape: Option<CharacterShape>,
}

/// The sides of a box, in the order [`CharacterShape::faces`] holds them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CharacterFace {
    /// Facing +Z, the way the player faces.
    Front,
    Back,
    /// Facing −X.
    Left,
    /// Facing +X.
    Right,
    Top,
    Bottom,
}

impl CharacterFace {
    pub const ALL: [Self; 6] = [
        Self::Front,
        Self::Back,
        Self::Left,
        Self::Right,
        Self::Top,
        Self::Bottom,
    ];

    pub fn index(self) -> usize {
        self as usize
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CharacterShapeKind {
    Box,
    /// A single flat face, facing this way. Its size is its width and height.
    Quad(CharacterFace),
}

#[derive(Debug, Clone)]
pub struct CharacterShape {
    pub kind: CharacterShapeKind,
    /// The shape's centre, from the node's pivot.
    pub offset: [f32; 3],
    pub stretch: [f32; 3],
    /// In texture pixels, before [`Self::stretch`].
    pub size: [f32; 3],
    /// Where each face's pixels are, by [`CharacterFace::index`]. A face without any isn't drawn.
    pub faces: [Option<FaceTexture>; 6],
    /// Seen from behind too, as for a cape or a strand of hair.
    pub double_sided: bool,
    /// Drawn at full brightness, without shading.
    pub unlit: bool,
    /// Which of [`HytaleCharacter::textures`] it's painted with.
    pub texture: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct FaceTexture {
    /// The corner of the face's pixels that the face's top left corner shows.
    pub offset: [f32; 2],
    pub mirror: [bool; 2],
    /// Degrees the pixels are turned clockwise: 0, 90, 180 or 270.
    pub angle: u16,
}

/// An RGBA image, already coloured.
#[derive(Clone)]
pub struct CharacterTexture {
    pub width: u32,
    pub height: u32,
    pub rgba: Arc<[u8]>,
}

impl std::fmt::Debug for CharacterTexture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "CharacterTexture({}x{})", self.width, self.height)
    }
}

/// Keyframes timed in frames, looping every [`Self::duration`] frames.
#[derive(Debug, Clone)]
pub struct CharacterAnimation {
    pub duration: f32,
    pub tracks: Vec<AnimationTrack>,
}

#[derive(Debug, Clone)]
pub struct AnimationTrack {
    pub node: u16,
    /// Added to the node's position.
    pub position: Vec<(f32, [f32; 3])>,
    /// Turns the node further, after its own orientation.
    pub orientation: Vec<(f32, [f32; 4])>,
}

/// One of the players on a Hytale account. Each has its own name and skin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HytaleProfile {
    pub uuid: Uuid,
    pub username: Arc<str>,
}

/// Whose player Pandora shows, and how far along linking one is.
///
/// The linked profile and cached appearance survive a restart. No game session is created.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HytaleAccountState {
    pub profile: Option<HytaleProfile>,
    pub sign_in: Option<HytaleSignIn>,
    /// Goes up whenever the player's skin may look different, so a drawn model knows to update.
    pub skin_revision: u64,
}

/// Whether `id` can be Pandora's own public application ID, rather than one of Hytale's tools'.
pub fn valid_public_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.'))
        && !matches!(
            id.to_ascii_lowercase().as_str(),
            "hytale-server" | "hytale-launcher" | "hytale-downloader"
        )
}

#[derive(Clone, PartialEq)]
pub enum HytaleSignIn {
    Starting,
    /// The last player on this computer, going by the game's own log. They still have to say
    /// it's them.
    Found {
        profile: HytaleProfile,
        /// A small picture of the character from the game's own cache.
        picture: Option<Arc<Path>>,
    },
    /// Nobody was found, or not who was asked for, so a username is needed. Holds what went wrong
    /// with the last one.
    EnterName(Option<Arc<str>>),
    LookingUp,
    /// Signing in through Hytale Connect on this page.
    Browser(Arc<str>),
    Failed(Arc<str>),
}

impl std::fmt::Debug for HytaleSignIn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Starting => "Starting",
            Self::Found { .. } => "Found",
            Self::EnterName(_) => "EnterName",
            Self::LookingUp => "LookingUp",
            Self::Browser(_) => "Browser",
            Self::Failed(_) => "Failed",
        })
    }
}
