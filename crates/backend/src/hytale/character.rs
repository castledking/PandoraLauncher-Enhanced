//! Puts a Hytale player together from the game's own assets, for Quickplay to draw.
//!
//! The assets come from an `Assets.zip` already on this computer, an official install's or a
//! Hytale server's, read in place and never copied or shipped. Only the few dozen files one
//! player needs are read, by name.
//!
//! How parts hang off the body follows the game's model format: a part's top-level nodes are
//! named after the player's bones and stand for them, its other nodes hang off those, and a node
//! named after a bone with nothing of its own to show goes wherever that bone is.

#[cfg(test)]
use std::collections::BTreeMap;
use std::{collections::HashMap, fs::File, io::Read, path::Path, sync::Arc};

use bridge::hytale_character::{
    AnimationTrack, CharacterAnimation, CharacterFace, CharacterNode, CharacterShape, CharacterShapeKind,
    CharacterTexture, FaceTexture, HytaleCharacter,
};
use image::RgbaImage;
use schema::hytale_character::{
    BlockyAnimation, BlockyModel, BlockyNode, BlockyShape, CHARACTER_CREATOR_DIR, COMMON_DIR, CosmeticPart,
    GradientSet, IDLE_ANIMATION, PLAYER_MODEL, PlayerSkin, ShapeType,
};

/// The largest file read out of the assets. Character files are a few hundred kilobytes at most.
const MAX_ASSET_SIZE: u64 = 16 * 1024 * 1024;
/// The largest texture decoded, per side.
const MAX_TEXTURE_SIDE: u32 = 2048;

/// Where a file's bytes come from, by its path in `Assets.zip`.
pub(crate) trait Assets {
    fn read(&mut self, path: &str) -> Option<Vec<u8>>;
}

/// An `Assets.zip`, opened only for as long as a player is being put together so the official
/// launcher can still update it.
pub(crate) struct ZipAssets(zip::ZipArchive<File>);

impl ZipAssets {
    pub(crate) fn open(path: &Path) -> anyhow::Result<Self> {
        Ok(Self(zip::ZipArchive::new(File::open(path)?)?))
    }
}

impl Assets for ZipAssets {
    fn read(&mut self, path: &str) -> Option<Vec<u8>> {
        let entry = self.0.by_name(path).ok()?;
        if entry.size() > MAX_ASSET_SIZE {
            return None;
        }
        let mut bytes = Vec::with_capacity(entry.size() as usize);
        entry.take(MAX_ASSET_SIZE).read_to_end(&mut bytes).ok()?;
        Some(bytes)
    }
}

/// The skin fields, in the order parts are put on: each one over those before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Slot {
    BodyCharacteristic,
    Underwear,
    Face,
    Eyes,
    Ears,
    Mouth,
    Eyebrows,
    SkinFeature,
    FacialHair,
    Haircut,
    Pants,
    Overpants,
    Undertop,
    Overtop,
    Shoes,
    Gloves,
    HeadAccessory,
    FaceAccessory,
    EarAccessory,
    Cape,
}

impl Slot {
    const ALL: [Self; 20] = [
        Self::BodyCharacteristic,
        Self::Underwear,
        Self::Face,
        Self::Eyes,
        Self::Ears,
        Self::Mouth,
        Self::Eyebrows,
        Self::SkinFeature,
        Self::FacialHair,
        Self::Haircut,
        Self::Pants,
        Self::Overpants,
        Self::Undertop,
        Self::Overtop,
        Self::Shoes,
        Self::Gloves,
        Self::HeadAccessory,
        Self::FaceAccessory,
        Self::EarAccessory,
        Self::Cape,
    ];

    /// The character creator's list of this slot's parts.
    fn list(self) -> &'static str {
        match self {
            Self::BodyCharacteristic => "BodyCharacteristics.json",
            Self::Underwear => "Underwear.json",
            Self::Face => "Faces.json",
            Self::Eyes => "Eyes.json",
            Self::Ears => "Ears.json",
            Self::Mouth => "Mouths.json",
            Self::Eyebrows => "Eyebrows.json",
            Self::SkinFeature => "SkinFeatures.json",
            Self::FacialHair => "FacialHair.json",
            Self::Haircut => "Haircuts.json",
            Self::Pants => "Pants.json",
            Self::Overpants => "Overpants.json",
            Self::Undertop => "Undertops.json",
            Self::Overtop => "Overtops.json",
            Self::Shoes => "Shoes.json",
            Self::Gloves => "Gloves.json",
            Self::HeadAccessory => "HeadAccessory.json",
            Self::FaceAccessory => "FaceAccessory.json",
            Self::EarAccessory => "EarAccessory.json",
            Self::Cape => "Capes.json",
        }
    }

    /// How `HidesSkinProperties` names this slot.
    fn name(self) -> &'static str {
        match self {
            Self::BodyCharacteristic => "BodyCharacteristic",
            Self::Underwear => "Underwear",
            Self::Face => "Face",
            Self::Eyes => "Eyes",
            Self::Ears => "Ears",
            Self::Mouth => "Mouth",
            Self::Eyebrows => "Eyebrows",
            Self::SkinFeature => "SkinFeature",
            Self::FacialHair => "FacialHair",
            Self::Haircut => "Haircut",
            Self::Pants => "Pants",
            Self::Overpants => "Overpants",
            Self::Undertop => "Undertop",
            Self::Overtop => "Overtop",
            Self::Shoes => "Shoes",
            Self::Gloves => "Gloves",
            Self::HeadAccessory => "HeadAccessory",
            Self::FaceAccessory => "FaceAccessory",
            Self::EarAccessory => "EarAccessory",
            Self::Cape => "Cape",
        }
    }

    fn of(self, skin: &PlayerSkin) -> Option<&str> {
        let field = match self {
            Self::BodyCharacteristic => &skin.body_characteristic,
            Self::Underwear => &skin.underwear,
            Self::Face => &skin.face,
            Self::Eyes => &skin.eyes,
            Self::Ears => &skin.ears,
            Self::Mouth => &skin.mouth,
            Self::Eyebrows => &skin.eyebrows,
            Self::SkinFeature => &skin.skin_feature,
            Self::FacialHair => &skin.facial_hair,
            Self::Haircut => &skin.haircut,
            Self::Pants => &skin.pants,
            Self::Overpants => &skin.overpants,
            Self::Undertop => &skin.undertop,
            Self::Overtop => &skin.overtop,
            Self::Shoes => &skin.shoes,
            Self::Gloves => &skin.gloves,
            Self::HeadAccessory => &skin.head_accessory,
            Self::FaceAccessory => &skin.face_accessory,
            Self::EarAccessory => &skin.ear_accessory,
            Self::Cape => &skin.cape,
        };
        field.as_deref().filter(|value| !value.is_empty())
    }

    /// Whether a player always has one, so a part the assets don't know is swapped for the
    /// default rather than left off.
    fn is_essential(self) -> bool {
        matches!(
            self,
            Self::BodyCharacteristic | Self::Underwear | Self::Face | Self::Eyes | Self::Ears | Self::Mouth
        )
    }
}

