use image::{GenericImageView, ImageFormat, Pixel, RgbaImage};
use schema::minecraft_profile::SkinVariant;

use crate::{cape::CapeTextures, ears};

#[derive(Clone, Copy, Debug)]
struct V3 {
    x: f64,
    y: f64,
    z: f64,
}

impl V3 {
    const fn new(x: f64, y: f64, z: f64) -> Self {
        Self { x, y, z }
    }

    fn dot(&self, other: V3) -> f64 {
        self.x * other.x + self.y * other.y + self.z * other.z
    }
}

/// 3×3 rotation matrix stored as rows.
struct Mat3([[f64; 3]; 3]);

impl Mat3 {
    fn rotation_yx(ry: f64, rx: f64) -> Self {
        let (sy, cy) = ry.sin_cos();
        let (sx, cx) = rx.sin_cos();
        Self([[cy, 0.0, sy], [sx * sy, cx, -sx * cy], [-cx * sy, sx, cx * cy]])
    }

    fn rotation_x(rx: f64) -> Self {
        let (sx, cx) = rx.sin_cos();
        Self([[1.0, 0.0, 0.0], [0.0, cx, -sx], [0.0, sx, cx]])
    }

    fn rotation_y(ry: f64) -> Self {
        let (sy, cy) = ry.sin_cos();
        Self([[cy, 0.0, sy], [0.0, 1.0, 0.0], [-sy, 0.0, cy]])
    }

    fn rotation_z(rz: f64) -> Self {
        let (sz, cz) = rz.sin_cos();
        Self([[cz, -sz, 0.0], [sz, cz, 0.0], [0.0, 0.0, 1.0]])
    }

    /// `self` applied after `other`.
    fn then_after(&self, other: &Mat3) -> Mat3 {
        let a = &self.0;
        let b = &other.0;
        let mut out = [[0.0; 3]; 3];
        for row in 0..3 {
            for col in 0..3 {
                out[row][col] = a[row][0] * b[0][col] + a[row][1] * b[1][col] + a[row][2] * b[2][col];
            }
        }
        Mat3(out)
    }

    fn transform(&self, v: V3) -> V3 {
        let r = &self.0;
        V3 {
            x: r[0][0] * v.x + r[0][1] * v.y + r[0][2] * v.z,
            y: r[1][0] * v.x + r[1][1] * v.y + r[1][2] * v.z,
            z: r[2][0] * v.x + r[2][1] * v.y + r[2][2] * v.z,
        }
    }

    fn transform_with_offset(&self, v: V3, o: V3) -> V3 {
        let r = &self.0;
        let x = v.x - o.x;
        let y = v.y - o.y;
        let z = v.z - o.z;
        V3 {
            x: r[0][0] * x + r[0][1] * y + r[0][2] * z + o.x,
            y: r[1][0] * x + r[1][1] * y + r[1][2] * z + o.y,
            z: r[2][0] * x + r[2][1] * y + r[2][2] * z + o.z,
        }
    }
}

#[derive(serde::Deserialize, serde::Serialize, Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum BodyPartType {
    Head,
    Body,
    RightArm,
    LeftArm,
    RightLeg,
    LeftLeg,
    HeadOverlay,
    BodyOverlay,
    RightArmOverlay,
    LeftArmOverlay,
    RightLegOverlay,
    LeftLegOverlay,
    Cape,
    /// Worn over a cape, which only those made with Pandora have.
    CapeOverlay,
    /// The wings, which are on the cape's picture as well and worn instead of it.
    Elytra,
    ElytraOverlay,
    /// The two on top of the head, which have a picture of their own.
    Ears,
    /// The name floating over the head. Flat, and drawn from both sides, so it turns with the
    /// player and reads backwards from behind.
    Nameplate,
}

impl BodyPartType {
    /// The parts of the body itself, each paired with the overlay worn over it.
    pub const LIMBS: [(Self, Self); 6] = [
        (Self::Head, Self::HeadOverlay),
        (Self::Body, Self::BodyOverlay),
        (Self::RightArm, Self::RightArmOverlay),
        (Self::LeftArm, Self::LeftArmOverlay),
        (Self::RightLeg, Self::RightLegOverlay),
        (Self::LeftLeg, Self::LeftLegOverlay),
    ];

    /// Whether this is part of the body itself, rather than something worn over it.
    pub fn is_base(self) -> bool {
        Self::LIMBS.iter().any(|(base, _)| *base == self)
    }

    pub fn is_overlay(self) -> bool {
        Self::LIMBS.iter().any(|(_, overlay)| *overlay == self)
    }

    /// Whether this is drawn from the cape's picture, rather than the skin's.
    pub const fn is_cape(self) -> bool {
        matches!(self, Self::Cape | Self::CapeOverlay | Self::Elytra | Self::ElytraOverlay)
    }

    /// Whether this is drawn from the picture of the cape's overlay.
    pub const fn is_cape_overlay(self) -> bool {
        matches!(self, Self::CapeOverlay | Self::ElytraOverlay)
    }

    /// Whether this hangs from the neck and swings, as capes do but wings don't.
    const fn hangs(self) -> bool {
        matches!(self, Self::Cape | Self::CapeOverlay)
    }

    /// The same part on the player's other side; the head and body are their own.
    pub const fn mirrored(self) -> Self {
        match self {
            Self::RightArm => Self::LeftArm,
            Self::LeftArm => Self::RightArm,
            Self::RightLeg => Self::LeftLeg,
            Self::LeftLeg => Self::RightLeg,
            Self::RightArmOverlay => Self::LeftArmOverlay,
            Self::LeftArmOverlay => Self::RightArmOverlay,
            Self::RightLegOverlay => Self::LeftLegOverlay,
            Self::LeftLegOverlay => Self::RightLegOverlay,
            other => other,
        }
    }

    /// How much larger than its picture this is drawn, on every side.
    const fn inflate(self) -> V3 {
        let evenly = match self {
            Self::HeadOverlay
            | Self::RightArmOverlay
            | Self::LeftArmOverlay
            | Self::RightLegOverlay
            | Self::LeftLegOverlay
            | Self::CapeOverlay => 0.25,
            Self::BodyOverlay => 0.24,
            Self::Elytra => 1.0,
            Self::ElytraOverlay => 1.25,
            Self::Ears => return V3::new(1.0, 1.0, 0.2),
            _ => 0.0,
        };
        V3::new(evenly, evenly, evenly)
    }

    pub const fn allow_transparency(self) -> bool {
        match self {
            Self::HeadOverlay
            | Self::RightArmOverlay
            | Self::LeftArmOverlay
            | Self::RightLegOverlay
            | Self::LeftLegOverlay
            | Self::BodyOverlay
            | Self::CapeOverlay
            | Self::Elytra
            | Self::ElytraOverlay
            | Self::Ears
            | Self::Nameplate => true,
            _ => false,
        }
    }

    pub const fn sway_time_mult(self) -> f64 {
        if self.hangs() { 1.0 } else { 4.0 }
    }

    pub const fn sway_strength(self) -> f64 {
        match self {
            Self::RightArm | Self::RightArmOverlay | Self::LeftLeg | Self::LeftLegOverlay => 1.0,
            Self::LeftArm | Self::LeftArmOverlay | Self::RightLeg | Self::RightLegOverlay => -1.0,
            Self::Cape | Self::CapeOverlay => 0.25,
            _ => 0.0,
        }
    }

    pub const fn pitch_offset(self) -> f64 {
        if self.hangs() { 18.75_f64.to_radians() } else { 0.0 }
    }
}

/// A standing pose layered over the model, so it can be animated while idle.
///
/// The default is the model's usual pose, so callers that don't animate pass that.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct IdlePose {
    /// Degrees the head is tilted back; positive looks up.
    pub head_pitch: f64,
    /// Degrees the head is turned; positive turns it to the player's left.
    pub head_yaw: f64,
    /// Degrees each arm hangs out from the body.
    pub arm_roll: f64,
    /// Degrees the right arm swings forward, and the left arm back.
    pub arm_swing: f64,
    /// How far the chest has risen, in skin pixels. The head, arms and cape rise with it while
    /// the legs stay put, so the body stretches rather than leaving a gap at the hips.
    pub breath: f64,
}

impl IdlePose {
    /// Moves a vertex of `part` into this pose. Returns the rotation the part's normals need.
    fn transform(&self, part: BodyPartType, vert: V3) -> V3 {
        match self.part_transform(part) {
            PartTransform::None => vert,
            PartTransform::Rotate { rotation, pivot } => {
                let mut v = rotation.transform_with_offset(vert, pivot);
                v.y += self.breath;
                v
            },
            PartTransform::Stretch { bottom, height } => {
                V3::new(vert.x, bottom + (vert.y - bottom) * (height + self.breath) / height, vert.z)
            },
            PartTransform::Rise => V3::new(vert.x, vert.y + self.breath, vert.z),
        }
    }

    fn part_transform(&self, part: BodyPartType) -> PartTransform {
        use BodyPartType::*;
        match part {
            Head | HeadOverlay | Ears => {
                // Pitch in the head's own frame, then turn it, so looking up stays looking up
                // whichever way the head is facing
                let rotation = Mat3::rotation_y(self.head_yaw.to_radians())
                    .then_after(&Mat3::rotation_x(-self.head_pitch.to_radians()));
                PartTransform::Rotate {
                    rotation,
                    pivot: V3::new(0.0, 8.0, 0.0),
                }
            },
            RightArm | RightArmOverlay => PartTransform::Rotate {
                rotation: Mat3::rotation_z(-self.arm_roll.to_radians())
                    .then_after(&Mat3::rotation_x(-self.arm_swing.to_radians())),
                pivot: V3::new(-5.0, 6.0, 0.0),
            },
            LeftArm | LeftArmOverlay => PartTransform::Rotate {
                rotation: Mat3::rotation_z(self.arm_roll.to_radians())
                    .then_after(&Mat3::rotation_x(self.arm_swing.to_radians())),
                pivot: V3::new(5.0, 6.0, 0.0),
            },
            Body | BodyOverlay => PartTransform::Stretch {
                bottom: -4.0,
                height: 12.0,
            },
            Cape | CapeOverlay | Elytra | ElytraOverlay | Nameplate => PartTransform::Rise,
            RightLeg | LeftLeg | RightLegOverlay | LeftLegOverlay => PartTransform::None,
        }
    }

