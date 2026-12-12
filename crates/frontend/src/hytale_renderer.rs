//! Draws a Hytale player, as the backend puts it together, on the CPU.
//!
//! The same approach as [`crate::skin_renderer`] takes for Minecraft: an orthographic view, a
//! depth buffer, nearest-texel sampling and the same two lights, so the two games' players look
//! at home side by side. What differs is the model. A Hytale player is a tree of bones, each with
//! a quaternion, carrying boxes and flat quads of any size, and it's posed by the game's own idle
//! animation with a glance around added on top.

use bridge::hytale_character::{
    CharacterAnimation, CharacterFace, CharacterShape, CharacterShapeKind, CharacterTexture, FaceTexture,
    HytaleCharacter,
};
use image::{Pixel, Rgba, RgbaImage};

/// How long one round of the idle animation takes, in seconds: a calm breath, as the Minecraft
/// player takes one.
const IDLE_SECONDS: f64 = 3.6;

/// From the soles to the top of the head, in model units, as the 0.8 player is modelled. The view
/// is framed on the body rather than on what's worn, so a hat doesn't shrink the player.
const BODY_HEIGHT: f64 = 121.0;
/// How much of the image's height the body takes: a little less than the Minecraft player does,
/// leaving room for a hat under the nameplate.
const BODY_SHARE: f64 = 0.78;
/// Where the soles are, as a share of the image's height from the top: where the Minecraft
/// player's are, so the launch button covers both the same way.
const FEET_AT: f64 = 0.962;
/// Room for the arms and a cape at any angle.
pub const ASPECT_RATIO: f64 = 0.56;

/// Model units per nameplate texel: the same share of the body as on the Minecraft player.
const NAMEPLATE_SCALE: f64 = 0.22 * BODY_HEIGHT / 32.0;
/// The gap between the top of whatever's on the head and the plate.
const NAMEPLATE_GAP: f64 = 6.0;
/// How close the plate's top may come to the top of the image, in model units. A taller hat
/// goes behind the plate rather than pushing it out of view.
const NAMEPLATE_HEADROOM: f64 = 2.0;

/// Below this, a texel is a hole in the part.
const ALPHA_CUTOFF: u8 = 128;

/// Where the player stands and looks, beyond the angle it's viewed from.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct HytalePose {
    /// Seconds into the idle animation; it loops.
    pub time: f64,
    /// Degrees the head is tilted back; positive looks up.
    pub head_pitch: f64,
    /// Degrees the head is turned; positive turns it to the player's left.
    pub head_yaw: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct V3 {
    x: f64,
    y: f64,
    z: f64,
}

impl V3 {
    const ZERO: Self = Self::new(0.0, 0.0, 0.0);

    const fn new(x: f64, y: f64, z: f64) -> Self {
        Self { x, y, z }
    }

    fn from(v: [f32; 3]) -> Self {
        Self::new(v[0] as f64, v[1] as f64, v[2] as f64)
    }

    fn add(self, o: Self) -> Self {
        Self::new(self.x + o.x, self.y + o.y, self.z + o.z)
    }

    fn sub(self, o: Self) -> Self {
        Self::new(self.x - o.x, self.y - o.y, self.z - o.z)
    }

    fn mul(self, o: Self) -> Self {
        Self::new(self.x * o.x, self.y * o.y, self.z * o.z)
    }

    fn scale(self, s: f64) -> Self {
        Self::new(self.x * s, self.y * s, self.z * s)
    }

    fn dot(self, o: Self) -> f64 {
        self.x * o.x + self.y * o.y + self.z * o.z
    }

    fn cross(self, o: Self) -> Self {
        Self::new(self.y * o.z - self.z * o.y, self.z * o.x - self.x * o.z, self.x * o.y - self.y * o.x)
    }

    fn normalized(self) -> Self {
        let length = self.dot(self).sqrt();
        if length > 1e-12 { self.scale(1.0 / length) } else { self }
    }