/// The character creator's lists.
struct Catalog {
    parts: HashMap<Slot, HashMap<String, CosmeticPart>>,
    gradients: HashMap<String, GradientSet>,
    haircut_fallbacks: HashMap<String, String>,
}

impl Catalog {
    fn load(assets: &mut dyn Assets) -> Self {
        let mut parts = HashMap::new();
        for slot in Slot::ALL {
            let list: Vec<CosmeticPart> =
                read_json(assets, &format!("{CHARACTER_CREATOR_DIR}/{}", slot.list())).unwrap_or_default();
            parts.insert(slot, list.into_iter().map(|part| (part.id.clone(), part)).collect());
        }
        let gradients: Vec<GradientSet> =
            read_json(assets, &format!("{CHARACTER_CREATOR_DIR}/GradientSets.json")).unwrap_or_default();
        Self {
            parts,
            gradients: gradients.into_iter().map(|set| (set.id.clone(), set)).collect(),
            haircut_fallbacks: read_json(assets, &format!("{CHARACTER_CREATOR_DIR}/HaircutFallbacks.json"))
                .unwrap_or_default(),
        }
    }

    fn part(&self, slot: Slot, id: &str) -> Option<&CosmeticPart> {
        self.parts.get(&slot)?.get(id)
    }

    /// The first of a slot's default parts, by name so it's always the same one.
    fn default_part(&self, slot: Slot) -> Option<&CosmeticPart> {
        let parts = self.parts.get(&slot)?;
        parts.values().filter(|part| part.is_default_asset).min_by(|a, b| a.id.cmp(&b.id))
    }

    /// A gradient's strip, by set and colour. A colour the set doesn't have falls back to the
    /// set's first by name, so a part is never left grey just because a colour was renamed.
    fn gradient(&self, set: &str, colour: Option<&str>) -> Option<String> {
        let set = self.gradients.get(set)?;
        let gradient = colour
            .and_then(|colour| set.gradients.get(colour))
            .or_else(|| set.gradients.iter().min_by(|a, b| a.0.cmp(b.0)).map(|(_, gradient)| gradient))?;
        let texture = gradient.texture.as_deref()?;
        Some(if texture.starts_with("TintGradients/") {
            texture.to_owned()
        } else {
            format!("TintGradients/{texture}")
        })
    }
}

/// A skin entry, `Part.Colour.Variant`, split up. Which of the two modifiers is the variant is
/// told by the part's own variants.
struct Choice<'a> {
    id: &'a str,
    colour: Option<&'a str>,
    variant: Option<&'a str>,
}

impl<'a> Choice<'a> {
    fn parse(value: &'a str, part: Option<&CosmeticPart>) -> Self {
        let mut pieces = value.split('.');
        let id = pieces.next().unwrap_or_default();
        let modifiers: Vec<&str> = pieces.filter(|piece| !piece.is_empty()).collect();
        let variants = part.and_then(|part| part.variants.as_ref());
        let variant = modifiers
            .iter()
            .copied()
            .find(|modifier| variants.is_some_and(|variants| variants.contains_key(*modifier)));
        let colour = modifiers.iter().copied().find(|modifier| Some(*modifier) != variant);
        Self { id, colour, variant }
    }
}

/// A part's model and how its texture is coloured, once its variant and colour are applied.
struct ResolvedPart {
    model: String,
    texture: Option<String>,
    /// The strip the texture's grey levels are looked up in; `None` leaves it as it is.
    gradient: Option<String>,
}

/// How much of the haircut shows under a head accessory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HairCover {
    Full,
    Half,
    None,
}

