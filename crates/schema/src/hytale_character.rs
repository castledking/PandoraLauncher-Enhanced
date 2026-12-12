//! The files a Hytale player is drawn from, as the game's `Assets.zip` holds them, and the skin
//! that says which of them a player wears.
//!
//! Checked against the 0.8 assets on 2026-12-11. Every field has a default, so a part that gains,
//! loses or retypes a field is still read; the parts that come out unusable are skipped when the
//! character is put together rather than failing the whole player.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

/// Where the character creator's lists of parts are, relative to the root of `Assets.zip`.
pub const CHARACTER_CREATOR_DIR: &str = "Cosmetics/CharacterCreator";
/// Where models, textures and animations are, relative to the root of `Assets.zip`. The paths in
/// the character creator's lists start from here.
pub const COMMON_DIR: &str = "Common";
/// The player's body, relative to [`COMMON_DIR`].
pub const PLAYER_MODEL: &str = "Characters/Player.blockymodel";
/// The animation a player stands still with, relative to [`COMMON_DIR`].
pub const IDLE_ANIMATION: &str = "Characters/Animations/Default/Idle.blockyanim";

#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Vec2 {
    pub x: f32,
    pub y: f32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Vec3 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

impl Vec3 {
    pub const ONE: Self = Self { x: 1.0, y: 1.0, z: 1.0 };