    fn normal_rotation(&self, part: BodyPartType) -> Option<Mat3> {
        match self.part_transform(part) {
            PartTransform::Rotate { rotation, .. } => Some(rotation),
            _ => None,
        }
    }
}

enum PartTransform {
    None,
    Rotate {
        rotation: Mat3,
        pivot: V3,
    },
    Stretch {
        bottom: f64,
        height: f64,
    },
    Rise,
}

struct BodyPartDef {
    min: V3,
    max: V3,
    pivot: Option<V3>,
    tx: f64,
    ty: f64,
    flip_x: bool,
    part_type: BodyPartType,
}

impl BodyPartDef {
    pub const fn to_quads(&self, see_through: bool) -> [Quad; 6] {
        let inflate = self.part_type.inflate();
        let allow_transparency = see_through || self.part_type.allow_transparency();

        let w = self.max.x - self.min.x;
        let h = self.max.y - self.min.y;
        let d = self.max.z - self.min.z;
        let x0 = self.min.x - inflate.x;
        let y0 = self.min.y - inflate.y;
        let z0 = self.min.z - inflate.z;
        let x1 = self.max.x + inflate.x;
        let y1 = self.max.y + inflate.y;
        let z1 = self.max.z + inflate.z;
        let tx = self.tx;
        let ty = self.ty;
        let flip_x = self.flip_x;
        // The game turns capes around to hang them on the back
        let flip_z = self.part_type.hangs();

        let mut quads = [
            // Front face (+Z) – texture region at (tx+d, ty+d) size w×h
            Quad {
                verts: [
                    V3::new(x0, y1, z1),
                    V3::new(x1, y1, z1),
                    V3::new(x1, y0, z1),
                    V3::new(x0, y0, z1),
                ],
                uvs: [
                    (tx + d, ty + d),
                    (tx + d + w, ty + d),
                    (tx + d + w, ty + d + h),
                    (tx + d, ty + d + h),
                ],
                normal: V3::new(0.0, 0.0, 1.0),
                allow_transparency,
            }
            .flip_uv_horz(flip_x),
            // Back face (-Z) – texture at (tx+2d+w, ty+d) size w×h
            Quad {
                verts: [
                    V3::new(x1, y1, z0),
                    V3::new(x0, y1, z0),
                    V3::new(x0, y0, z0),
                    V3::new(x1, y0, z0),
                ],
                uvs: [
                    (tx + 2.0 * d + w, ty + d),
                    (tx + 2.0 * d + 2.0 * w, ty + d),
                    (tx + 2.0 * d + 2.0 * w, ty + d + h),
                    (tx + 2.0 * d + w, ty + d + h),
                ],
                normal: V3::new(0.0, 0.0, -1.0),
                allow_transparency,
            }
            .flip_uv_horz(flip_x),
            // Right face (-X, player's right) – texture at (tx, ty+d) size d×h
            Quad {
                verts: [
                    V3::new(x0, y1, z1),
                    V3::new(x0, y1, z0),
                    V3::new(x0, y0, z0),
                    V3::new(x0, y0, z1),
                ],
                uvs: [(tx + d, ty + d), (tx, ty + d), (tx, ty + d + h), (tx + d, ty + d + h)],
                normal: V3::new(-1.0, 0.0, 0.0),
                allow_transparency,
            }
            .flip_uv_horz(flip_x),
            // Left face (+X, player's left) – texture at (tx+d+w, ty+d) size d×h
            Quad {
                verts: [
                    V3::new(x1, y1, z0),
                    V3::new(x1, y1, z1),
                    V3::new(x1, y0, z1),
                    V3::new(x1, y0, z0),
                ],
                uvs: [
                    (tx + 2.0 * d + w, ty + d),
                    (tx + d + w, ty + d),
                    (tx + d + w, ty + d + h),
                    (tx + 2.0 * d + w, ty + d + h),
                ],
                normal: V3::new(1.0, 0.0, 0.0),
                allow_transparency,
            }
            .flip_uv_horz(flip_x),
            // Top face (+Y) – texture at (tx+d, ty) size w×d
            Quad {
                verts: [
                    V3::new(x0, y1, z0),
                    V3::new(x1, y1, z0),
                    V3::new(x1, y1, z1),
                    V3::new(x0, y1, z1),
                ],
                uvs: [(tx + d, ty), (tx + d + w, ty), (tx + d + w, ty + d), (tx + d, ty + d)],
                normal: V3::new(0.0, 1.0, 0.0),
                allow_transparency,
            }
            .flip_uv_horz(flip_x != flip_z)
            .flip_uv_vert(flip_z),
            // Bottom face (-Y) – texture at (tx+d+w, ty) size w×d
            Quad {
                verts: [
                    V3::new(x1, y0, z0),
                    V3::new(x0, y0, z0),
                    V3::new(x0, y0, z1),
                    V3::new(x1, y0, z1),
                ],
                uvs: [
                    (tx + d + 2.0 * w, ty),
                    (tx + d + w, ty),
                    (tx + d + w, ty + d),
                    (tx + d + 2.0 * w, ty + d),
                ],
                normal: V3::new(0.0, -1.0, 0.0),
                allow_transparency,
            }
            .flip_uv_horz(flip_x != flip_z)
            .flip_uv_vert(flip_z),
        ];

        // Mirroring and turning around both have the sides trade places, so together they don't
        if flip_x != flip_z {
            unsafe {
                std::ptr::swap(&raw mut quads[2].uvs, &raw mut quads[3].uvs);
            }
        }
        if flip_z {
            unsafe {
                std::ptr::swap(&raw mut quads[0].uvs, &raw mut quads[1].uvs);
            }
        }

        quads
    }

    /// How a wing of the elytra is spread while standing, around where it's fastened.
    fn wing_rotation(&self) -> Option<(Mat3, V3)> {
        let is_wing = self.part_type.is_cape() && !self.part_type.hangs();
        is_wing.then(|| {
            let left = if self.flip_x { -1.0 } else { 1.0 };
            let spread = Mat3::rotation_z(left * WING_SPREAD).then_after(&Mat3::rotation_x(WING_SPREAD));
            (spread, V3::new(left * 5.0, 8.0, -2.0))
        })
    }

    fn add_projected_quads(
        &self,
        projected_quads: &mut Vec<ProjectedQuad>,
        rot: &Mat3,
        light0: V3,
        light1: V3,
        sway_progress: f64,
        pose: &IdlePose,
        see_through: bool,
    ) {
        let mut quads = self.to_quads(see_through);
        let sway_strength = self.part_type.sway_strength();
        let sway_time_mult = self.part_type.sway_time_mult();
        let pitch_offset = self.part_type.pitch_offset();

        let pitch =
            -15.0_f64.to_radians() * sway_strength * (sway_progress * std::f64::consts::TAU * sway_time_mult).sin()
                + pitch_offset;

        if pitch != 0.0 {
            let transform = Mat3::rotation_x(pitch);
            for quad in &mut quads {
                let pivot = self.pivot.unwrap_or_else(|| {
                    V3::new(
                        self.min.x / 2.0 + self.max.x / 2.0,
                        self.min.y / 2.0 + self.max.y / 2.0,
                        self.min.z / 2.0 + self.max.z / 2.0,
                    )
                });
                for vert in &mut quad.verts {
                    *vert = transform.transform_with_offset(*vert, pivot);
                }
                quad.normal = transform.transform(quad.normal);
            }
        }

        if let Some((rotation, pivot)) = self.wing_rotation() {
            for quad in &mut quads {
                for vert in &mut quad.verts {
                    *vert = rotation.transform_with_offset(*vert, pivot);
                }
                quad.normal = rotation.transform(quad.normal);
            }
        }

        if *pose != IdlePose::default() {
            let normal_rotation = pose.normal_rotation(self.part_type);
            for quad in &mut quads {
                for vert in &mut quad.verts {
                    *vert = pose.transform(self.part_type, *vert);
                }
                if let Some(rotation) = &normal_rotation {
                    quad.normal = rotation.transform(quad.normal);
                }
            }
        }

        for quad in &quads {
            let mut rn = rot.transform(quad.normal);

            if rn.z <= 0.0 {
                if !quad.allow_transparency {
                    // Cull back facing quads
                    continue;
                } else {
                    // Flip for correct lighting
                    rn.x *= -1.0;
                    rn.y *= -1.0;
                    rn.z *= -1.0;
                }
            }

            let dot0 = rn.dot(light0).clamp(0.0, 1.0);
            let dot1 = rn.dot(light1).clamp(0.0, 1.0);
            let accum = ((dot0 + dot1).min(1.0) * 0.4 + 0.6).clamp(0.0, 1.0);
            let shade = (accum * 255.0) as u8;

            // Transform vertices
            let mut screen_verts = [V3::new(0.0, 0.0, 0.0); 4];
            let mut avg_z = 0.0;
            for (j, v) in quad.verts.iter().enumerate() {
                let mut rv = rot.transform(*v);
                rv.y *= -1.0; // flip for screenspace (y down)
                screen_verts[j] = rv;
                avg_z += rv.z;
            }
            avg_z /= 4.0;

            projected_quads.push(ProjectedQuad {
                verts: screen_verts,
                uvs: quad.uvs,
                avg_z,
                allow_transparency: quad.allow_transparency,
                shade,
                part_type: self.part_type,
            });
        }
    }
}