impl HairCover {
    /// Whether a haircut node by this name stays visible. The base of the hair always shows, the
    /// top only under a hat that leaves it.
    fn shows(self, node: &str) -> bool {
        let base = node.contains("HairBase") || node == "Base";
        match self {
            Self::Full => base,
            Self::Half => base || !node.contains("Top"),
            Self::None => true,
        }
    }
}

/// The player Hytale gives someone who hasn't made one: its default parts in plain colours.
pub(crate) fn default_skin() -> PlayerSkin {
    PlayerSkin {
        body_characteristic: Some("Default.05".into()),
        haircut: Some("GenericShort.BrownDark".into()),
        eyebrows: Some("Medium.BrownDark".into()),
        eyes: Some("Medium_Eyes.Brown".into()),
        ..PlayerSkin::default()
    }
}

/// Puts `skin` together from `assets`. `None` if the assets have no player body to start from.
pub(crate) fn compose(assets: &mut dyn Assets, skin: &PlayerSkin) -> Option<HytaleCharacter> {
    let catalog = Catalog::load(assets);
    let mut builder = Builder::default();

    let body_choice = Slot::BodyCharacteristic.of(skin).unwrap_or("Default");
    let body_part = catalog
        .part(Slot::BodyCharacteristic, Choice::parse(body_choice, None).id)
        .or_else(|| catalog.default_part(Slot::BodyCharacteristic));
    let body = body_part.map(|part| resolve(&catalog, part, &Choice::parse(body_choice, Some(part)), None));
    let body_model = body.as_ref().map(|body| body.model.as_str()).unwrap_or(PLAYER_MODEL);
    let model: BlockyModel = read_json(assets, &common(body_model))?;
    if model.nodes.is_empty() {
        return None;
    }
    let body_texture = body
        .as_ref()
        .and_then(|body| builder.texture(assets, body.texture.as_deref(), body.gradient.as_deref()))?;
    for node in &model.nodes {
        builder.add_body_node(node, None, Some(body_texture));
    }

    if !builder.nodes.iter().any(|node| node.shape.is_some()) {
        return None;
    }

    // The colours other parts take after when their own entry doesn't say
    let skin_tone = Choice::parse(body_choice, body_part).colour;
    let hair_colour = Slot::Haircut.of(skin).and_then(|value| {
        let id = Choice::parse(value, None).id;
        Choice::parse(value, catalog.part(Slot::Haircut, id)).colour
    });
    let inherited = Inherited { skin_tone, hair_colour };

    // What the chosen parts hide, and how much hair a head accessory leaves showing
    let mut chosen: Vec<(Slot, &CosmeticPart, Choice)> = Vec::new();
    for slot in Slot::ALL.into_iter().skip(1) {
        let value = Slot::of(slot, skin);
        let part = value
            .and_then(|value| catalog.part(slot, Choice::parse(value, None).id))
            .or_else(|| slot.is_essential().then(|| catalog.default_part(slot)).flatten());
        if let Some(part) = part {
            let choice = match value {
                Some(value) if Choice::parse(value, None).id == part.id => Choice::parse(value, Some(part)),
                _ => Choice {
                    id: &part.id,
                    colour: None,
                    variant: None,
                },
            };
            chosen.push((slot, part, choice));
        }
    }
    let hidden: Vec<&str> = chosen
        .iter()
        .flat_map(|(_, part, _)| part.hides_skin_properties.iter().map(String::as_str))
        .collect();
    let hair_cover = chosen
        .iter()
        .find(|(slot, _, _)| *slot == Slot::HeadAccessory)
        .map(|(_, part, _)| match part.head_accessory_type.as_deref() {
            Some("FullyCovering") => HairCover::Full,
            Some("HalfCovering") => HairCover::Half,
            _ => HairCover::None,
        })
        .unwrap_or(HairCover::None);

    for (slot, part, choice) in &chosen {
        if hidden.contains(&slot.name()) {
            continue;
        }
        let cover = if *slot == Slot::Haircut {
            hair_cover
        } else {
            HairCover::None
        };
        // A haircut that covers only part of the head wears its type's generic cut underneath
        if *slot == Slot::Haircut
            && part.requires_generic_haircut
            && let Some(fallback) = part.hair_type.as_ref().and_then(|kind| catalog.haircut_fallbacks.get(kind))
            && let Some(generic) = catalog.part(Slot::Haircut, fallback)
        {
            let generic_choice = Choice {
                id: &generic.id,
                colour: choice.colour,
                variant: None,
            };
            builder.attach(assets, &catalog, *slot, generic, &generic_choice, &inherited, cover);
        }
        builder.attach(assets, &catalog, *slot, part, choice, &inherited, cover);
    }

    let idle = read_json::<BlockyAnimation>(assets, &common(IDLE_ANIMATION))
        .and_then(|animation| builder.animation(&animation));
    Some(HytaleCharacter {
        nodes: builder.nodes.into(),
        textures: builder.textures.into(),
        idle: idle.map(Arc::new),
    })
}

struct Inherited<'a> {
    skin_tone: Option<&'a str>,
    hair_colour: Option<&'a str>,
}