    pub fn to_array(self) -> [f32; 3] {
        [self.x, self.y, self.z]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(default)]
pub struct Quat {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub w: f32,
}

impl Default for Quat {
    fn default() -> Self {
        Self {
            x: 0.0,
            y: 0.0,
            z: 0.0,
            w: 1.0,
        }
    }
}

impl Quat {
    pub fn to_array(self) -> [f32; 4] {
        [self.x, self.y, self.z, self.w]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(default)]
pub struct Mirror {
    pub x: bool,
    pub y: bool,
}

impl Default for Mirror {
    fn default() -> Self {
        Self { x: false, y: false }
    }
}

/// A `.blockymodel`: a tree of nodes, each a bone that may carry one box or quad.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct BlockyModel {
    pub nodes: Vec<BlockyNode>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct BlockyNode {
    pub name: String,
    /// Where this node's pivot is in its parent's frame, which is centred on the parent's shape.
    pub position: Vec3,
    pub orientation: Quat,
    pub shape: Option<BlockyShape>,
    pub children: Vec<BlockyNode>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ShapeType {
    Box,
    Quad,
    #[default]
    #[serde(other)]
    None,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct BlockyShape {
    #[serde(rename = "type")]
    pub kind: ShapeType,
    /// Where the shape's centre is from the node's pivot. A child's frame starts here too.
    pub offset: Vec3,
    pub stretch: Vec3,
    pub settings: ShapeSettings,
    /// Where each face's pixels are in the texture, by face: `front`, `back`, `left`, `right`,
    /// `top` and `bottom`.
    pub texture_layout: HashMap<String, FaceLayout>,
    pub visible: bool,
    pub double_sided: bool,
    /// `flat`, `fullbright` and the like.
    pub shading_mode: Option<String>,
}

impl Default for BlockyShape {
    fn default() -> Self {
        Self {
            kind: ShapeType::None,
            offset: Vec3::default(),
            stretch: Vec3::ONE,
            settings: ShapeSettings::default(),
            texture_layout: HashMap::new(),
            visible: true,
            double_sided: false,
            shading_mode: None,
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ShapeSettings {
    /// A box's size, or a quad's width and height in `x` and `y`.
    pub size: Option<Vec3>,
    /// Set on the nodes of a part that stand in for one of the player's own bones: they go where
    /// that bone is rather than where their own position says.
    pub is_piece: Option<bool>,
    /// Which way a quad faces: `+X`, `-X`, `+Y`, `-Y`, `+Z` (the default) or `-Z`.
    pub normal: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct FaceLayout {
    /// The corner of the face's pixels that the face's top left corner shows.
    pub offset: Vec2,
    pub mirror: Mirror,
    /// Degrees the pixels are turned clockwise: 0, 90, 180 or 270.
    pub angle: f32,
}

/// One entry in one of the character creator's lists, such as `Haircuts.json`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct CosmeticPart {
    pub id: String,
    pub model: Option<String>,
    /// A greyscale texture, coloured with one of [`Self::gradient_set`]'s gradients.
    pub greyscale_texture: Option<String>,
    /// Which list of colours the greyscale texture takes, from `GradientSets.json`.
    pub gradient_set: Option<String>,
    /// Ready-coloured textures by colour, for parts that aren't simply tinted.
    pub textures: Option<HashMap<String, PartTexture>>,
    pub variants: Option<HashMap<String, PartVariant>>,
    /// For haircuts: `Short`, `Medium` or `Long`.
    pub hair_type: Option<String>,
    /// For haircuts that only cover part of the head, which wear the generic cut of their
    /// [`Self::hair_type`] underneath.
    pub requires_generic_haircut: bool,
    /// For head accessories: `Simple`, `HalfCovering` or `FullyCovering`.
    pub head_accessory_type: Option<String>,
    /// The other parts this one hides when worn, by their skin field's name with a capital, such
    /// as `Haircut` or `EarAccessory`.
    pub hides_skin_properties: Vec<String>,
    /// Given to a player who hasn't chosen otherwise.
    pub is_default_asset: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct PartTexture {
    pub texture: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct PartVariant {
    pub model: Option<String>,
    pub greyscale_texture: Option<String>,
    pub textures: Option<HashMap<String, PartTexture>>,
}

/// One entry of `GradientSets.json`: the colours a greyscale texture can take.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct GradientSet {
    pub id: String,
    pub gradients: HashMap<String, Gradient>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct Gradient {
    /// A strip, dark to light, that the grey levels of a texture are looked up in. Relative to
    /// [`COMMON_DIR`].
    pub texture: Option<String>,
}

/// A `.blockyanim`, timed in frames.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct BlockyAnimation {
    pub duration: f32,
    pub hold_last_keyframe: bool,
    pub node_animations: HashMap<String, NodeAnimation>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct NodeAnimation {
    /// Added to the node's position.
    pub position: Vec<Keyframe<Vec3>>,
    /// Turns the node further, after its own orientation.
    pub orientation: Vec<Keyframe<Quat>>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Keyframe<T> {
    pub time: f32,
    pub delta: T,
}

/// Which parts a player wears, each as `Part.Colour` or `Part.Colour.Variant`. Hytale's own
/// `PlayerSkin`; PlayerDB serves it in this form.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PlayerSkin {
    pub body_characteristic: Option<String>,
    pub underwear: Option<String>,
    pub face: Option<String>,
    pub eyes: Option<String>,
    pub ears: Option<String>,
    pub mouth: Option<String>,
    pub facial_hair: Option<String>,
    pub haircut: Option<String>,
    pub eyebrows: Option<String>,
    pub pants: Option<String>,
    pub overpants: Option<String>,
    pub undertop: Option<String>,
    pub overtop: Option<String>,
    pub shoes: Option<String>,
    pub head_accessory: Option<String>,
    pub face_accessory: Option<String>,
    pub ear_accessory: Option<String>,
    pub skin_feature: Option<String>,
    pub gloves: Option<String>,
    pub cape: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_and_unknown_fields_are_tolerated() {
        let model: BlockyModel = serde_json::from_str(
            r#"{"nodes":[{"id":"1","name":"Pelvis","position":{"x":0,"y":6,"z":0},
                "shape":{"type":"sphere","offset":{"x":1},"settings":{"size":{"x":2,"y":3,"z":4}},
                "textureLayout":{"front":{"offset":{"x":5,"y":6},"angle":90}},"unwrapMode":"custom"},
                "children":[{"name":"Belly"}]}],"format":"character","lod":"auto"}"#,
        )
        .unwrap();
        let pelvis = &model.nodes[0];
        assert_eq!(pelvis.orientation, Quat::default());
        let shape = pelvis.shape.as_ref().unwrap();
        assert_eq!(shape.kind, ShapeType::None);
        assert_eq!(shape.offset, Vec3 { x: 1.0, y: 0.0, z: 0.0 });
        assert_eq!(shape.stretch, Vec3::ONE);
        assert!(shape.visible);
        assert_eq!(shape.texture_layout["front"].angle, 90.0);
        assert_eq!(pelvis.children[0].name, "Belly");
    }

    #[test]
    fn parts_read_with_their_variants() {
        let parts: Vec<CosmeticPart> = serde_json::from_str(
            r##"[{"Id":"Cape_Royal","GradientSet":"Colored_Cotton","Entitlements":["x"],
                "Variants":{"NoNeck":{"Model":"Cosmetics/Capes/NoNeck.blockymodel","NameKey":"k"}}},
               {"Id":"Default","Model":"Characters/Player.blockymodel","IsDefaultAsset":true,
                "HidesSkinProperties":["Ears"],"Textures":{"Red":{"Texture":"a.png","BaseColor":["#ff0000"]}}}]"##,
        )
        .unwrap();
        assert_eq!(
            parts[0].variants.as_ref().unwrap()["NoNeck"].model.as_deref(),
            Some("Cosmetics/Capes/NoNeck.blockymodel")
        );
        assert!(parts[1].is_default_asset);
        assert_eq!(parts[1].hides_skin_properties, ["Ears"]);
        assert_eq!(parts[1].textures.as_ref().unwrap()["Red"].texture, "a.png");
    }

    #[test]
    fn a_skin_reads_from_playerdb() {
        let skin: PlayerSkin =
            serde_json::from_str(r#"{"bodyCharacteristic":"Default.10","haircut":"Bob.Black","cape":null,"new":1}"#)
                .unwrap();
        assert_eq!(skin.body_characteristic.as_deref(), Some("Default.10"));
        assert_eq!(skin.haircut.as_deref(), Some("Bob.Black"));
        assert_eq!(skin.cape, None);
    }
}