const WING_SPREAD: f64 = 0.261_799_4;

static PLAYER_MODEL: &'static [BodyPartDef] = &[
    // Head
    BodyPartDef {
        min: V3::new(-4.0, 8.0, -4.0),
        max: V3::new(4.0, 16.0, 4.0),
        pivot: None,
        tx: 0.0,
        ty: 0.0,
        flip_x: false,
        part_type: BodyPartType::Head,
    },
    // Body
    BodyPartDef {
        min: V3::new(-4.0, -4.0, -2.0),
        max: V3::new(4.0, 8.0, 2.0),
        pivot: None,
        tx: 16.0,
        ty: 16.0,
        flip_x: false,
        part_type: BodyPartType::Body,
    },
    // Right Arm
    BodyPartDef {
        min: V3::new(-8.0, -4.0, -2.0),
        max: V3::new(-4.0, 8.0, 2.0),
        pivot: Some(V3::new(-4.0, 8.0, 0.0)),
        tx: 40.0,
        ty: 16.0,
        flip_x: false,
        part_type: BodyPartType::RightArm,
    },
    // Left Arm
    BodyPartDef {
        min: V3::new(4.0, -4.0, -2.0),
        max: V3::new(8.0, 8.0, 2.0),
        pivot: Some(V3::new(4.0, 8.0, 0.0)),
        tx: 32.0,
        ty: 48.0,
        flip_x: false,
        part_type: BodyPartType::LeftArm,
    },
    // Right Leg
    BodyPartDef {
        min: V3::new(-4.0, -16.0, -2.0),
        max: V3::new(0.0, -4.0, 2.0),
        pivot: Some(V3::new(-2.0, -4.0, 0.0)),
        tx: 0.0,
        ty: 16.0,
        flip_x: false,
        part_type: BodyPartType::RightLeg,
    },
    // Left Leg
    BodyPartDef {
        min: V3::new(0.0, -16.0, -2.0),
        max: V3::new(4.0, -4.0, 2.0),
        pivot: Some(V3::new(2.0, -4.0, 0.0)),
        tx: 16.0,
        ty: 48.0,
        flip_x: false,
        part_type: BodyPartType::LeftLeg,
    },
    // Head overlay (hat)
    BodyPartDef {
        min: V3::new(-4.0, 8.0, -4.0),
        max: V3::new(4.0, 16.0, 4.0),
        pivot: None,
        tx: 32.0,
        ty: 0.0,
        flip_x: false,
        part_type: BodyPartType::HeadOverlay,
    },
    // Body overlay
    BodyPartDef {
        min: V3::new(-4.0, -4.0, -2.0),
        max: V3::new(4.0, 8.0, 2.0),
        pivot: None,
        tx: 16.0,
        ty: 32.0,
        flip_x: false,
        part_type: BodyPartType::BodyOverlay,
    },
    // Right Arm overlay
    BodyPartDef {
        min: V3::new(-8.0, -4.0, -2.0),
        max: V3::new(-4.0, 8.0, 2.0),
        pivot: Some(V3::new(-4.0, 8.0, 0.0)),
        tx: 40.0,
        ty: 32.0,
        flip_x: false,
        part_type: BodyPartType::RightArmOverlay,
    },
    // Left Arm overlay
    BodyPartDef {
        min: V3::new(4.0, -4.0, -2.0),
        max: V3::new(8.0, 8.0, 2.0),
        pivot: Some(V3::new(4.0, 8.0, 0.0)),
        tx: 48.0,
        ty: 48.0,
        flip_x: false,
        part_type: BodyPartType::LeftArmOverlay,
    },
    // Right Leg overlay
    BodyPartDef {
        min: V3::new(-4.0, -16.0, -2.0),
        max: V3::new(0.0, -4.0, 2.0),
        pivot: Some(V3::new(-2.0, -4.0, 0.0)),
        tx: 0.0,
        ty: 32.0,
        flip_x: false,
        part_type: BodyPartType::RightLegOverlay,
    },
    // Left Leg overlay
    BodyPartDef {
        min: V3::new(0.0, -16.0, -2.0),
        max: V3::new(4.0, -4.0, 2.0),
        pivot: Some(V3::new(2.0, -4.0, 0.0)),
        tx: 0.0,
        ty: 48.0,
        flip_x: false,
        part_type: BodyPartType::LeftLegOverlay,
    },
];

static SLIM_PLAYER_MODEL: &'static [BodyPartDef] = &[
    // Head
    BodyPartDef {
        min: V3::new(-4.0, 8.0, -4.0),
        max: V3::new(4.0, 16.0, 4.0),
        pivot: None,
        tx: 0.0,
        ty: 0.0,
        flip_x: false,
        part_type: BodyPartType::Head,
    },
    // Body
    BodyPartDef {
        min: V3::new(-4.0, -4.0, -2.0),
        max: V3::new(4.0, 8.0, 2.0),
        pivot: None,
        tx: 16.0,
        ty: 16.0,
        flip_x: false,
        part_type: BodyPartType::Body,
    },
    // Right Arm
    BodyPartDef {
        min: V3::new(-7.0, -4.0, -2.0),
        max: V3::new(-4.0, 8.0, 2.0),
        pivot: Some(V3::new(-4.0, 8.0, 0.0)),
        tx: 40.0,
        ty: 16.0,
        flip_x: false,
        part_type: BodyPartType::RightArm,
    },
    // Left Arm
    BodyPartDef {
        min: V3::new(4.0, -4.0, -2.0),
        max: V3::new(7.0, 8.0, 2.0),
        pivot: Some(V3::new(4.0, 8.0, 0.0)),
        tx: 32.0,
        ty: 48.0,
        flip_x: false,
        part_type: BodyPartType::LeftArm,
    },
    // Right Leg
    BodyPartDef {
        min: V3::new(-4.0, -16.0, -2.0),
        max: V3::new(0.0, -4.0, 2.0),
        pivot: Some(V3::new(-2.0, -4.0, 0.0)),
        tx: 0.0,
        ty: 16.0,
        flip_x: false,
        part_type: BodyPartType::RightLeg,
    },
    // Left Leg
    BodyPartDef {
        min: V3::new(0.0, -16.0, -2.0),
        max: V3::new(4.0, -4.0, 2.0),
        pivot: Some(V3::new(2.0, -4.0, 0.0)),
        tx: 16.0,
        ty: 48.0,
        flip_x: false,
        part_type: BodyPartType::LeftLeg,
    },
    // Head overlay (hat)
    BodyPartDef {
        min: V3::new(-4.0, 8.0, -4.0),
        max: V3::new(4.0, 16.0, 4.0),
        pivot: None,
        tx: 32.0,
        ty: 0.0,
        flip_x: false,
        part_type: BodyPartType::HeadOverlay,
    },
    // Body overlay
    BodyPartDef {
        min: V3::new(-4.0, -4.0, -2.0),
        max: V3::new(4.0, 8.0, 2.0),
        pivot: None,
        tx: 16.0,
        ty: 32.0,
        flip_x: false,
        part_type: BodyPartType::BodyOverlay,
    },
    // Right Arm overlay
    BodyPartDef {
        min: V3::new(-7.0, -4.0, -2.0),
        max: V3::new(-4.0, 8.0, 2.0),
        pivot: Some(V3::new(-4.0, 8.0, 0.0)),
        tx: 40.0,
        ty: 32.0,
        flip_x: false,
        part_type: BodyPartType::RightArmOverlay,
    },
    // Left Arm overlay
    BodyPartDef {
        min: V3::new(4.0, -4.0, -2.0),
        max: V3::new(7.0, 8.0, 2.0),
        pivot: Some(V3::new(4.0, 8.0, 0.0)),
        tx: 48.0,
        ty: 48.0,
        flip_x: false,
        part_type: BodyPartType::LeftArmOverlay,
    },
    // Right Leg overlay
    BodyPartDef {
        min: V3::new(-4.0, -16.0, -2.0),
        max: V3::new(0.0, -4.0, 2.0),
        pivot: Some(V3::new(-2.0, -4.0, 0.0)),
        tx: 0.0,
        ty: 32.0,
        flip_x: false,
        part_type: BodyPartType::RightLegOverlay,
    },
    // Left Leg overlay
    BodyPartDef {
        min: V3::new(0.0, -16.0, -2.0),
        max: V3::new(4.0, -4.0, 2.0),
        pivot: Some(V3::new(2.0, -4.0, 0.0)),
        tx: 0.0,
        ty: 48.0,
        flip_x: false,
        part_type: BodyPartType::LeftLegOverlay,
    },
];