/// Which model and colouring `choice` of `part` comes to. Parts tinted from the skin or hair
/// gradients take the body's or the haircut's colour when their own entry names none.
fn resolve(catalog: &Catalog, part: &CosmeticPart, choice: &Choice, inherited: Option<&Inherited>) -> ResolvedPart {
    let variant = choice.variant.and_then(|variant| part.variants.as_ref()?.get(variant));
    let model = variant
        .and_then(|variant| variant.model.clone())
        .or_else(|| part.model.clone())
        .unwrap_or_default();
    let textures = variant.and_then(|variant| variant.textures.as_ref()).or(part.textures.as_ref());
    let greyscale = variant
        .and_then(|variant| variant.greyscale_texture.clone())
        .or_else(|| part.greyscale_texture.clone());

    // A colour with its own texture is used as it is
    if let Some(colour) = choice.colour
        && let Some(texture) = textures.and_then(|textures| textures.get(colour))
    {
        return ResolvedPart {
            model,
            texture: Some(texture.texture.clone()),
            gradient: None,
        };
    }
    if let Some(greyscale) = greyscale {
        let gradient = part.gradient_set.as_deref().and_then(|set| {
            let colour = choice.colour.or_else(|| match set {
                "Skin" => inherited?.skin_tone,
                "Hair" => inherited?.hair_colour,
                _ => None,
            });
            catalog.gradient(set, colour)
        });
        return ResolvedPart {
            model,
            texture: Some(greyscale),
            gradient,
        };
    }
    // Only ready-coloured textures, and no colour chosen: the first, so it's always the same
    let texture = textures
        .and_then(|textures| textures.iter().min_by(|a, b| a.0.cmp(b.0)))
        .map(|(_, texture)| texture.texture.clone());
    ResolvedPart {
        model,
        texture,
        gradient: None,
    }
}

#[derive(Default)]
struct Builder {
    nodes: Vec<CharacterNode>,
    textures: Vec<CharacterTexture>,
    /// By texture and gradient. `None` for one that couldn't be read.
    texture_ids: HashMap<(String, Option<String>), Option<u16>>,
    /// The player's own bones, by name.
    bones: HashMap<String, u16>,
}

impl Builder {
    fn push(&mut self, node: CharacterNode) -> Option<u16> {
        let index = u16::try_from(self.nodes.len()).ok()?;
        self.nodes.push(node);
        Some(index)
    }