    fn lerp(self, o: Self, t: f64) -> Self {
        self.add(o.sub(self).scale(t))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Quat {
    x: f64,
    y: f64,
    z: f64,
    w: f64,
}

impl Quat {
    const IDENTITY: Self = Self {
        x: 0.0,
        y: 0.0,
        z: 0.0,
        w: 1.0,
    };

    fn from(q: [f32; 4]) -> Self {
        Self {
            x: q[0] as f64,
            y: q[1] as f64,
            z: q[2] as f64,
            w: q[3] as f64,
        }
        .normalized()
    }

    fn axis_angle(axis: V3, radians: f64) -> Self {
        let (s, c) = (radians / 2.0).sin_cos();
        Self {
            x: axis.x * s,
            y: axis.y * s,
            z: axis.z * s,
            w: c,
        }
    }

    fn normalized(self) -> Self {
        let length = (self.x * self.x + self.y * self.y + self.z * self.z + self.w * self.w).sqrt();
        if length > 1e-12 {
            Self {
                x: self.x / length,
                y: self.y / length,
                z: self.z / length,
                w: self.w / length,
            }
        } else {
            Self::IDENTITY
        }
    }

    /// `self` then `o`, in `self`'s frame.
    fn mul(self, o: Self) -> Self {
        Self {
            w: self.w * o.w - self.x * o.x - self.y * o.y - self.z * o.z,
            x: self.w * o.x + self.x * o.w + self.y * o.z - self.z * o.y,
            y: self.w * o.y - self.x * o.z + self.y * o.w + self.z * o.x,
            z: self.w * o.z + self.x * o.y - self.y * o.x + self.z * o.w,
        }
    }

    fn slerp(self, mut o: Self, t: f64) -> Self {
        let mut dot = self.x * o.x + self.y * o.y + self.z * o.z + self.w * o.w;
        if dot < 0.0 {
            o = Self {
                x: -o.x,
                y: -o.y,
                z: -o.z,
                w: -o.w,
            };
            dot = -dot;
        }
        if dot > 0.9995 {
            return Self {
                x: self.x + (o.x - self.x) * t,
                y: self.y + (o.y - self.y) * t,
                z: self.z + (o.z - self.z) * t,
                w: self.w + (o.w - self.w) * t,
            }
            .normalized();
        }
        let theta = dot.clamp(-1.0, 1.0).acos();
        let (a, b) = (((1.0 - t) * theta).sin() / theta.sin(), (t * theta).sin() / theta.sin());
        Self {
            x: self.x * a + o.x * b,
            y: self.y * a + o.y * b,
            z: self.z * a + o.z * b,
            w: self.w * a + o.w * b,
        }
    }

    fn matrix(self) -> [[f64; 3]; 3] {
        let Self { x, y, z, w } = self;
        [
            [
                1.0 - 2.0 * (y * y + z * z),
                2.0 * (x * y - z * w),
                2.0 * (x * z + y * w),
            ],
            [
                2.0 * (x * y + z * w),
                1.0 - 2.0 * (x * x + z * z),
                2.0 * (y * z - x * w),
            ],
            [
                2.0 * (x * z - y * w),
                2.0 * (y * z + x * w),
                1.0 - 2.0 * (x * x + y * y),
            ],
        ]
    }
}

/// A rotation and a translation.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Transform {
    m: [[f64; 3]; 3],
    t: V3,
}

impl Transform {
    const IDENTITY: Self = Self {
        m: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        t: V3::ZERO,
    };

    fn new(rotation: Quat, translation: V3) -> Self {
        Self {
            m: rotation.matrix(),
            t: translation,
        }
    }

    fn rotate(&self, v: V3) -> V3 {
        let m = &self.m;
        V3::new(
            m[0][0] * v.x + m[0][1] * v.y + m[0][2] * v.z,
            m[1][0] * v.x + m[1][1] * v.y + m[1][2] * v.z,
            m[2][0] * v.x + m[2][1] * v.y + m[2][2] * v.z,
        )
    }

    fn point(&self, v: V3) -> V3 {
        self.rotate(v).add(self.t)
    }

    /// `self` then `o`, in `self`'s frame.
    fn then(&self, o: &Self) -> Self {
        let mut m = [[0.0; 3]; 3];
        for (row, out) in m.iter_mut().enumerate() {
            for (col, value) in out.iter_mut().enumerate() {
                *value = (0..3).map(|k| self.m[row][k] * o.m[k][col]).sum();
            }
        }
        Self { m, t: self.point(o.t) }
    }

    fn translated(&self, v: V3) -> Self {
        Self {
            m: self.m,
            t: self.point(v),
        }
    }

    fn determinant(&self) -> f64 {
        let m = &self.m;
        m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1]) - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
            + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0])
    }
}

/// The view: turned `yaw` about the vertical, then tilted `pitch` towards the viewer.
fn view_rotation(yaw_deg: f64, pitch_deg: f64) -> Transform {
    let (sy, cy) = yaw_deg.to_radians().sin_cos();
    let (sx, cx) = pitch_deg.to_radians().sin_cos();
    Transform {
        m: [[cy, 0.0, sy], [sx * sy, cx, -sx * cy], [-cx * sy, sx, cx * cy]],
        t: V3::ZERO,
    }
}