static LEGACY_PLAYER_MODEL: &'static [BodyPartDef] = &[
    // Head
    BodyPartDef {
        min: V3::new(-4.0, 8.0, -4.0),
        max: V3::new(4.0, 16.0, 4.0),
        pivot: None,
        tx: 0.0,
        ty: 0.0,
        flip_x: false,
        part_type: BodyPartType::Head,
    },
    // Body
    BodyPartDef {
        min: V3::new(-4.0, -4.0, -2.0),
        max: V3::new(4.0, 8.0, 2.0),
        pivot: None,
        tx: 16.0,
        ty: 16.0,
        flip_x: false,
        part_type: BodyPartType::Body,
    },
    // Right Arm
    BodyPartDef {
        min: V3::new(-8.0, -4.0, -2.0),
        max: V3::new(-4.0, 8.0, 2.0),
        pivot: Some(V3::new(-4.0, 8.0, 0.0)),
        tx: 40.0,
        ty: 16.0,
        flip_x: false,
        part_type: BodyPartType::RightArm,
    },
    // Left Arm
    BodyPartDef {
        min: V3::new(4.0, -4.0, -2.0),
        max: V3::new(8.0, 8.0, 2.0),
        pivot: Some(V3::new(4.0, 8.0, 0.0)),
        tx: 40.0,
        ty: 16.0,
        flip_x: true,
        part_type: BodyPartType::LeftArm,
    },
    // Right Leg
    BodyPartDef {
        min: V3::new(-4.0, -16.0, -2.0),
        max: V3::new(0.0, -4.0, 2.0),
        pivot: Some(V3::new(-2.0, -4.0, 0.0)),
        tx: 0.0,
        ty: 16.0,
        flip_x: false,
        part_type: BodyPartType::RightLeg,
    },
    // Left Leg
    BodyPartDef {
        min: V3::new(0.0, -16.0, -2.0),
        max: V3::new(4.0, -4.0, 2.0),
        pivot: Some(V3::new(2.0, -4.0, 0.0)),
        tx: 0.0,
        ty: 16.0,
        flip_x: true,
        part_type: BodyPartType::LeftLeg,
    },
    // Head overlay (hat)
    BodyPartDef {
        min: V3::new(-4.0, 8.0, -4.0),
        max: V3::new(4.0, 16.0, 4.0),
        pivot: None,
        tx: 32.0,
        ty: 0.0,
        flip_x: false,
        part_type: BodyPartType::HeadOverlay,
    },
];

struct Quad {
    verts: [V3; 4],
    uvs: [(f64, f64); 4],
    normal: V3,
    allow_transparency: bool,
}

impl Quad {
    pub const fn flip_uv_horz(mut self, flip: bool) -> Self {
        if flip {
            self.uvs.swap(0, 1);
            self.uvs.swap(2, 3);
        }
        self
    }

    pub const fn flip_uv_vert(mut self, flip: bool) -> Self {
        if flip {
            self.uvs.swap(0, 3);
            self.uvs.swap(1, 2);
        }
        self
    }
}

struct ProjectedQuad {
    verts: [V3; 4],
    uvs: [(f64, f64); 4],
    avg_z: f64,
    allow_transparency: bool,
    shade: u8,
    part_type: BodyPartType,
}

/// 2D edge function: positive when `p` is to the left of edge `a→b`.
#[inline]
fn edge(ax: f64, ay: f64, bx: f64, by: f64, px: f64, py: f64) -> f64 {
    (bx - ax) * (py - ay) - (by - ay) * (px - ax)
}

/// Depths closer than this are the same. The overlays of the legs overlap in one plane, where
/// rounding would otherwise have them take turns.
const SAME_DEPTH: f64 = 1e-6;

/// Which of the player's parts have lines drawn between their pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PixelGrid {
    #[default]
    None,
    Body,
    /// The overlay, whose empty pixels are outlined as well.
    Overlay,
    Cape,
    CapeOverlay,
    Ears,
}

/// How the player is drawn, besides what's on it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ModelStyle {
    pub grid: PixelGrid,
    /// Shows every side in the skin's exact colours, rather than darkening those facing away.
    pub unlit: bool,
}

impl PixelGrid {
    fn is_on(self, part: BodyPartType) -> bool {
        match self {
            Self::None => false,
            Self::Body => part.is_base(),
            Self::Overlay => part.is_overlay(),
            Self::Cape => part.is_cape() && !part.is_cape_overlay(),
            Self::CapeOverlay => part.is_cape_overlay(),
            Self::Ears => part == BodyPartType::Ears,
        }
    }
}

/// How much of an output pixel the lines between skin pixels cover here. `fraction` is how far
/// into the skin pixel it is and `step` how much of one an output pixel spans, both per axis.
fn grid_coverage(fraction: (f64, f64), step: (f64, f64)) -> f64 {
    let near = |fraction: f64, step: f64| {
        let distance = fraction.min(1.0 - fraction) / step.max(1e-6);
        // Where skin pixels are hardly larger than the lines, those would hide them
        let room = ((1.0 / step.max(1e-6) - 3.0) / 3.0).clamp(0.0, 1.0);
        (1.0 - distance).clamp(0.0, 1.0) * room
    };
    near(fraction.0, step.0).max(near(fraction.1, step.1))
}

/// Rasterize a single triangle with texture mapping and z-buffering.
fn rasterize_triangle(
    // Screen-space vertices (x, y, z for depth)
    v0: V3,
    v1: V3,
    v2: V3,
    // Texture coordinates (absolute pixel coords in skin)
    uv0: (f64, f64),
    uv1: (f64, f64),
    uv2: (f64, f64),
    skin: &RgbaImage,
    output: &mut RgbaImage,
    zbuf: &mut [f64],
    allow_transparency: bool,
    shade: u8,
    grid: bool,
) {
    let skin_w = skin.width();
    let skin_h = skin.height();
    let out_w = output.width();
    let out_h = output.height();

    // Bounding box (clamped to output)
    let min_x = v0.x.min(v1.x).min(v2.x).floor().max(0.0) as i32;
    let max_x = v0.x.max(v1.x).max(v2.x).ceil().min(out_w as f64 - 1.0) as i32;
    let min_y = v0.y.min(v1.y).min(v2.y).floor().max(0.0) as i32;
    let max_y = v0.y.max(v1.y).max(v2.y).ceil().min(out_h as f64 - 1.0) as i32;

    let area = edge(v0.x, v0.y, v1.x, v1.y, v2.x, v2.y);
    if area.abs() < 0.001 {
        return; // degenerate
    }
    let inv_area = 1.0 / area;

    // How far along the skin one output pixel is, whichever way it's gone
    let step = |uv0: f64, uv1: f64, uv2: f64| {
        let along_x = (v1.y - v2.y) * uv0 + (v2.y - v0.y) * uv1 + (v0.y - v1.y) * uv2;
        let along_y = (v2.x - v1.x) * uv0 + (v0.x - v2.x) * uv1 + (v1.x - v0.x) * uv2;
        along_x.hypot(along_y) * inv_area.abs()
    };
    let grid_step = (step(uv0.0, uv1.0, uv2.0), step(uv0.1, uv1.1, uv2.1));

    for py in min_y..=max_y {
        for px in min_x..=max_x {
            let cx = px as f64 + 0.5;
            let cy = py as f64 + 0.5;

            let w0 = edge(v1.x, v1.y, v2.x, v2.y, cx, cy) * inv_area;
            let w1 = edge(v2.x, v2.y, v0.x, v0.y, cx, cy) * inv_area;
            let w2 = 1.0 - w0 - w1;

            if w0 >= 0.0 && w1 >= 0.0 && w2 >= 0.0 {
                let z = w0 * v0.z + w1 * v1.z + w2 * v2.z;
                let idx = (py as u32 * out_w + px as u32) as usize;

                if z > zbuf[idx] + SAME_DEPTH {
                    let u = w0 * uv0.0 + w1 * uv1.0 + w2 * uv2.0;
                    let v = w0 * uv0.1 + w1 * uv1.1 + w2 * uv2.1;

                    let tx = (u.floor() as u32).min(skin_w - 1);
                    let ty = (v.floor() as u32).min(skin_h - 1);
                    let mut pixel = *skin.get_pixel(tx, ty);

                    pixel[0] = ((pixel[0] as u16 * shade as u16) / 255) as u8;
                    pixel[1] = ((pixel[1] as u16 * shade as u16) / 255) as u8;
                    pixel[2] = ((pixel[2] as u16 * shade as u16) / 255) as u8;

                    if grid {
                        let coverage = grid_coverage((u - u.floor(), v - v.floor()), grid_step);
                        if pixel[3] > 0 {
                            for channel in &mut pixel.0[..3] {
                                *channel = (*channel as f64 * (1.0 - 0.35 * coverage)) as u8;
                            }
                        } else if coverage > 0.0 && area > 0.0 {
                            // On the side facing this way only. Leaves the depth alone, for what's behind to still be drawn over
                            let line = image::Rgba([200, 200, 200, (coverage * 130.0) as u8]);
                            output.get_pixel_mut(px as u32, py as u32).blend(&line);
                            continue;
                        }
                    }

                    if !allow_transparency {
                        pixel[3] = 0xFF;
                        output.put_pixel(px as u32, py as u32, pixel);
                        zbuf[idx] = z;
                    } else if pixel[3] > 0 {
                        output.get_pixel_mut(px as u32, py as u32).blend(&pixel);
                        zbuf[idx] = z;
                    }
                }
            }
        }
    }
}

impl ProjectedQuad {
    fn rasterize(&self, skin: &RgbaImage, output: &mut RgbaImage, zbuf: &mut [f64], grid: PixelGrid) {
        let grid = grid.is_on(self.part_type);
        // Larger capes and ears have more pixels in the same place
        let (scale_x, scale_y) = if self.part_type.is_cape() {
            (skin.width() as f64 / 64.0, skin.height() as f64 / 32.0)
        } else if self.part_type == BodyPartType::Ears {
            (skin.width() as f64 / ears::WIDTH as f64, skin.height() as f64 / ears::HEIGHT as f64)
        } else {
            (1.0, 1.0)
        };
        let uvs = self.uvs.map(|(u, v)| (u * scale_x, v * scale_y));

        for corners in [[0, 1, 2], [0, 2, 3]] {
            let [a, b, c] = corners;
            rasterize_triangle(
                self.verts[a],
                self.verts[b],
                self.verts[c],
                uvs[a],
                uvs[b],
                uvs[c],
                skin,
                output,
                zbuf,
                self.allow_transparency,
                self.shade,
                grid,
            );
        }
    }
}

/// Which of the things on a cape's picture are worn, and how it's drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WornCape {
    /// Has the wings on rather than the cape.
    pub wings: bool,
    pub overlay: bool,
    /// Whether what's empty on the cape can be seen through.
    pub see_through: bool,
    /// How many times as wide the picture is as an ordinary one.
    pub scale: u32,
}