    fn add_body_node(&mut self, node: &BlockyNode, parent: Option<u16>, texture: Option<u16>) {
        let Some(index) = self.push(CharacterNode {
            name: node.name.as_str().into(),
            parent,
            snap_to: None,
            position: node.position.to_array(),
            orientation: node.orientation.to_array(),
            child_origin: node.shape.as_ref().map(|shape| shape.offset.to_array()).unwrap_or_default(),
            shape: texture.and_then(|texture| node.shape.as_ref().and_then(|shape| convert_shape(shape, texture))),
        }) else {
            return;
        };
        self.bones.entry(node.name.clone()).or_insert(index);
        for child in &node.children {
            self.add_body_node(child, Some(index), texture);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn attach(
        &mut self,
        assets: &mut dyn Assets,
        catalog: &Catalog,
        slot: Slot,
        part: &CosmeticPart,
        choice: &Choice,
        inherited: &Inherited,
        cover: HairCover,
    ) {
        let resolved = resolve(catalog, part, choice, Some(inherited));
        if resolved.model.is_empty() {
            return;
        }
        let Some(model) = read_json::<BlockyModel>(assets, &common(&resolved.model)) else {
            log::debug!("Skipping Hytale part {}: its model couldn't be read", part.id);
            return;
        };
        let texture = self.texture(assets, resolved.texture.as_deref(), resolved.gradient.as_deref());
        // The whites of the eyes keep their own colour rather than taking the iris's
        let plain_texture = (slot == Slot::Eyes)
            .then(|| self.texture(assets, resolved.texture.as_deref(), None))
            .flatten();
        let Some(texture) = texture else {
            log::debug!("Skipping Hytale part {}: its texture couldn't be read", part.id);
            return;
        };
        for root in &model.nodes {
            let anchor = self
                .bones
                .get(&root.name)
                .copied()
                .or_else(|| self.nodes.iter().rposition(|node| *node.name == *root.name).map(|index| index as u16));
            let Some(anchor) = anchor else {
                continue;
            };
            for child in &root.children {
                self.add_part_node(
                    child,
                    anchor,
                    &|name| {
                        if plain_texture.is_some() && name.contains("Background") {
                            plain_texture
                        } else {
                            Some(texture)
                        }
                    },
                    cover,
                );
            }
        }
    }

    fn add_part_node(
        &mut self,
        node: &BlockyNode,
        parent: u16,
        texture: &dyn Fn(&str) -> Option<u16>,
        cover: HairCover,
    ) {
        // Blinking, which a standing player isn't doing
        if node.name.contains("Eyelid") {
            return;
        }
        let shape = node.shape.as_ref();
        let visible = shape.is_some_and(|shape| shape.visible && shape.kind != ShapeType::None);
        let piece = shape.and_then(|shape| shape.settings.is_piece).unwrap_or(false);
        let bone = self.bones.get(&node.name).copied();
        let snap_to = bone.filter(|_| piece || !visible);
        let child_origin = match snap_to {
            Some(bone) => self.nodes[bone as usize].child_origin,
            None => shape.map(|shape| shape.offset.to_array()).unwrap_or_default(),
        };
        let shape = shape
            .filter(|_| cover.shows(&node.name))
            .and_then(|shape| texture(&node.name).and_then(|texture| convert_shape(shape, texture)));
        let Some(index) = self.push(CharacterNode {
            name: node.name.as_str().into(),
            parent: Some(parent),
            snap_to,
            position: node.position.to_array(),
            orientation: node.orientation.to_array(),
            child_origin,
            shape,
        }) else {
            return;
        };
        for child in &node.children {
            self.add_part_node(child, index, texture, cover);
        }
    }

    /// Reads, colours and keeps a texture, once per texture and gradient.
    fn texture(&mut self, assets: &mut dyn Assets, path: Option<&str>, gradient: Option<&str>) -> Option<u16> {
        let path = path?;
        let key = (path.to_owned(), gradient.map(str::to_owned));
        if let Some(id) = self.texture_ids.get(&key) {
            return *id;
        }
        let id = load_texture(assets, path, gradient).and_then(|image| {
            let id = u16::try_from(self.textures.len()).ok()?;
            self.textures.push(CharacterTexture {
                width: image.width(),
                height: image.height(),
                rgba: image.into_raw().into(),
            });
            Some(id)
        });
        self.texture_ids.insert(key, id);
        id
    }

    /// The animation's tracks for the nodes it names. A part's node named after a bone, which
    /// hangs off that bone, would turn twice over if it took the bone's track too.
    fn animation(&self, animation: &BlockyAnimation) -> Option<CharacterAnimation> {
        if animation.duration <= 0.0 {
            return None;
        }
        let mut tracks = Vec::new();
        for (index, node) in self.nodes.iter().enumerate() {
            let index = index as u16;
            if node.snap_to.is_some() || self.bones.get(&*node.name).is_some_and(|bone| *bone != index) {
                continue;
            }
            let Some(keys) = animation.node_animations.get(&*node.name) else {
                continue;
            };
            let mut position: Vec<_> = keys.position.iter().map(|key| (key.time, key.delta.to_array())).collect();
            let mut orientation: Vec<_> = keys.orientation.iter().map(|key| (key.time, key.delta.to_array())).collect();
            position.sort_by(|a, b| a.0.total_cmp(&b.0));
            orientation.sort_by(|a, b| a.0.total_cmp(&b.0));
            if !position.is_empty() || !orientation.is_empty() {
                tracks.push(AnimationTrack {
                    node: index,
                    position,
                    orientation,
                });
            }
        }
        Some(CharacterAnimation {
            duration: animation.duration,
            tracks,
        })
    }
}

/// A shape ready to draw, or `None` for one with nothing to show.
fn convert_shape(shape: &BlockyShape, texture: u16) -> Option<CharacterShape> {
    if !shape.visible {
        return None;
    }
    let layout = |face: CharacterFace| {
        shape.texture_layout.get(face_name(face)).map(|layout| FaceTexture {
            offset: [layout.offset.x, layout.offset.y],
            mirror: [layout.mirror.x, layout.mirror.y],
            angle: ((layout.angle / 90.0).round().rem_euclid(4.0) as u16) * 90,
        })
    };
    // A shape with no layout at all is painted from the corner of its texture; one with some
    // faces laid out leaves the rest undrawn
    let unlaid = shape.texture_layout.is_empty().then(FaceTexture::default);
    let (kind, faces) = match shape.kind {
        ShapeType::Box => (CharacterShapeKind::Box, CharacterFace::ALL.map(|face| layout(face).or(unlaid))),
        ShapeType::Quad => {
            let face = match shape.settings.normal.as_deref() {
                Some("+X") => CharacterFace::Right,
                Some("-X") => CharacterFace::Left,
                Some("+Y") => CharacterFace::Top,
                Some("-Y") => CharacterFace::Bottom,
                Some("-Z") => CharacterFace::Back,
                _ => CharacterFace::Front,
            };
            let mut faces = [None; 6];
            faces[face.index()] = layout(face).or_else(|| layout(CharacterFace::Front)).or(unlaid);
            (CharacterShapeKind::Quad(face), faces)
        },
        ShapeType::None => return None,
    };
    if faces.iter().all(Option::is_none) {
        return None;
    }
    let size = shape.settings.size.unwrap_or(schema::hytale_character::Vec3::ONE);
    Some(CharacterShape {
        kind,
        offset: shape.offset.to_array(),
        stretch: shape.stretch.to_array(),
        size: size.to_array(),
        faces,
        double_sided: shape.double_sided,
        unlit: shape.shading_mode.as_deref() == Some("fullbright"),
        texture,
    })
}

fn face_name(face: CharacterFace) -> &'static str {
    match face {
        CharacterFace::Front => "front",
        CharacterFace::Back => "back",
        CharacterFace::Left => "left",
        CharacterFace::Right => "right",
        CharacterFace::Top => "top",
        CharacterFace::Bottom => "bottom",
    }
}

fn common(path: &str) -> String {
    format!("{COMMON_DIR}/{}", path.trim_start_matches('/'))
}

fn read_json<T: serde::de::DeserializeOwned>(assets: &mut dyn Assets, path: &str) -> Option<T> {
    let bytes = assets.read(path)?;
    match serde_json::from_slice(&bytes) {
        Ok(value) => Some(value),
        Err(err) => {
            log::debug!("Couldn't read Hytale asset {path}: {err}");
            None
        },
    }
}

/// A texture from the assets, coloured with `gradient` if given.
fn load_texture(assets: &mut dyn Assets, path: &str, gradient: Option<&str>) -> Option<RgbaImage> {
    let mut image = decode(assets, &common(path))?;
    if let Some(gradient) = gradient.and_then(|gradient| decode(assets, &common(gradient))) {
        tint(&mut image, &gradient_strip(&gradient));
    }
    Some(image)
}

fn decode(assets: &mut dyn Assets, path: &str) -> Option<RgbaImage> {
    let bytes = assets.read(path)?;
    let mut reader = image::ImageReader::with_format(std::io::Cursor::new(bytes), image::ImageFormat::Png);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_TEXTURE_SIDE);
    limits.max_image_height = Some(MAX_TEXTURE_SIDE);
    reader.limits(limits);
    let image = reader.decode().ok()?;
    (image.width() <= MAX_TEXTURE_SIDE && image.height() <= MAX_TEXTURE_SIDE && image.width() > 0 && image.height() > 0)
        .then(|| image.into_rgba8())
}