/// The corners of a face of a centred box with half-extents of one, anticlockwise as seen from
/// outside, starting bottom left. Textures map onto them as [`CORNER_UVS`] says.
fn face_corners(face: CharacterFace) -> [V3; 4] {
    let c = V3::new;
    match face {
        CharacterFace::Front => [
            c(-1.0, -1.0, 1.0),
            c(1.0, -1.0, 1.0),
            c(1.0, 1.0, 1.0),
            c(-1.0, 1.0, 1.0),
        ],
        CharacterFace::Back => [
            c(1.0, -1.0, -1.0),
            c(-1.0, -1.0, -1.0),
            c(-1.0, 1.0, -1.0),
            c(1.0, 1.0, -1.0),
        ],
        CharacterFace::Right => [
            c(1.0, -1.0, 1.0),
            c(1.0, -1.0, -1.0),
            c(1.0, 1.0, -1.0),
            c(1.0, 1.0, 1.0),
        ],
        CharacterFace::Left => [
            c(-1.0, -1.0, -1.0),
            c(-1.0, -1.0, 1.0),
            c(-1.0, 1.0, 1.0),
            c(-1.0, 1.0, -1.0),
        ],
        CharacterFace::Top => [
            c(-1.0, 1.0, 1.0),
            c(1.0, 1.0, 1.0),
            c(1.0, 1.0, -1.0),
            c(-1.0, 1.0, -1.0),
        ],
        CharacterFace::Bottom => [
            c(-1.0, -1.0, -1.0),
            c(1.0, -1.0, -1.0),
            c(1.0, -1.0, 1.0),
            c(-1.0, -1.0, 1.0),
        ],
    }
}

const CORNER_UVS: [(f64, f64); 4] = [(0.0, 1.0), (1.0, 1.0), (1.0, 0.0), (0.0, 0.0)];

/// A face's size in texture pixels.
fn face_texels(shape: &CharacterShape, face: CharacterFace) -> (f64, f64) {
    let [x, y, z] = shape.size.map(|v| v as f64);
    match shape.kind {
        CharacterShapeKind::Quad(_) => (x, y),
        CharacterShapeKind::Box => match face {
            CharacterFace::Front | CharacterFace::Back => (x, y),
            CharacterFace::Left | CharacterFace::Right => (z, y),
            CharacterFace::Top | CharacterFace::Bottom => (x, z),
        },
    }
}

/// Where a face's corner, `(u, v)` across it from its top left, is in the texture.
fn texel(layout: &FaceTexture, (width, height): (f64, f64), (u, v): (f64, f64)) -> (f64, f64) {
    let [ox, oy] = layout.offset.map(|v| v as f64);
    let tu = if layout.mirror[0] {
        ox - u * width
    } else {
        ox + u * width
    };
    let tv = if layout.mirror[1] {
        oy - v * height
    } else {
        oy + v * height
    };
    let (du, dv) = (tu - ox, tv - oy);
    match layout.angle {
        90 => (ox - dv, oy + du),
        180 => (ox - du, oy - dv),
        270 => (ox + dv, oy - du),
        _ => (tu, tv),
    }
}

/// The half-extents a shape's faces are scaled by. A quad is flat along the way it faces.
fn half_extents(shape: &CharacterShape) -> V3 {
    let [x, y, z] = shape.size.map(|v| v as f64 / 2.0);
    match shape.kind {
        CharacterShapeKind::Box => V3::new(x, y, z),
        CharacterShapeKind::Quad(CharacterFace::Front | CharacterFace::Back) => V3::new(x, y, 0.0),
        CharacterShapeKind::Quad(CharacterFace::Left | CharacterFace::Right) => V3::new(0.0, y, x),
        CharacterShapeKind::Quad(CharacterFace::Top | CharacterFace::Bottom) => V3::new(x, 0.0, y),
    }
}

/// Eases between keyframes, as Hytale's `smooth` keyframes do.
fn ease(t: f64) -> f64 {
    t * t * (3.0 - 2.0 * t)
}

/// The keyframes either side of `frame`, looping, and how far between them it is.
fn surrounding<T: Copy>(keys: &[(f32, T)], frame: f64, duration: f64) -> Option<(T, T, f64)> {
    let first = keys.first()?;
    if keys.len() == 1 {
        return Some((first.1, first.1, 0.0));
    }
    let next_index = keys.iter().position(|(time, _)| *time as f64 > frame);
    let (previous, next, previous_time, next_time) = match next_index {
        Some(0) => {
            let last = keys.last()?;
            (last.1, first.1, last.0 as f64 - duration, first.0 as f64)
        },
        Some(index) => (keys[index - 1].1, keys[index].1, keys[index - 1].0 as f64, keys[index].0 as f64),
        None => {
            let last = keys.last()?;
            (last.1, first.1, last.0 as f64, first.0 as f64 + duration)
        },
    };
    let span = next_time - previous_time;
    let t = if span > 1e-9 {
        ((frame - previous_time) / span).clamp(0.0, 1.0)
    } else {
        0.0
    };
    Some((previous, next, ease(t)))
}