impl WornCape {
    fn parts(self) -> impl Iterator<Item = BodyPartDef> {
        let layers = if self.wings {
            [BodyPartType::Elytra, BodyPartType::ElytraOverlay]
        } else {
            [BodyPartType::Cape, BodyPartType::CapeOverlay]
        };
        layers
            .into_iter()
            .filter(move |layer| self.overlay || !layer.is_cape_overlay())
            .flat_map(move |part_type| {
                let cape = (!self.wings).then_some(BodyPartDef {
                    min: V3::new(-5.0, -8.0, -3.0),
                    max: V3::new(5.0, 8.0, -2.0),
                    pivot: Some(V3::new(0.0, 8.0, -2.0)),
                    tx: 0.0,
                    ty: 0.0,
                    flip_x: false,
                    part_type,
                });
                // Both wings are the same drawing, flipped over for the right one
                let wings = [false, true].into_iter().filter(move |_| self.wings).map(move |flip_x| BodyPartDef {
                    min: V3::new(-5.0, -12.0, -4.0),
                    max: V3::new(5.0, 8.0, -2.0),
                    pivot: None,
                    tx: 22.0,
                    ty: 0.0,
                    flip_x,
                    part_type,
                });
                cape.into_iter().chain(wings)
            })
    }
}

/// Both ears, which are the same drawing and aren't mirrored.
static EARS: [BodyPartDef; 2] = [ear(-6.0), ear(6.0)];

/// Where MinecraftCapes puts an ear: around the top corner of the head on that side.
const fn ear(x: f64) -> BodyPartDef {
    BodyPartDef {
        min: V3::new(x - 3.0, 14.0, 0.0),
        max: V3::new(x + 3.0, 20.0, 1.0),
        pivot: None,
        tx: 0.0,
        ty: 0.0,
        flip_x: false,
        part_type: BodyPartType::Ears,
    }
}

fn collect_quads(
    is_legacy: bool,
    is_slim: bool,
    cape: Option<WornCape>,
    has_ears: bool,
    yaw_deg: f64,
    pitch_deg: f64,
    sway_progress: f64,
    pose: &IdlePose,
    disabled_layers: &[BodyPartType],
) -> Vec<ProjectedQuad> {
    let rot = Mat3::rotation_yx(yaw_deg.to_radians(), pitch_deg.to_radians());

    let parts = if is_legacy {
        LEGACY_PLAYER_MODEL
    } else if is_slim {
        SLIM_PLAYER_MODEL
    } else {
        PLAYER_MODEL
    };
    let mut projected_quads: Vec<ProjectedQuad> = Vec::new();

    let light0 = V3::new(0.16169041669088866, 0.8084520834544432, -0.5659164584181102);
    let light1 = V3::new(-0.16169041669088866, 0.8084520834544432, 0.5659164584181102);

    for part in parts.iter() {
        if disabled_layers.contains(&part.part_type) {
            continue;
        }
        part.add_projected_quads(&mut projected_quads, &rot, light0, light1, sway_progress, pose, false);
    }

    if let Some(cape) = cape {
        for part in cape.parts().filter(|part| !disabled_layers.contains(&part.part_type)) {
            let see_through = cape.see_through;
            part.add_projected_quads(&mut projected_quads, &rot, light0, light1, sway_progress, pose, see_through);
        }
    }

    let has_ears = has_ears && !disabled_layers.contains(&BodyPartType::Ears);
    for ear in EARS.iter().filter(|_| has_ears) {
        ear.add_projected_quads(&mut projected_quads, &rot, light0, light1, sway_progress, pose, true);
    }

    projected_quads
}

/// Orders quads for drawing one over another: smaller Z is further from the camera.
fn sort_back_to_front(quads: &mut [ProjectedQuad]) {
    quads.sort_by(|a, b| a.avg_z.partial_cmp(&b.avg_z).unwrap_or(std::cmp::Ordering::Equal));
}

pub fn determine_skin_variant(skin_png: &[u8]) -> Option<SkinVariant> {
    let skin = image::load_from_memory_with_format(skin_png, ImageFormat::Png).ok()?;
    let is_legacy = skin.height() == 32;
    if !is_legacy && skin.get_pixel(54, 20)[3] < 20 {
        Some(SkinVariant::Slim)
    } else {
        Some(SkinVariant::Classic)
    }
}

pub fn render_skin_3d(
    skin_png_bytes: &[u8],
    cape: Option<&CapeTextures>,
    wings: bool,
    ears: Option<&RgbaImage>,
    variant: SkinVariant,
    out_width: u32,
    out_height: u32,
    yaw_deg: f64,
    pitch_deg: f64,
    sway_progress: f64,
    pose: &IdlePose,
    nameplate: Option<&str>,
    offset: (f64, f64),
    zoom: f64,
    disabled_layers: Vec<BodyPartType>,
    style: ModelStyle,
) -> Option<RgbaImage> {
    let skin = image::load_from_memory_with_format(skin_png_bytes, ImageFormat::Png).ok()?;
    let worn = cape.map(|cape| WornCape {
        wings,
        overlay: cape.overlay.is_some(),
        see_through: cape.see_through,
        scale: 1,
    });

    let is_legacy = skin.height() == 32;
    if skin.width() != 64 {
        return None;
    }
    if skin.height() != 64 && !is_legacy {
        return None;
    }
    let is_slim = match variant {
        SkinVariant::Classic => false,
        SkinVariant::Slim => true,
        SkinVariant::Other => !is_legacy && skin.get_pixel(54, 20)[3] < 20,
    };

    let mut projected_quads = collect_quads(
        is_legacy,
        is_slim,
        worn,
        ears.is_some(),
        yaw_deg,
        pitch_deg,
        sway_progress,
        pose,
        &disabled_layers,
    );
    let skin = skin.into_rgba8();

    let nameplate = nameplate.filter(|text| !text.is_empty()).map(crate::pixel_font::render_nameplate);
    let (x_offset, mut y_offset) = offset;
    if let Some(texture) = &nameplate {
        let rot = Mat3::rotation_yx(yaw_deg.to_radians(), pitch_deg.to_radians());
        let bottom = if ears.is_some() {
            NAMEPLATE_OVER_EARS
        } else {
            NAMEPLATE_BOTTOM
        };
        projected_quads.push(nameplate_quad(texture, bottom, &rot, pose));
        y_offset += NAMEPLATE_CENTERING;
    }

    sort_back_to_front(&mut projected_quads);

    let scale = model_scale(out_width as f64, out_height as f64, zoom);
    let offset_x = out_width as f64 / 2.0 + x_offset * scale;
    let offset_y = out_height as f64 / 2.0 + y_offset * scale;

    // Create output image (transparent background)
    let mut output = RgbaImage::new(out_width, out_height);
    let mut zbuf = vec![f64::MIN; (out_width * out_height) as usize];

    // Rasterize each quad
    for mut projected_quad in projected_quads {
        if style.unlit {
            projected_quad.shade = 255;
        }
        let verts = &mut projected_quad.verts;
        for i in 0..4 {
            verts[i] = V3::new(verts[i].x * scale + offset_x, verts[i].y * scale + offset_y, verts[i].z);
        }
        let texture = match projected_quad.part_type {
            part if part.is_cape_overlay() => cape.and_then(|cape| cape.overlay.as_deref()),
            part if part.is_cape() => cape.map(|cape| &*cape.cape),
            BodyPartType::Ears => ears,
            BodyPartType::Nameplate => nameplate.as_ref(),
            _ => Some(&skin),
        };
        if let Some(texture) = texture {
            projected_quad.rasterize(texture, &mut output, &mut zbuf, style.grid);
        }
    }

    Some(output)
}

/// How many output pixels a skin pixel takes, for the whole model to fit at a zoom of 1.
pub fn model_scale(out_width: f64, out_height: f64, zoom: f64) -> f64 {
    (out_width / MAX_WIDTH_AT_ANY_ANGLE).min(out_height / MAX_HEIGHT_AT_ANY_ANGLE) * zoom
}

/// Where a body part's box is unfolded on a 64x64 skin.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SkinBox {
    pub part: BodyPartType,
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    pub depth: u32,
}

/// Every body part's place on the skin, the overlays after the parts they're worn over.
pub fn skin_boxes(slim: bool) -> impl Iterator<Item = SkinBox> {
    let model = if slim { SLIM_PLAYER_MODEL } else { PLAYER_MODEL };
    model.iter().map(|part| SkinBox {
        part: part.part_type,
        x: part.tx as u32,
        y: part.ty as u32,
        width: (part.max.x - part.min.x) as u32,
        height: (part.max.y - part.min.y) as u32,
        depth: (part.max.z - part.min.z) as u32,
    })
}

/// Where the cape and the wings are unfolded on an ordinary cape's picture.
pub const CAPE_BOXES: [SkinBox; 2] = [
    SkinBox {
        part: BodyPartType::Cape,
        x: 0,
        y: 0,
        width: 10,
        height: 16,
        depth: 1,
    },
    SkinBox {
        part: BodyPartType::Elytra,
        x: 22,
        y: 0,
        width: 10,
        height: 20,
        depth: 2,
    },
];

/// Where an ear is unfolded on an ordinary picture of them.
pub const EAR_BOX: SkinBox = SkinBox {
    part: BodyPartType::Ears,
    x: 0,
    y: 0,
    width: 6,
    height: 6,
    depth: 1,
};

/// The model as [`render_skin_3d`] would draw it, for telling what's under the mouse.
pub struct SkinProjection {
    quads: Vec<ProjectedQuad>,
    cape_scale: f64,
    ears_scale: f64,
}