/// A gradient's colours, dark to light, from the middle row of its strip, stretched to 256.
fn gradient_strip(image: &RgbaImage) -> [[u8; 3]; 256] {
    let row = image.height() / 2;
    std::array::from_fn(|level| {
        let x = (level as u32 * image.width() / 256).min(image.width() - 1);
        let pixel = image.get_pixel(x, row);
        [pixel[0], pixel[1], pixel[2]]
    })
}

/// Colours the grey pixels of `image` by their brightness, as the game does. Pixels with colour
/// of their own, such as a part's printed details, are left as they are.
fn tint(image: &mut RgbaImage, strip: &[[u8; 3]; 256]) {
    for pixel in image.pixels_mut() {
        let [r, g, b, a] = pixel.0;
        if a == 0 || r.max(g).max(b) - r.min(g).min(b) > 1 {
            continue;
        }
        let level = (r as usize + g as usize + b as usize) / 3;
        let [r, g, b] = strip[level];
        pixel.0 = [r, g, b, a];
    }
}

/// The animation-free outline of a character, for tests: its node names in order.
#[cfg(test)]
fn node_names(character: &HytaleCharacter) -> Vec<&str> {
    character.nodes.iter().map(|node| &*node.name).collect()
}

/// Assets held in memory, for tests.
#[cfg(test)]
#[derive(Default)]
pub(crate) struct MemoryAssets(pub BTreeMap<String, Vec<u8>>);