/// Each node's position and orientation change at `time` seconds into the idle animation.
fn sample(animation: &CharacterAnimation, nodes: usize, time: f64) -> Vec<(V3, Quat)> {
    let mut deltas = vec![(V3::ZERO, Quat::IDENTITY); nodes];
    let duration = animation.duration as f64;
    let frame = (time / IDLE_SECONDS * duration).rem_euclid(duration);
    for track in &animation.tracks {
        let Some(delta) = deltas.get_mut(track.node as usize) else {
            continue;
        };
        if let Some((a, b, t)) = surrounding(&track.position, frame, duration) {
            delta.0 = V3::from(a).lerp(V3::from(b), t);
        }
        if let Some((a, b, t)) = surrounding(&track.orientation, frame, duration) {
            delta.1 = Quat::from(a).slerp(Quat::from(b), t);
        }
    }
    deltas
}

/// Every node's frame, posed. `None` for the pose leaves the player as modelled.
fn world_transforms(character: &HytaleCharacter, pose: Option<&HytalePose>) -> Vec<Transform> {
    let nodes = &character.nodes;
    let deltas = match (pose, &character.idle) {
        (Some(pose), Some(idle)) => sample(idle, nodes.len(), pose.time),
        _ => vec![(V3::ZERO, Quat::IDENTITY); nodes.len()],
    };
    // The glance turns the body's own head; parts that stand in for it follow
    let head = nodes.iter().position(|node| &*node.name == "Head" && node.snap_to.is_none());
    let glance = pose.map(|pose| {
        Quat::axis_angle(V3::new(0.0, 1.0, 0.0), pose.head_yaw.to_radians())
            .mul(Quat::axis_angle(V3::new(1.0, 0.0, 0.0), -pose.head_pitch.to_radians()))
    });

    let mut world: Vec<Transform> = Vec::with_capacity(nodes.len());
    for (index, node) in nodes.iter().enumerate() {
        if let Some(bone) = node.snap_to.and_then(|bone| world.get(bone as usize)) {
            world.push(*bone);
            continue;
        }
        let frame = node
            .parent
            .and_then(|parent| {
                Some(world.get(parent as usize)?.translated(V3::from(nodes[parent as usize].child_origin)))
            })
            .unwrap_or(Transform::IDENTITY);
        let (position_delta, orientation_delta) = deltas[index];
        let mut orientation = Quat::from(node.orientation).mul(orientation_delta);
        if Some(index) == head
            && let Some(glance) = glance
        {
            orientation = orientation.mul(glance);
        }
        world.push(frame.then(&Transform::new(orientation, V3::from(node.position).add(position_delta))));
    }
    world
}

/// A face ready to be drawn: corners in model space, and where they are in the texture.
struct Face {
    corners: [V3; 4],
    texels: [(f64, f64); 4],
    texture: u16,
    double_sided: bool,
    unlit: bool,
    /// Whether the corners go round clockwise from outside, which a mirroring stretch does.
    mirrored: bool,
}

fn shape_faces(node_transform: &Transform, shape: &CharacterShape, out: &mut Vec<Face>) {
    let half = half_extents(shape);
    let offset = V3::from(shape.offset);
    let stretch = V3::from(shape.stretch);
    let mirrored = (node_transform.determinant() * stretch.x * stretch.y * stretch.z) < 0.0;
    let quad_face;
    let faces: &[CharacterFace] = match shape.kind {
        CharacterShapeKind::Box => &CharacterFace::ALL,
        CharacterShapeKind::Quad(face) => {
            quad_face = [face];
            &quad_face
        },
    };
    for face in faces {
        let Some(layout) = &shape.faces[face.index()] else {
            continue;
        };
        let size = face_texels(shape, *face);
        let corners = face_corners(*face).map(|corner| node_transform.point(offset.add(corner.mul(half).mul(stretch))));
        out.push(Face {
            corners,
            texels: CORNER_UVS.map(|uv| texel(layout, size, uv)),
            texture: shape.texture,
            double_sided: shape.double_sided,
            unlit: shape.unlit,
            mirrored,
        });
    }
}

/// How high the top of everything the player wears reaches, standing as modelled.
fn top_of(character: &HytaleCharacter) -> f64 {
    let world = world_transforms(character, None);
    let mut faces = Vec::new();
    for (node, transform) in character.nodes.iter().zip(&world) {
        if let Some(shape) = &node.shape {
            shape_faces(transform, shape, &mut faces);
        }
    }
    faces
        .iter()
        .flat_map(|face| face.corners.iter().map(|corner| corner.y))
        .fold(f64::MIN, f64::max)
        .max(BODY_HEIGHT)
}

struct Texture<'a> {
    width: u32,
    height: u32,
    rgba: &'a [u8],
}