/// A pixel of the skin, the cape or the ears somewhere on the model.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SkinHit {
    pub part: BodyPartType,
    pub pixel: (u32, u32),
    /// Where that pixel's corners are on screen, in order around it.
    pub outline: [(f64, f64); 4],
}

impl SkinHit {
    /// Where the corner of a pixel on the same face is on screen, that many pixels away from the
    /// top left corner of this one.
    pub fn corner(&self, across: i32, down: i32) -> (f64, f64) {
        let [origin, right, _, below] = self.outline;
        let along = |origin: f64, right: f64, below: f64| {
            origin + across as f64 * (right - origin) + down as f64 * (below - origin)
        };
        (along(origin.0, right.0, below.0), along(origin.1, right.1, below.1))
    }
}

impl SkinProjection {
    /// `ears` is how many times as wide as an ordinary one the picture of the ears is, if any are
    /// worn.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        variant: SkinVariant,
        cape: Option<WornCape>,
        ears: Option<u32>,
        width: f64,
        height: f64,
        yaw_deg: f64,
        pitch_deg: f64,
        sway_progress: f64,
        pose: &IdlePose,
        offset: (f64, f64),
        zoom: f64,
        hidden: &[BodyPartType],
    ) -> Self {
        let is_slim = variant == SkinVariant::Slim;
        let has_ears = ears.is_some();
        let mut quads = collect_quads(false, is_slim, cape, has_ears, yaw_deg, pitch_deg, sway_progress, pose, hidden);
        sort_back_to_front(&mut quads);
        let scale = model_scale(width, height, zoom);
        for quad in &mut quads {
            for vert in &mut quad.verts {
                *vert = V3::new(
                    vert.x * scale + width / 2.0 + offset.0 * scale,
                    vert.y * scale + height / 2.0 + offset.1 * scale,
                    vert.z,
                );
            }
        }
        Self {
            quads,
            cape_scale: cape.map_or(1.0, |cape| cape.scale as f64),
            ears_scale: ears.unwrap_or(1) as f64,
        }
    }

    /// The pixel seen at a point, whether or not anything is painted there.
    pub fn pick(&self, x: f64, y: f64) -> Option<SkinHit> {
        let mut nearest: Option<(f64, SkinHit)> = None;
        for quad in &self.quads {
            // Faces are drawn without perspective, so each is a parallelogram on screen
            let [origin, across, _, down] = quad.verts;
            let (ax, ay) = (across.x - origin.x, across.y - origin.y);
            let (dx, dy) = (down.x - origin.x, down.y - origin.y);
            let area = ax * dy - ay * dx;
            if area.abs() < 0.001 {
                continue;
            }
            let (px, py) = (x - origin.x, y - origin.y);
            let s = (px * dy - py * dx) / area;
            let t = (ax * py - ay * px) / area;
            if !(0.0..1.0).contains(&s) || !(0.0..1.0).contains(&t) {
                continue;
            }
            let z = origin.z + s * (across.z - origin.z) + t * (down.z - origin.z);
            if nearest.as_ref().is_some_and(|(nearest, _)| z <= *nearest + SAME_DEPTH) {
                continue;
            }

            let scale = match quad.part_type {
                part if part.is_cape() => self.cape_scale,
                BodyPartType::Ears => self.ears_scale,
                _ => 1.0,
            };
            let uvs = quad.uvs.map(|(u, v)| (u * scale, v * scale));
            let (u0, v0) = uvs[0];
            let (width, height) = (uvs[1].0 - u0, uvs[3].1 - v0);
            let (u, v) = ((u0 + s * width).floor(), (v0 + t * height).floor());
            let corner = |u: f64, v: f64| {
                let (s, t) = ((u - u0) / width, (v - v0) / height);
                (origin.x + s * ax + t * dx, origin.y + s * ay + t * dy)
            };
            let hit = SkinHit {
                part: quad.part_type,
                pixel: (u as u32, v as u32),
                outline: [
                    corner(u, v),
                    corner(u + 1.0, v),
                    corner(u + 1.0, v + 1.0),
                    corner(u, v + 1.0),
                ],
            };
            nearest = Some((z, hit));
        }
        nearest.map(|(_, hit)| hit)
    }
}

/// Skin pixels per nameplate texel, so a typical name comes out about as wide as the head.
const NAMEPLATE_SCALE: f64 = 0.22;
/// Where the plate's bottom edge sits: clear of the head even while it's tilted back looking up.
const NAMEPLATE_BOTTOM: f64 = 18.5;
/// As far above the ears, which stick out over the head.
const NAMEPLATE_OVER_EARS: f64 = 22.5;
/// How far the model moves down to stay centred with a plate on top of it.
pub const NAMEPLATE_CENTERING: f64 = 2.2;

/// The nameplate as a single upright quad over the head, which can be read from behind too.
fn nameplate_quad(texture: &RgbaImage, bottom: f64, rot: &Mat3, pose: &IdlePose) -> ProjectedQuad {
    let (texels_wide, texels_high) = (texture.width() as f64, texture.height() as f64);
    let half_width = texels_wide * NAMEPLATE_SCALE / 2.0;
    let top = bottom + texels_high * NAMEPLATE_SCALE;
    let corners = [
        V3::new(-half_width, top, 0.0),
        V3::new(half_width, top, 0.0),
        V3::new(half_width, bottom, 0.0),
        V3::new(-half_width, bottom, 0.0),
    ];

    let mut verts = [V3::new(0.0, 0.0, 0.0); 4];
    let mut avg_z = 0.0;
    for (vert, corner) in verts.iter_mut().zip(corners) {
        let mut projected = rot.transform(pose.transform(BodyPartType::Nameplate, corner));
        projected.y *= -1.0; // flip for screenspace (y down)
        avg_z += projected.z / 4.0;
        *vert = projected;
    }
    let (left, right) = if verts[0].x <= verts[1].x {
        (0.0, texels_wide)
    } else {
        (texels_wide, 0.0)
    };

    ProjectedQuad {
        verts,
        uvs: [(left, 0.0), (right, 0.0), (right, texels_high), (left, texels_high)],
        avg_z,
        allow_transparency: true,
        // Unlit, as in game, so it stays legible whichever way it's turned
        shade: 255,
        part_type: BodyPartType::Nameplate,
    }
}

// Constants calculated by brute force
const MAX_CAPE_ANGLE_SWAY_PROGRESS: f64 = 3.0 / 4.0;
const MAX_WIDTH_AT_ANY_ANGLE: f64 = 20.407198535851574; // yaw=60.65789523301863, pitch=0
const MAX_HEIGHT_AT_ANY_ANGLE: f64 = 34.65183977799737; // yaw=45, pitch=20.29798422703834
pub const ASPECT_RATIO: f64 = MAX_WIDTH_AT_ANY_ANGLE / MAX_HEIGHT_AT_ANY_ANGLE;

// Debug function used to brute force the max bounds of the model
#[cfg(debug_assertions)]
pub fn brute_force_bounds() {
    let mut best_yaw = 0.0;
    let mut best_pitch = 0.0;
    let mut max_w = 0.0;
    let mut scale = 90.0;
    let yaw_acc = 128;
    let pitch_acc = 128;
    let mut yaw_offset = 0.0;
    let mut pitch_offset = 0.0;
    let disabled_layers = vec![];

    log::info!("Calculating largest width");
    loop {
        log::info!("Scale: {scale}");
        for y in 0..=yaw_acc {
            for p in 0..=pitch_acc {
                let yaw = y as f64 / yaw_acc as f64 * scale + yaw_offset;
                let pitch = p as f64 / pitch_acc as f64 * scale + pitch_offset;

                let projected_quads = collect_quads(
                    false,
                    true,
                    Some(WornCape {
                        wings: false,
                        overlay: false,
                        see_through: false,
                        scale: 1,
                    }),
                    false,
                    yaw,
                    pitch,
                    MAX_CAPE_ANGLE_SWAY_PROGRESS,
                    &IdlePose::default(),
                    &disabled_layers,
                );
                let mut w = f64::MIN;
                for quad in &projected_quads {
                    for vert in &quad.verts {
                        w = w.max(vert.x.abs());
                    }
                }

                if w * 2.0 > max_w {
                    max_w = w * 2.0;
                    best_yaw = yaw;
                    best_pitch = pitch;
                } else if w * 2.0 == max_w && best_yaw.abs() + best_pitch.abs() > yaw.abs() + pitch.abs() {
                    best_yaw = yaw;
                    best_pitch = pitch;
                }
            }
        }
        if scale == 90.0 {
            scale = 32.0;
        } else {
            scale /= 2.0;
        }
        let new_yaw_offset = best_yaw - scale / 2.0;
        let new_pitch_offset = best_pitch - scale / 2.0;
        if new_yaw_offset == yaw_offset || new_pitch_offset == pitch_offset {
            break;
        }
        yaw_offset = new_yaw_offset;
        pitch_offset = new_pitch_offset;
        log::info!("Best angle: {best_yaw:?}, {best_pitch:?}");
        log::info!("Width: {max_w:?}");
    }

    let best_w_yaw = best_yaw;
    let best_w_pitch = best_pitch;

    best_yaw = 0.0;
    best_pitch = 0.0;
    let mut max_h = 0.0;
    scale = 90.0;
    yaw_offset = 0.0;
    pitch_offset = 0.0;

    log::info!("Calculating largest height");
    loop {
        log::info!("Scale: {scale}");
        for y in 0..=yaw_acc {
            for p in 0..=pitch_acc {
                let yaw = y as f64 / yaw_acc as f64 * scale + yaw_offset;
                let pitch = p as f64 / pitch_acc as f64 * scale + pitch_offset;

                let projected_quads = collect_quads(
                    false,
                    true,
                    Some(WornCape {
                        wings: false,
                        overlay: false,
                        see_through: false,
                        scale: 1,
                    }),
                    false,
                    yaw,
                    pitch,
                    MAX_CAPE_ANGLE_SWAY_PROGRESS,
                    &IdlePose::default(),
                    &disabled_layers,
                );
                let mut h = f64::MIN;
                for quad in &projected_quads {
                    for vert in &quad.verts {
                        h = h.max(vert.y.abs());
                    }
                }

                if h * 2.0 > max_h {
                    max_h = h * 2.0;
                    best_yaw = yaw;
                    best_pitch = pitch;
                } else if h * 2.0 == max_h && best_yaw.abs() + best_pitch.abs() > yaw.abs() + pitch.abs() {
                    best_yaw = yaw;
                    best_pitch = pitch;
                }
            }
        }
        if scale == 90.0 {
            scale = 32.0;
        } else {
            scale /= 2.0;
        }
        let new_yaw_offset = best_yaw - scale / 2.0;
        let new_pitch_offset = best_pitch - scale / 2.0;
        if new_yaw_offset == yaw_offset || new_pitch_offset == pitch_offset {
            break;
        }
        yaw_offset = new_yaw_offset;
        pitch_offset = new_pitch_offset;
        log::info!("Best angle: {best_yaw:?}, {best_pitch:?}");
        log::info!("Height: {max_h:?}");
    }

    log::info!("Largest width = {max_w:?} (yaw={best_w_yaw:?}, pitch={best_w_pitch:?}");
    log::info!("Largest height = {max_h:?} (yaw={best_yaw:?}, pitch={best_pitch:?}");
}