#[cfg(test)]
impl Assets for MemoryAssets {
    fn read(&mut self, path: &str) -> Option<Vec<u8>> {
        self.0.get(path).cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(width: u32, height: u32, pixel: impl Fn(u32, u32) -> [u8; 4]) -> Vec<u8> {
        let image = RgbaImage::from_fn(width, height, |x, y| image::Rgba(pixel(x, y)));
        let mut bytes = std::io::Cursor::new(Vec::new());
        image.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
        bytes.into_inner()
    }

    /// A body with a head, a default face, a haircut with a top and a base, a hat that half
    /// covers it, and earrings the hat hides.
    fn fixture() -> MemoryAssets {
        let mut assets = MemoryAssets::default();
        let mut put = |path: &str, json: &str| {
            assets.0.insert(path.to_owned(), json.as_bytes().to_vec());
        };
        put(
            "Common/Characters/Player.blockymodel",
            r#"{"nodes":[{"name":"Origin","children":[
            {"name":"Pelvis","position":{"x":0,"y":40,"z":0},"shape":{"type":"box","offset":{"x":0,"y":6,"z":0},
                "settings":{"size":{"x":26,"y":12,"z":18}},"textureLayout":{"front":{"offset":{"x":0,"y":0}}}},
             "children":[{"name":"Head","position":{"x":0,"y":8,"z":0},"shape":{"type":"box","offset":{"x":0,"y":14,"z":0},
                "settings":{"size":{"x":28,"y":28,"z":28}},"textureLayout":{"back":{"offset":{"x":0,"y":0}}}},
             "children":[{"name":"Hat-Attachment","position":{"x":0,"y":14,"z":0}}]}]}]}]}"#,
        );
        put(
            "Cosmetics/CharacterCreator/BodyCharacteristics.json",
            r#"[{"Id":"Default",
            "Model":"Characters/Player.blockymodel","GradientSet":"Skin","GreyscaleTexture":"Characters/Body.png","IsDefaultAsset":true}]"#,
        );
        put(
            "Cosmetics/CharacterCreator/Faces.json",
            r#"[{"Id":"Face_Neutral","Model":"Characters/Face.blockymodel",
            "GradientSet":"Skin","GreyscaleTexture":"Characters/Body.png","IsDefaultAsset":true}]"#,
        );
        put(
            "Common/Characters/Face.blockymodel",
            r#"{"nodes":[{"name":"Head","shape":{"type":"none","settings":{"isPiece":true}},
            "children":[{"name":"Face","position":{"x":0,"y":0,"z":14},"shape":{"type":"quad","settings":{"size":{"x":28,"y":28},"normal":"+Z"},
              "textureLayout":{"front":{"offset":{"x":0,"y":0}}},"doubleSided":true}},
             {"name":"L-Eyelid-Top","shape":{"type":"quad","settings":{"size":{"x":4,"y":4}}}}]}]}"#,
        );
        put(
            "Cosmetics/CharacterCreator/Haircuts.json",
            r#"[
            {"Id":"Puffs","Model":"Characters/Puffs.blockymodel","GradientSet":"Hair","GreyscaleTexture":"Characters/Hair.png",
             "HairType":"Short","RequiresGenericHaircut":true},
            {"Id":"GenericShort","Model":"Characters/Generic.blockymodel","GradientSet":"Hair","GreyscaleTexture":"Characters/Hair.png",
             "HairType":"Short"}]"#,
        );
        put("Cosmetics/CharacterCreator/HaircutFallbacks.json", r#"{"Short":"GenericShort"}"#);
        put(
            "Common/Characters/Puffs.blockymodel",
            r#"{"nodes":[{"name":"Head","children":[
            {"name":"Top_L","position":{"x":-8,"y":20,"z":0},"shape":{"type":"box","settings":{"size":{"x":6,"y":6,"z":6}}}},
            {"name":"Side_L","position":{"x":-15,"y":10,"z":0},"shape":{"type":"box","settings":{"size":{"x":2,"y":8,"z":6}}}}]}]}"#,
        );
        put(
            "Common/Characters/Generic.blockymodel",
            r#"{"nodes":[{"name":"Head","children":[
            {"name":"HairBase","position":{"x":0,"y":15,"z":0},"shape":{"type":"box","settings":{"size":{"x":29,"y":4,"z":29}}}}]}]}"#,
        );
        put(
            "Cosmetics/CharacterCreator/HeadAccessory.json",
            r#"[{"Id":"Cap","Model":"Characters/Cap.blockymodel",
            "GradientSet":"Colored_Cotton","GreyscaleTexture":"Characters/Hair.png","HeadAccessoryType":"HalfCovering",
            "HidesSkinProperties":["EarAccessory"]}]"#,
        );
        put(
            "Common/Characters/Cap.blockymodel",
            r#"{"nodes":[{"name":"Hat-Attachment","children":[
            {"name":"Brim","position":{"x":0,"y":1,"z":4},"shape":{"type":"box","settings":{"size":{"x":30,"y":2,"z":36}}}}]}]}"#,
        );
        put(
            "Cosmetics/CharacterCreator/EarAccessory.json",
            r#"[{"Id":"Hoops","Model":"Characters/Cap.blockymodel",
            "GreyscaleTexture":"Characters/Hair.png"}]"#,
        );
        put(
            "Cosmetics/CharacterCreator/GradientSets.json",
            r#"[
            {"Id":"Skin","Gradients":{"05":{"Texture":"TintGradients/Skin/05.png"},"10":{"Texture":"TintGradients/Skin/10.png"}}},
            {"Id":"Hair","Gradients":{"Black":{"Texture":"TintGradients/Hair/Black.png"}}},
            {"Id":"Colored_Cotton","Gradients":{"Red":{"Texture":"TintGradients/Cotton/Red.png"}}}]"#,
        );
        put(
            "Common/Characters/Animations/Default/Idle.blockyanim",
            r#"{"duration":60,"nodeAnimations":{
            "Head":{"orientation":[{"time":30,"delta":{"x":0.1,"y":0,"z":0,"w":0.995}},{"time":0,"delta":{"x":0,"y":0,"z":0,"w":1}}]},
            "Pelvis":{"position":[{"time":0,"delta":{"x":0,"y":-1,"z":0}}]}}}"#,
        );

        // A grey level on the left, a red detail on the right
        assets.0.insert(
            "Common/Characters/Body.png".into(),
            png(64, 64, |x, _| if x < 32 { [128, 128, 128, 255] } else { [200, 0, 0, 255] }),
        );
        assets
            .0
            .insert("Common/Characters/Hair.png".into(), png(32, 32, |_, _| [255, 255, 255, 255]));
        assets
            .0
            .insert("Common/TintGradients/Skin/05.png".into(), png(256, 16, |x, _| [x as u8, 50, 0, 255]));
        assets
            .0
            .insert("Common/TintGradients/Skin/10.png".into(), png(256, 16, |x, _| [0, x as u8, 99, 255]));
        assets
            .0
            .insert("Common/TintGradients/Hair/Black.png".into(), png(256, 16, |_, _| [10, 10, 10, 255]));
        assets
            .0
            .insert("Common/TintGradients/Cotton/Red.png".into(), png(256, 16, |_, _| [220, 0, 0, 255]));
        assets
    }

    fn skin(json: &str) -> PlayerSkin {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn the_body_takes_the_skin_tone_and_keeps_its_details() {
        let character = compose(&mut fixture(), &skin(r#"{"bodyCharacteristic":"Default.10"}"#)).unwrap();
        let pelvis = character.nodes.iter().find(|node| &*node.name == "Pelvis").unwrap();
        let texture = &character.textures[pelvis.shape.as_ref().unwrap().texture as usize];
        // Grey 128 looked up in the "10" strip, and the red detail untouched
        assert_eq!(&texture.rgba[..4], &[0, 128, 99, 255]);
        let right = (32 * 4) as usize;
        assert_eq!(&texture.rgba[right..right + 4], &[200, 0, 0, 255]);
    }

    #[test]
    fn the_face_hangs_off_the_head_and_takes_the_skin_tone() {
        let character = compose(&mut fixture(), &skin(r#"{"bodyCharacteristic":"Default.10"}"#)).unwrap();
        let names = node_names(&character);
        let head = names.iter().position(|name| *name == "Head").unwrap() as u16;
        let face = character.nodes.iter().find(|node| &*node.name == "Face").unwrap();
        assert_eq!(face.parent, Some(head));
        assert_eq!(face.snap_to, None);
        let shape = face.shape.as_ref().unwrap();
        assert_eq!(shape.kind, CharacterShapeKind::Quad(CharacterFace::Front));
        assert!(shape.double_sided);
        // The default face uses the same texture and tone as the body
        let pelvis = character.nodes.iter().find(|node| &*node.name == "Pelvis").unwrap();
        assert_eq!(shape.texture, pelvis.shape.as_ref().unwrap().texture);
        // Eyelids are for blinking
        assert!(!names.contains(&"L-Eyelid-Top"));
    }

    #[test]
    fn a_partial_haircut_wears_the_generic_cut_and_a_hat_hides_its_top() {
        let character = compose(
            &mut fixture(),
            &skin(r#"{"haircut":"Puffs.Black","headAccessory":"Cap.Red","earAccessory":"Hoops"}"#),
        )
        .unwrap();
        let shown = |name: &str| character.nodes.iter().any(|node| &*node.name == name && node.shape.is_some());
        assert!(shown("HairBase"), "the generic cut is underneath");
        assert!(shown("Side_L"), "the sides show under a half-covering hat");
        assert!(!shown("Top_L"), "the top is under the hat");
        assert!(shown("Brim"));
        // The hat hides the earrings, which would otherwise be a second brim
        assert_eq!(character.nodes.iter().filter(|node| &*node.name == "Brim").count(), 1);
        let brim = character.nodes.iter().find(|node| &*node.name == "Brim").unwrap();
        let attachment = node_names(&character).iter().position(|name| *name == "Hat-Attachment").unwrap();
        assert_eq!(brim.parent, Some(attachment as u16));
        // The hair takes the haircut's colour
        let hair = character.nodes.iter().find(|node| &*node.name == "HairBase").unwrap();
        assert_eq!(
            &character.textures[hair.shape.as_ref().unwrap().texture as usize].rgba[..4],
            &[10, 10, 10, 255]
        );
    }

    #[test]
    fn unknown_parts_fall_back_or_are_left_off() {
        let character = compose(
            &mut fixture(),
            &skin(r#"{"bodyCharacteristic":"Gone.99","face":"Gone","haircut":"Gone.Black","cape":"Gone"}"#),
        )
        .unwrap();
        let names = node_names(&character);
        assert!(names.contains(&"Face"), "a face is essential, so the default stands in");
        assert!(!names.contains(&"HairBase"), "a haircut isn't, so it's left off");
        // The default body stands in too, and a skin tone that doesn't exist falls back to the
        // first, "05"
        let pelvis = character.nodes.iter().find(|node| &*node.name == "Pelvis").unwrap();
        assert_eq!(
            &character.textures[pelvis.shape.as_ref().unwrap().texture as usize].rgba[..4],
            &[128, 50, 0, 255]
        );
    }

    #[test]
    fn pieces_snap_to_their_bones() {
        let mut assets = fixture();
        assets.0.insert(
            "Common/Characters/Face.blockymodel".into(),
            br#"{"nodes":[{"name":"Pelvis","children":[{"name":"Head","position":{"x":5,"y":5,"z":5},
                "shape":{"type":"none","settings":{"isPiece":true}},
                "children":[{"name":"Face","shape":{"type":"quad","settings":{"size":{"x":2,"y":2}}}}]}]}]}"#
                .to_vec(),
        );
        let character = compose(&mut assets, &PlayerSkin::default()).unwrap();
        let names = node_names(&character);
        let head = names.iter().position(|name| *name == "Head").unwrap();
        let piece = names.iter().rposition(|name| *name == "Head").unwrap();
        assert_ne!(head, piece);
        assert_eq!(character.nodes[piece].snap_to, Some(head as u16));
        assert_eq!(character.nodes[piece].child_origin, character.nodes[head].child_origin);
        let face = character.nodes.iter().find(|node| &*node.name == "Face").unwrap();
        assert_eq!(face.parent, Some(piece as u16));
    }

    #[test]
    fn the_idle_animation_is_kept_for_the_nodes_it_names() {
        let character = compose(&mut fixture(), &default_skin()).unwrap();
        let idle = character.idle.clone().unwrap();
        assert_eq!(idle.duration, 60.0);
        let names = node_names(&character);
        let head = idle.tracks.iter().find(|track| names[track.node as usize] == "Head").unwrap();
        // Sorted by time
        assert_eq!(head.orientation[0].0, 0.0);
        assert_eq!(head.orientation[1].0, 30.0);
        assert!(
            idle.tracks
                .iter()
                .any(|track| names[track.node as usize] == "Pelvis" && track.position.len() == 1)
        );
        // Only the bone itself, not the face's stand-in for it
        assert_eq!(idle.tracks.iter().filter(|track| names[track.node as usize] == "Head").count(), 1);
    }

    #[test]
    fn faces_without_a_layout_are_left_undrawn() {
        let character = compose(&mut fixture(), &default_skin()).unwrap();
        let head = character.nodes.iter().find(|node| &*node.name == "Head").unwrap();
        let faces = &head.shape.as_ref().unwrap().faces;
        assert!(faces[CharacterFace::Back.index()].is_some());
        assert!(faces[CharacterFace::Front.index()].is_none(), "the face covers the front");
    }

    #[test]
    fn no_body_no_character() {
        let mut assets = fixture();
        assets.0.remove("Common/Characters/Body.png");
        assert!(compose(&mut assets, &default_skin()).is_none());
        let mut assets = fixture();
        assets.0.remove("Common/Characters/Player.blockymodel");
        assert!(compose(&mut assets, &default_skin()).is_none());
    }
}