impl Texture<'_> {
    fn of(texture: &CharacterTexture) -> Option<Texture<'_>> {
        (texture.rgba.len() >= (texture.width * texture.height * 4) as usize).then_some(Texture {
            width: texture.width,
            height: texture.height,
            rgba: &texture.rgba,
        })
    }

    fn get(&self, u: f64, v: f64) -> Option<Rgba<u8>> {
        let x = u.floor();
        let y = v.floor();
        if x < 0.0 || y < 0.0 || x >= self.width as f64 || y >= self.height as f64 {
            return None;
        }
        let index = ((y as u32 * self.width + x as u32) * 4) as usize;
        let p = &self.rgba[index..index + 4];
        Some(Rgba([p[0], p[1], p[2], p[3]]))
    }
}

#[inline]
fn edge(a: (f64, f64), b: (f64, f64), p: (f64, f64)) -> f64 {
    (b.0 - a.0) * (p.1 - a.1) - (b.1 - a.1) * (p.0 - a.0)
}

/// Draws a triangle given in pixels, `z` growing towards the viewer.
#[allow(clippy::too_many_arguments)]
fn rasterize_triangle(
    v: [V3; 3],
    uv: [(f64, f64); 3],
    texture: &Texture,
    shade: u8,
    blend: bool,
    output: &mut RgbaImage,
    depth: &mut [f64],
) {
    let (width, height) = (output.width(), output.height());
    let min_x = v.iter().map(|v| v.x).fold(f64::MAX, f64::min).floor().max(0.0) as i64;
    let max_x = v.iter().map(|v| v.x).fold(f64::MIN, f64::max).ceil().min(width as f64 - 1.0) as i64;
    let min_y = v.iter().map(|v| v.y).fold(f64::MAX, f64::min).floor().max(0.0) as i64;
    let max_y = v.iter().map(|v| v.y).fold(f64::MIN, f64::max).ceil().min(height as f64 - 1.0) as i64;
    let p = v.map(|v| (v.x, v.y));
    let area = edge(p[0], p[1], p[2]);
    if area.abs() < 1e-9 {
        return;
    }
    let inverse = 1.0 / area;
    // Texels are sampled a hair inside the face, so its edges don't pick up the neighbouring ones
    let centre_u = (uv[0].0 + uv[1].0 + uv[2].0) / 3.0;
    let centre_v = (uv[0].1 + uv[1].1 + uv[2].1) / 3.0;
    for y in min_y..=max_y {
        for x in min_x..=max_x {
            let point = (x as f64 + 0.5, y as f64 + 0.5);
            let w0 = edge(p[1], p[2], point) * inverse;
            let w1 = edge(p[2], p[0], point) * inverse;
            let w2 = 1.0 - w0 - w1;
            if w0 < 0.0 || w1 < 0.0 || w2 < 0.0 {
                continue;
            }
            let z = w0 * v[0].z + w1 * v[1].z + w2 * v[2].z;
            let index = (y as u32 * width + x as u32) as usize;
            if z < depth[index] {
                continue;
            }
            let u = w0 * uv[0].0 + w1 * uv[1].0 + w2 * uv[2].0;
            let t = w0 * uv[0].1 + w1 * uv[1].1 + w2 * uv[2].1;
            let u = u + (centre_u - u).signum() * 1e-4;
            let t = t + (centre_v - t).signum() * 1e-4;
            let Some(mut pixel) = texture.get(u, t) else {
                continue;
            };
            if blend {
                if pixel[3] == 0 {
                    continue;
                }
                output.get_pixel_mut(x as u32, y as u32).blend(&pixel);
            } else {
                if pixel[3] < ALPHA_CUTOFF {
                    continue;
                }
                for channel in 0..3 {
                    pixel[channel] = ((pixel[channel] as u16 * shade as u16) / 255) as u8;
                }
                pixel[3] = 255;
                output.put_pixel(x as u32, y as u32, pixel);
            }
            depth[index] = z;
        }
    }
}

/// Where the player stands in an image, at a zoom of one.
struct Frame {
    /// Pixels per model unit.
    scale: f64,
    /// The height above the soles that's in the middle of the image.
    centre: f64,
    /// The height above the soles at the top of the image.
    top: f64,
}

impl Frame {
    fn new(width: u32, height: u32) -> Self {
        let height = (height as f64).min(width as f64 / ASPECT_RATIO);
        let scale = height * BODY_SHARE / BODY_HEIGHT;
        let top = FEET_AT * height / scale;
        Self {
            scale,
            centre: top - height / 2.0 / scale,
            top,
        }
    }
}