#[cfg(test)]
mod tests {
    use std::{sync::Arc, time::Duration};

    use super::{
        BodyPartDef, BodyPartType, IdlePose, LEGACY_PLAYER_MODEL, ModelStyle, SkinProjection, V3, WornCape,
        model_scale, render_skin_3d, skin_boxes,
    };
    use crate::cape::{Cape, CapeTextures};
    use image::{ExtendedColorType, ImageEncoder, RgbaImage, codecs::png::PngEncoder};
    use schema::minecraft_profile::SkinVariant;

    fn encode(pixels: &[u8]) -> Vec<u8> {
        let mut png = Vec::new();
        PngEncoder::new(&mut png).write_image(pixels, 64, 64, ExtendedColorType::Rgba8).unwrap();
        png
    }

    /// Paints each pixel its own colour, renders the model, and checks that what `pick` says is
    /// somewhere is the pixel that was drawn there.
    #[test]
    fn picks_the_pixel_that_was_drawn() {
        let mut skin = vec![0; 64 * 64 * 4];
        for y in 0..64 {
            for x in 0..64 {
                let at = (y * 64 + x) * 4;
                skin[at..at + 4].copy_from_slice(&[x as u8 * 4, y as u8 * 4, 128, 255]);
            }
        }
        let png = encode(&skin);
        for (variant, yaw, pitch, hidden) in [
            (SkinVariant::Classic, 25.0, 12.0, vec![]),
            (SkinVariant::Slim, -150.0, -30.0, vec![]),
            (SkinVariant::Classic, 90.0, 40.0, BodyPartType::LIMBS.iter().map(|limb| limb.1).collect()),
            (SkinVariant::Slim, 10.0, 80.0, vec![BodyPartType::HeadOverlay, BodyPartType::Head]),
        ] {
            let pose = IdlePose {
                arm_roll: 20.0,
                ..Default::default()
            };
            let image = render_skin_3d(
                &png,
                None,
                false,
                None,
                variant,
                400,
                500,
                yaw,
                pitch,
                0.0,
                &pose,
                None,
                (1.0, -2.0),
                1.2,
                hidden.clone(),
                ModelStyle::default(),
            )
            .unwrap();
            let projection = SkinProjection::new(
                variant,
                None,
                None,
                400.0,
                500.0,
                yaw,
                pitch,
                0.0,
                &pose,
                (1.0, -2.0),
                1.2,
                &hidden,
            );
            let mut hits = 0;
            for y in (0..500).step_by(3) {
                for x in (0..400).step_by(3) {
                    let drawn = image.get_pixel(x, y);
                    let hit = projection.pick(x as f64 + 0.5, y as f64 + 0.5);
                    assert_eq!(hit.is_some(), drawn[3] > 0, "{variant:?} at {x}, {y}");
                    let Some(hit) = hit else { continue };
                    hits += 1;
                    // Shading scales every channel alike, so undo it with the constant blue one
                    let shade = drawn[2] as f64 / 128.0;
                    let expected = (hit.pixel.0 as f64 * 4.0 * shade, hit.pixel.1 as f64 * 4.0 * shade);
                    assert!(
                        (drawn[0] as f64 - expected.0).abs() < 3.5 && (drawn[1] as f64 - expected.1).abs() < 3.5,
                        "{variant:?} at {x}, {y}: {drawn:?} isn't {:?} of the {:?}",
                        hit.pixel,
                        hit.part
                    );
                }
            }
            assert!(hits > 1000, "the model is in the picture");
        }
    }

    #[test]
    fn ears_are_on_the_corners_of_the_head() {
        // They're higher than what fits otherwise
        const ZOOM: f64 = 0.7;
        let skin = encode(&[90; 64 * 64 * 4]);
        // Another color on every side: the front, the back, and what's around them
        let (front, back, edge) = ([255, 0, 0, 255], [0, 0, 255, 255], [0, 255, 0, 255]);
        for scale in [1, 2] {
            let ears = RgbaImage::from_fn(14 * scale, 7 * scale, |x, y| {
                image::Rgba(match (x / scale, y / scale) {
                    (1..=6, 1..) => front,
                    (8.., 1..) => back,
                    _ => edge,
                })
            });
            let render = |yaw: f64, ears: Option<&RgbaImage>| {
                let style = ModelStyle {
                    unlit: true,
                    ..ModelStyle::default()
                };
                let (size, pose) = ((200, 200), IdlePose::default());
                let variant = SkinVariant::Classic;
                render_skin_3d(
                    &skin,
                    None,
                    false,
                    ears,
                    variant,
                    size.0,
                    size.1,
                    yaw,
                    0.0,
                    0.0,
                    &pose,
                    None,
                    (0.0, 0.0),
                    ZOOM,
                    Vec::new(),
                    style,
                )
                .unwrap()
            };
            // A place on the model, in the picture of it from the front
            let pixel = model_scale(200.0, 200.0, ZOOM);
            let at = |image: &RgbaImage, x: f64, y: f64| {
                image.get_pixel((100.0 + x * pixel) as u32, (100.0 - y * pixel) as u32).0
            };
            let bare = render(0.0, None);
            let (seen, behind) = (render(0.0, Some(&ears)), render(180.0, Some(&ears)));
            for side in [-1.0, 1.0] {
                for (x, y) in [(2.5, 20.5), (9.5, 20.5), (9.5, 13.5), (6.0, 17.0)] {
                    assert_eq!(at(&seen, side * x, y), front);
                    assert_eq!(at(&behind, side * x, y), back);
                    assert_eq!(at(&bare, side * x, y)[3], 0);
                }
                // The head is in front of the rest
                assert_eq!(at(&seen, side * 3.0, 15.0), at(&bare, side * 3.0, 15.0));
            }
            for (x, y) in [(0.0, 18.0), (6.0, 21.5), (10.5, 17.0), (6.0, 12.5)] {
                assert_eq!(at(&seen, x, y)[3], 0, "nothing's at {x}, {y}");
            }
        }
    }

    #[test]
    fn capes_made_with_pandora_have_an_overlay() {
        let skin = encode(&[90; 64 * 64 * 4]);
        let schema = r#"{"version":1,"frames":1,"overlay_frames":1}"#;
        let (red, blue) = ([255, 0, 0, 255], [0, 0, 255, 255]);
        let cape = Cape::read(&crate::cape::tests::cape(Some(schema), 64, &[red, blue])).unwrap();
        let cape = cape.at(Duration::ZERO).0;
        // Seen from behind, where the middle is all cape
        let middle = |hidden: Vec<BodyPartType>| {
            let style = ModelStyle {
                unlit: true,
                ..ModelStyle::default()
            };
            render_skin_3d(
                &skin,
                Some(&cape),
                false,
                None,
                SkinVariant::Classic,
                200,
                200,
                180.0,
                0.0,
                0.0,
                &IdlePose::default(),
                None,
                (0.0, 0.0),
                1.0,
                hidden,
                style,
            )
            .unwrap()
            .get_pixel(100, 90)
            .0
        };
        assert_eq!(middle(Vec::new()), blue);
        assert_eq!(middle(vec![BodyPartType::CapeOverlay]), red);
        assert_eq!(middle(vec![BodyPartType::Cape]), blue);
        let bare = middle(vec![BodyPartType::Cape, BodyPartType::CapeOverlay]);
        assert!(bare != red && bare != blue);
    }