/// Renders `character` into an image `width` by `height`, viewed from `yaw` and `pitch` degrees
/// round, with `nameplate` floating over its head.
#[allow(clippy::too_many_arguments)]
pub fn render_hytale_3d(
    character: &HytaleCharacter,
    width: u32,
    height: u32,
    yaw_deg: f64,
    pitch_deg: f64,
    pose: &HytalePose,
    nameplate: Option<&str>,
    zoom: f64,
) -> Option<RgbaImage> {
    if width == 0 || height == 0 || width.checked_mul(height)? > 16 * 1024 * 1024 {
        return None;
    }
    let textures: Vec<Option<Texture>> = character.textures.iter().map(Texture::of).collect();
    let world = world_transforms(character, Some(pose));
    let mut faces = Vec::new();
    for (node, transform) in character.nodes.iter().zip(&world) {
        if let Some(shape) = &node.shape {
            shape_faces(transform, shape, &mut faces);
        }
    }

    let view = view_rotation(yaw_deg, pitch_deg);
    let frame = Frame::new(width, height);
    let to_screen = |v: V3| {
        let r = view.rotate(V3::new(v.x, v.y - frame.centre, v.z));
        V3::new(
            width as f64 / 2.0 + r.x * frame.scale * zoom,
            height as f64 / 2.0 - r.y * frame.scale * zoom,
            r.z,
        )
    };

    let light0 = V3::new(0.16169041669088866, 0.8084520834544432, -0.5659164584181102);
    let light1 = V3::new(-0.16169041669088866, 0.8084520834544432, 0.5659164584181102);

    let mut output = RgbaImage::new(width, height);
    let mut depth = vec![f64::MIN; (width * height) as usize];
    for face in &faces {
        let Some(Some(texture)) = textures.get(face.texture as usize) else {
            continue;
        };
        let screen = face.corners.map(to_screen);
        // Facing the viewer when the corners go round anticlockwise on screen, which has y down
        let winding = edge((screen[0].x, screen[0].y), (screen[1].x, screen[1].y), (screen[2].x, screen[2].y))
            + edge((screen[0].x, screen[0].y), (screen[2].x, screen[2].y), (screen[3].x, screen[3].y));
        let facing = (winding < 0.0) != face.mirrored;
        if !facing && !face.double_sided {
            continue;
        }
        let shade = if face.unlit {
            255
        } else {
            let mut normal = view
                .rotate(face.corners[1].sub(face.corners[0]).cross(face.corners[3].sub(face.corners[0])))
                .normalized();
            if face.mirrored {
                normal = normal.scale(-1.0);
            }
            if !facing {
                normal = normal.scale(-1.0);
            }
            let light = (normal.dot(light0).clamp(0.0, 1.0) + normal.dot(light1).clamp(0.0, 1.0)).min(1.0);
            ((light * 0.4 + 0.6).clamp(0.0, 1.0) * 255.0) as u8
        };
        let uv = face.texels;
        rasterize_triangle(
            [screen[0], screen[1], screen[2]],
            [uv[0], uv[1], uv[2]],
            texture,
            shade,
            false,
            &mut output,
            &mut depth,
        );
        rasterize_triangle(
            [screen[0], screen[2], screen[3]],
            [uv[0], uv[2], uv[3]],
            texture,
            shade,
            false,
            &mut output,
            &mut depth,
        );
    }

    if let Some(text) = nameplate.filter(|text| !text.is_empty()) {
        let plate = crate::pixel_font::render_nameplate(text);
        let texture = Texture {
            width: plate.width(),
            height: plate.height(),
            rgba: plate.as_raw(),
        };
        let (texels_wide, texels_high) = (plate.width() as f64, plate.height() as f64);
        // Keep long profile names inside the image even when facing the viewer.
        let plate_scale = NAMEPLATE_SCALE.min(width as f64 * 0.96 / (texels_wide * frame.scale * zoom));
        let half_width = texels_wide * plate_scale / 2.0;
        let plate_height = texels_high * plate_scale;
        let bottom = (top_of(character) + NAMEPLATE_GAP).min(frame.top - NAMEPLATE_HEADROOM - plate_height);
        let top = bottom + plate_height;
        // Upright over the head, turning with the player, unlit so it reads from any angle
        let corners = [
            V3::new(-half_width, top, 0.0),
            V3::new(half_width, top, 0.0),
            V3::new(half_width, bottom, 0.0),
            V3::new(-half_width, bottom, 0.0),
        ]
        .map(to_screen);
        let uv = [
            (0.0, 0.0),
            (texels_wide, 0.0),
            (texels_wide, texels_high),
            (0.0, texels_high),
        ];
        depth.fill(f64::MIN);
        rasterize_triangle(
            [corners[0], corners[1], corners[2]],
            [uv[0], uv[1], uv[2]],
            &texture,
            255,
            true,
            &mut output,
            &mut depth,
        );
        rasterize_triangle(
            [corners[0], corners[2], corners[3]],
            [uv[0], uv[2], uv[3]],
            &texture,
            255,
            true,
            &mut output,
            &mut depth,
        );
    }

    Some(output)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use bridge::hytale_character::{AnimationTrack, CharacterNode};

    use super::*;

    fn node<'a>(character: &'a HytaleCharacter, name: &str) -> &'a CharacterNode {
        character.nodes.iter().find(|node| &*node.name == name).unwrap()
    }

    fn solid(rgba: [u8; 4]) -> CharacterTexture {
        CharacterTexture {
            width: 64,
            height: 64,
            rgba: rgba.repeat(64 * 64).into(),
        }
    }

    fn cube(texture: u16, size: f32) -> CharacterShape {
        CharacterShape {
            kind: CharacterShapeKind::Box,
            offset: [0.0, size / 2.0, 0.0],
            stretch: [1.0; 3],
            size: [size; 3],
            faces: [Some(FaceTexture::default()); 6],
            double_sided: false,
            unlit: true,
            texture,
        }
    }

    fn bone(name: &str, parent: Option<u16>, position: [f32; 3], shape: Option<CharacterShape>) -> CharacterNode {
        CharacterNode {
            name: name.into(),
            parent,
            snap_to: None,
            position,
            orientation: [0.0, 0.0, 0.0, 1.0],
            child_origin: shape.as_ref().map(|shape| shape.offset).unwrap_or_default(),
            shape,
        }
    }

    /// A red block of a body with a green block of a head on top.
    fn character() -> HytaleCharacter {
        HytaleCharacter {
            nodes: vec![
                bone("Pelvis", None, [0.0, 0.0, 0.0], Some(cube(0, 60.0))),
                bone("Head", Some(0), [0.0, 30.0, 0.0], Some(cube(1, 30.0))),
            ]
            .into(),
            textures: vec![solid([255, 0, 0, 255]), solid([0, 255, 0, 255])].into(),
            idle: None,
        }
    }

    fn at(image: &RgbaImage, x: u32, y: u32) -> [u8; 4] {
        image.get_pixel(x, y).0
    }

    #[test]
    fn children_hang_off_their_parents_shape() {
        let character = character();
        let world = world_transforms(&character, None);
        // The head's frame starts at the pelvis's shape centre (30 up) and its pivot 30 above that
        assert_eq!(world[1].t, V3::new(0.0, 60.0, 0.0));
    }

    /// The image row a height above the soles lands on, seen straight on at a zoom of one.
    fn row(width: u32, height: u32, y: f64) -> u32 {
        let frame = Frame::new(width, height);
        (height as f64 / 2.0 - (y - frame.centre) * frame.scale) as u32
    }

    #[test]
    fn the_body_is_drawn_with_its_head_on_top() {
        let character = character();
        let (width, height) = (112, 200);
        let image = render_hytale_3d(&character, width, height, 0.0, 0.0, &HytalePose::default(), None, 1.0).unwrap();
        // The body is 60 tall from the soles, the head 30 on top of it
        assert_eq!(at(&image, 56, row(width, height, 30.0)), [255, 0, 0, 255]);
        assert_eq!(at(&image, 56, row(width, height, 75.0)), [0, 255, 0, 255]);
        assert_eq!(at(&image, 56, row(width, height, 100.0))[3], 0, "nothing above the head");
        assert_eq!(at(&image, 2, row(width, height, 30.0))[3], 0, "nothing beside the body");
        // The soles are where the Minecraft player's are
        assert_eq!(row(width, height, 0.0), (FEET_AT * height as f64) as u32);
    }

    #[test]
    fn turning_shows_the_sides_and_the_back_is_never_drawn_over_the_front() {
        let mut character = character();
        let mut body = cube(0, 60.0);
        body.faces = [None; 6];
        body.faces[CharacterFace::Front.index()] = Some(FaceTexture::default());
        let mut nodes = character.nodes.to_vec();
        nodes[0].shape = Some(body);
        character.nodes = nodes.into();
        let front = render_hytale_3d(&character, 112, 200, 0.0, 0.0, &HytalePose::default(), None, 1.0).unwrap();
        assert_eq!(at(&front, 56, row(112, 200, 30.0))[3], 255);
        let back = render_hytale_3d(&character, 112, 200, 180.0, 0.0, &HytalePose::default(), None, 1.0).unwrap();
        assert_eq!(at(&back, 56, row(112, 200, 30.0))[3], 0, "the front isn't seen from behind");
    }

    #[test]
    fn the_head_glances_round() {
        let character = character();
        let pose = HytalePose {
            head_yaw: 90.0,
            ..HytalePose::default()
        };
        let world = world_transforms(&character, Some(&pose));
        // Turned to the player's left, the head's forward points along +X
        let forward = world[1].rotate(V3::new(0.0, 0.0, 1.0));
        assert!((forward.x - 1.0).abs() < 1e-9 && forward.z.abs() < 1e-9);
        let up = HytalePose {
            head_pitch: 30.0,
            ..HytalePose::default()
        };
        let forward = world_transforms(&character, Some(&up))[1].rotate(V3::new(0.0, 0.0, 1.0));
        assert!(forward.y > 0.4, "looking up");
    }

    #[test]
    fn the_idle_animation_loops_smoothly() {
        let mut character = character();
        character.idle = Some(Arc::new(CharacterAnimation {
            duration: 60.0,
            tracks: vec![AnimationTrack {
                node: 0,
                position: vec![(0.0, [0.0, 0.0, 0.0]), (30.0, [0.0, -2.0, 0.0])],
                orientation: Vec::new(),
            }],
        }));
        let height = |time: f64| {
            world_transforms(
                &character,
                Some(&HytalePose {
                    time,
                    ..Default::default()
                }),
            )[0]
            .t
            .y
        };
        assert_eq!(height(0.0), 0.0);
        assert!((height(IDLE_SECONDS / 2.0) + 2.0).abs() < 1e-9);
        assert!((height(IDLE_SECONDS) - height(0.0)).abs() < 1e-9, "loops");
        // Wrapping from the last key back to the first eases too
        let quarter = height(IDLE_SECONDS * 0.75);
        assert!((quarter + 1.0).abs() < 1e-9);
        let mut previous = height(0.0);
        for step in 1..=100 {
            let next = height(IDLE_SECONDS * step as f64 / 100.0);
            assert!((next - previous).abs() < 0.1, "no jumps");
            previous = next;
        }
    }

    #[test]
    fn texels_follow_mirroring_and_turning() {
        let layout = FaceTexture {
            offset: [10.0, 20.0],
            mirror: [false, false],
            angle: 0,
        };
        assert_eq!(texel(&layout, (4.0, 2.0), (1.0, 1.0)), (14.0, 22.0));
        let mirrored = FaceTexture {
            mirror: [true, false],
            ..layout
        };
        assert_eq!(texel(&mirrored, (4.0, 2.0), (1.0, 1.0)), (6.0, 22.0));
        let turned = FaceTexture { angle: 90, ..layout };
        assert_eq!(texel(&turned, (4.0, 2.0), (1.0, 0.0)), (10.0, 24.0));
        let upside_down = FaceTexture { angle: 180, ..layout };
        assert_eq!(texel(&upside_down, (4.0, 2.0), (1.0, 1.0)), (6.0, 18.0));
        let other_way = FaceTexture { angle: 270, ..layout };
        assert_eq!(texel(&other_way, (4.0, 2.0), (0.0, 1.0)), (12.0, 20.0));
    }

    #[test]
    fn snapped_nodes_follow_their_bone() {
        let mut character = character();
        let mut nodes = character.nodes.to_vec();
        let mut piece = bone("Head", Some(0), [50.0, 50.0, 50.0], None);
        piece.snap_to = Some(1);
        piece.child_origin = nodes[1].child_origin;
        nodes.push(piece);
        character.nodes = nodes.into();
        let pose = HytalePose {
            head_yaw: 40.0,
            ..HytalePose::default()
        };
        let world = world_transforms(&character, Some(&pose));
        assert_eq!(world[2], world[1]);
        assert_eq!(node(&character, "Pelvis").parent, None);
    }

    #[test]
    fn the_nameplate_floats_over_the_head() {
        let character = character();
        let (width, height) = (224, 400);
        let image = render_hytale_3d(&character, width, height, 0.0, 0.0, &HytalePose::default(), Some("Someone"), 1.0)
            .unwrap();
        let head_top = row(width, height, 90.0);
        let plate_rows: Vec<u32> = (0..head_top).filter(|y| (0..width).any(|x| at(&image, x, *y)[3] > 0)).collect();
        assert!(plate_rows.len() > 4, "the plate is drawn above the head");
        assert!(plate_rows[0] > 0, "and stays in view");
    }

    #[test]
    fn a_tall_hat_goes_behind_the_plate_rather_than_pushing_it_out_of_view() {
        let mut character = character();
        let mut nodes = character.nodes.to_vec();
        nodes.push(bone("Hat", Some(1), [0.0, 15.0, 0.0], Some(cube(0, 80.0))));
        character.nodes = nodes.into();
        let (width, height) = (224, 400);
        let image = render_hytale_3d(&character, width, height, 0.0, 0.0, &HytalePose::default(), Some("Someone"), 1.0)
            .unwrap();
        let first_row = (0..height).find(|y| (0..width).any(|x| at(&image, x, *y)[3] > 0)).unwrap();
        // The hat itself runs off the top, but the plate's backing is drawn over it
        assert_eq!(first_row, 0);
        let plate =
            (0..height).find(|y| (0..width).any(|x| at(&image, x, *y) != [255, 0, 0, 255] && at(&image, x, *y)[3] > 0));
        assert!(plate.is_some_and(|y| y > 0 && y < 20));
    }
}