    /// The same for a cape and wings twice the ordinary size, whose pixels are smaller than the
    /// skin's.
    #[test]
    fn picks_the_pixel_that_was_drawn_on_a_cape() {
        let picture = image::RgbaImage::from_fn(128, 64, |x, y| image::Rgba([x as u8 * 2, y as u8 * 4, 128, 255]));
        let cape = CapeTextures {
            cape: Arc::new(picture),
            overlay: None,
            see_through: true,
        };
        let skin = encode(&[0; 64 * 64 * 4]);
        let mut hidden: Vec<_> = BodyPartType::LIMBS.iter().flat_map(|limb| [limb.0, limb.1]).collect();
        hidden.push(BodyPartType::CapeOverlay);
        let pose = IdlePose {
            breath: 0.5,
            ..Default::default()
        };
        for (wings, yaw, pitch) in [
            (false, 180.0, 0.0),
            (false, 140.0, 25.0),
            (false, 20.0, -30.0),
            (true, 180.0, 0.0),
            (true, -130.0, 30.0),
            (true, 15.0, -10.0),
        ] {
            let style = ModelStyle::default();
            let view = (1.0, -2.0);
            let image = render_skin_3d(
                &skin,
                Some(&cape),
                wings,
                None,
                SkinVariant::Classic,
                400,
                500,
                yaw,
                pitch,
                0.1,
                &pose,
                None,
                view,
                1.2,
                hidden.clone(),
                style,
            )
            .unwrap();
            let worn = WornCape {
                wings,
                overlay: false,
                see_through: true,
                scale: 2,
            };
            let projection = SkinProjection::new(
                SkinVariant::Classic,
                Some(worn),
                None,
                400.0,
                500.0,
                yaw,
                pitch,
                0.1,
                &pose,
                view,
                1.2,
                &hidden,
            );
            let mut hits = 0;
            for (x, y) in (0..500).step_by(3).flat_map(|y| (0..400).step_by(3).map(move |x| (x, y))) {
                let drawn = image.get_pixel(x, y);
                let hit = projection.pick(x as f64 + 0.5, y as f64 + 0.5);
                assert_eq!(hit.is_some(), drawn[3] > 0, "wings {wings} at {x}, {y}");
                let Some(hit) = hit else { continue };
                hits += 1;
                let shade = drawn[2] as f64 / 128.0;
                let expected = (hit.pixel.0 as f64 * 2.0 * shade, hit.pixel.1 as f64 * 4.0 * shade);
                assert!(
                    (drawn[0] as f64 - expected.0).abs() < 3.5 && (drawn[1] as f64 - expected.1).abs() < 3.5,
                    "wings {wings} at {x}, {y}: {drawn:?} isn't {:?}",
                    hit.pixel
                );
            }
            assert!(hits > 1000, "the cape is in the picture");
        }
    }

    /// And for ears, whose head is in front of some of them.
    #[test]
    fn picks_the_pixel_that_was_drawn_on_the_ears() {
        let skin = encode(&[0; 64 * 64 * 4]);
        let all: Vec<_> = BodyPartType::LIMBS.iter().flat_map(|limb| [limb.0, limb.1]).collect();
        let pose = IdlePose::default();
        let (view, zoom) = ((0.5, 14.0), 0.9);
        for scale in [1, 3] {
            let ears =
                RgbaImage::from_fn(14 * scale, 7 * scale, |x, y| image::Rgba([x as u8 * 5, y as u8 * 10, 128, 255]));
            for (yaw, pitch) in [(0.0, 0.0), (22.5, 10.5), (-150.0, 30.0), (80.0, -25.0)] {
                let render = |hidden: Vec<BodyPartType>| {
                    let (variant, style) = (SkinVariant::Classic, ModelStyle::default());
                    render_skin_3d(
                        &skin,
                        None,
                        false,
                        Some(&ears),
                        variant,
                        300,
                        300,
                        yaw,
                        pitch,
                        0.0,
                        &pose,
                        None,
                        view,
                        zoom,
                        hidden,
                        style,
                    )
                    .unwrap()
                };
                let project = |hidden: &[BodyPartType]| {
                    let variant = SkinVariant::Classic;
                    SkinProjection::new(
                        variant,
                        None,
                        Some(scale),
                        300.0,
                        300.0,
                        yaw,
                        pitch,
                        0.0,
                        &pose,
                        view,
                        zoom,
                        hidden,
                    )
                };
                let (image, projection) = (render(all.clone()), project(&all));
                let with_head = project(&[]);
                let (mut hits, mut behind) = (0, 0);
                for (x, y) in (0..300).step_by(3).flat_map(|y| (0..300).step_by(3).map(move |x| (x, y))) {
                    let drawn = image.get_pixel(x, y);
                    let at = (x as f64 + 0.5, y as f64 + 0.5);
                    let hit = projection.pick(at.0, at.1);
                    assert_eq!(hit.is_some(), drawn[3] > 0, "{x}, {y}");
                    let Some(hit) = hit else { continue };
                    hits += 1;
                    let shade = drawn[2] as f64 / 128.0;
                    let expected = (hit.pixel.0 as f64 * 5.0 * shade, hit.pixel.1 as f64 * 10.0 * shade);
                    assert!(
                        (drawn[0] as f64 - expected.0).abs() < 3.5 && (drawn[1] as f64 - expected.1).abs() < 3.5,
                        "{x}, {y}: {drawn:?} isn't {:?}",
                        hit.pixel
                    );
                    behind += (with_head.pick(at.0, at.1).unwrap().part != BodyPartType::Ears) as usize;
                }
                assert!(hits > 200, "the ears are in the picture");
                assert!(behind > 0 && behind < hits, "the head is in front of some of them");
                assert!(
                    render([all.as_slice(), &[BodyPartType::Ears]].concat())
                        .pixels()
                        .all(|pixel| pixel[3] == 0)
                );
            }
        }
    }

    /// The picture is unfolded so that what's beside each other on it is on the cape as well.
    #[test]
    fn the_edges_of_a_cape_meet() {
        let worn = WornCape {
            wings: false,
            overlay: false,
            see_through: true,
            scale: 1,
        };
        let hidden: Vec<_> = BodyPartType::LIMBS.iter().flat_map(|limb| [limb.0, limb.1]).collect();
        let pick = |yaw: f64, pitch: f64, x: f64, y: f64| {
            let pose = IdlePose::default();
            let variant = SkinVariant::Classic;
            SkinProjection::new(
                variant,
                Some(worn),
                None,
                800.0,
                800.0,
                yaw,
                pitch,
                0.0,
                &pose,
                (0.0, 0.0),
                1.0,
                &hidden,
            )
            .pick(x, y)
            .map(|hit| hit.pixel)
        };
        // Seen from behind, the outside starts at the player's left, where the strip before it is
        let outside = pick(180.0, 0.0, 400.0 - 4.5 * 23.0, 400.0);
        assert_eq!(outside.map(|pixel| pixel.0), Some(1));
        let row = |yaw: f64| {
            (0..800).filter_map(|x| pick(yaw, 0.0, x as f64, 400.0)).map(|pixel| pixel.0).fold(
                Vec::new(),
                |mut columns, column| {
                    if columns.last() != Some(&column) {
                        columns.push(column);
                    }
                    columns
                },
            )
        };
        assert_eq!(row(-140.0), (0..=10).collect::<Vec<_>>(), "the player's left, and then the outside");
        assert_eq!(row(140.0), (1..=11).collect::<Vec<_>>(), "the outside, and then the player's right");
    }

    /// Where each corner of a part is, and what's drawn there. `mirrored` tells it for the part
    /// as it'd be on the player's other side.
    fn corners(part: &BodyPartDef, mirrored: bool) -> Vec<Vec<[i64; 5]>> {
        let whole = |value: f64| (value * 1000.0).round() as i64;
        let mut faces: Vec<_> = (part.to_quads(true).iter())
            .map(|quad| {
                let side = if mirrored { -1.0 } else { 1.0 };
                let corner = |(at, uv): (&V3, &(f64, f64))| [at.x * side, at.y, at.z, uv.0, uv.1].map(whole);
                let mut corners: Vec<_> = quad.verts.iter().zip(&quad.uvs).map(corner).collect();
                corners.sort_unstable();
                corners
            })
            .collect();
        faces.sort_unstable();
        faces
    }

    /// The game flips the whole box over, with the narrow sides of it.
    #[test]
    fn mirrored_parts_are_mirrored_on_every_side() {
        let worn = WornCape {
            wings: true,
            overlay: false,
            see_through: true,
            scale: 1,
        };
        let wings: Vec<_> = worn.parts().collect();
        let [left, right] = wings.as_slice() else {
            panic!("there are two wings")
        };
        assert!(right.flip_x && !left.flip_x);
        assert_eq!(corners(right, false), corners(left, true));

        // Skins from before the left limbs had a place of their own
        let limb = |part_type| LEGACY_PLAYER_MODEL.iter().find(|part| part.part_type == part_type).unwrap();
        for (right, left) in [
            (BodyPartType::RightArm, BodyPartType::LeftArm),
            (BodyPartType::RightLeg, BodyPartType::LeftLeg),
        ] {
            assert_eq!(corners(limb(left), false), corners(limb(right), true), "{left:?}");
        }
    }

    #[test]
    fn hidden_parts_are_left_out() {
        let hidden = [BodyPartType::Head, BodyPartType::HeadOverlay];
        let pose = IdlePose::default();
        let pick = |hidden: &[BodyPartType]| {
            SkinProjection::new(
                SkinVariant::Classic,
                None,
                None,
                400.0,
                600.0,
                0.0,
                0.0,
                0.0,
                &pose,
                (0.0, 0.0),
                1.0,
                hidden,
            )
            .pick(200.0, 80.0)
        };
        assert_eq!(pick(&[]).map(|hit| hit.part), Some(BodyPartType::HeadOverlay));
        assert_eq!(pick(&hidden[1..]).map(|hit| hit.part), Some(BodyPartType::Head));
        assert_eq!(pick(&hidden), None);
    }

    #[test]
    fn only_the_arms_differ_between_models() {
        let widths = |slim| skin_boxes(slim).map(|part| (part.part, part.width)).collect::<Vec<_>>();
        for (classic, slim) in widths(false).into_iter().zip(widths(true)) {
            let is_arm = matches!(classic.0, BodyPartType::RightArm | BodyPartType::LeftArm)
                || matches!(classic.0, BodyPartType::RightArmOverlay | BodyPartType::LeftArmOverlay);
            assert_eq!(classic.0, slim.0);
            assert_eq!(slim.1, if is_arm { 3 } else { classic.1 });
        }
    }
}
