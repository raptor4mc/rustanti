// Luanti client camera slice (upstream: src/client/camera.h/.cpp — the
// math core: view matrix, perspective projection, frustum culling).
//
// SPDX-License-Identifier: LGPL-2.1-or-later
#![forbid(unsafe_code)]
#![deny(clippy::unwrap_used, clippy::expect_used)]
#![allow(clippy::needless_range_loop)]

//! [`ClientCamera`] owns the player position/orientation the server drives
//! via `TOCLIENT_MOVE_PLAYER` plus local look input, and derives the three
//! things the render path and the block-culling path need:
//!
//! * the view matrix (world → camera space),
//! * the perspective projection matrix (Irrlicht's
//!   `buildProjectionMatrixPerspectiveFovLH` layout — Luanti is left-handed,
//!   0..1 depth, y-down clip space),
//! * the view frustum as six world-space planes (Gribb–Hartmann extraction
//!   from `view * proj`), with sphere/AABB culling helpers (the
//!   `SViewFrustum` role).
//!
//! Matrices are row-major `f32[16]` (Irrlicht `CMatrix4` layout, index =
//! row*4+col) so they push straight into the world shader's uniform path.

/// One world-space frustum plane: `dot(normal, p) + d >= 0` means `p` is
/// on the visible side.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FrustumPlane {
    pub normal: [f32; 3],
    pub d: f32,
}

impl FrustumPlane {
    const ZERO: FrustumPlane = FrustumPlane {
        normal: [0.0, 0.0, 1.0],
        d: 0.0,
    };

    /// Signed distance of a point to the plane.
    pub fn distance(&self, p: [f32; 3]) -> f32 {
        self.normal[0] * p[0] + self.normal[1] * p[1] + self.normal[2] * p[2] + self.d
    }
}

/// The client camera: position, look angles, projection parameters.
///
/// Yaw convention: radians, 0 looks along +Z, positive yaw rotates toward
/// +X (upstream's yaw direction-vector math). Pitch: radians, positive
/// looks up.
pub struct ClientCamera {
    /// Eye position in world space (map nodes: 1.0 = one node).
    position: [f32; 3],
    yaw: f32,
    pitch: f32,
    /// Vertical FOV in radians (as the projection uses it).
    fov_radians: f32,
    /// viewport width / height.
    aspect: f32,
    z_near: f32,
    z_far: f32,
    /// Dirty flag: matrices are rebuilt lazily in [`ClientCamera::matrices`].
    dirty: bool,
    cached_view: [f32; 16],
    cached_proj: [f32; 16],
    cached_viewproj: [f32; 16],
    cached_frustum: [FrustumPlane; 6],
}

impl ClientCamera {
    pub fn new(fov_radians: f32, aspect: f32, z_near: f32, z_far: f32) -> Self {
        ClientCamera {
            position: [0.0; 3],
            yaw: 0.0,
            pitch: 0.0,
            fov_radians: fov_radians.clamp(0.001, std::f32::consts::PI - 0.001),
            aspect: if aspect > 0.0 { aspect } else { 1.0 },
            z_near: z_near.max(0.001),
            z_far: z_far.max(0.001),
            dirty: true,
            cached_view: [0.0; 16],
            cached_proj: [0.0; 16],
            cached_viewproj: [0.0; 16],
            cached_frustum: [FrustumPlane::ZERO; 6],
        }
    }

    pub fn position(&self) -> [f32; 3] {
        self.position
    }

    pub fn yaw(&self) -> f32 {
        self.yaw
    }

    pub fn pitch(&self) -> f32 {
        self.pitch
    }

    pub fn fov_radians(&self) -> f32 {
        self.fov_radians
    }

    pub fn aspect(&self) -> f32 {
        self.aspect
    }

    /// Teleport (server `TOCLIENT_MOVE_PLAYER`, or spawn).
    pub fn set_position(&mut self, x: f32, y: f32, z: f32) {
        self.position = [x, y, z];
        self.dirty = true;
    }

    /// Server-driven look (radians).
    pub fn set_look(&mut self, yaw: f32, pitch: f32) {
        self.yaw = normalize_angle(yaw);
        self.pitch = pitch.clamp(-std::f32::consts::FRAC_PI_2, std::f32::consts::FRAC_PI_2);
        self.dirty = true;
    }

    /// Local look input (mouse).
    pub fn add_look(&mut self, d_yaw: f32, d_pitch: f32) {
        self.set_look(self.yaw + d_yaw, self.pitch + d_pitch);
    }

    pub fn set_fov(&mut self, fov_radians: f32) {
        self.fov_radians = fov_radians.clamp(0.001, std::f32::consts::PI - 0.001);
        self.dirty = true;
    }

    pub fn set_aspect(&mut self, aspect: f32) {
        self.aspect = if aspect > 0.0 { aspect } else { 1.0 };
        self.dirty = true;
    }

    pub fn set_clip_planes(&mut self, z_near: f32, z_far: f32) {
        self.z_near = z_near.max(0.001);
        self.z_far = z_far.max(self.z_near + 0.001);
        self.dirty = true;
    }

    /// Movement direction basis vectors of the current look angles:
    /// forward (the horizontal walk direction, upstream's
    /// `LocalPlayer::updateSpeed` horizontal basis) and right. Returns
    /// `(forward, right)`, both unit length.
    pub fn movement_basis(&self) -> ([f32; 3], [f32; 3]) {
        let sin = self.yaw.sin();
        let cos = self.yaw.cos();
        ([sin, 0.0, cos], [cos, 0.0, -sin])
    }

    /// Full look direction (unit vector, includes pitch).
    pub fn look_direction(&self) -> [f32; 3] {
        let sin_yaw = self.yaw.sin();
        let cos_yaw = self.yaw.cos();
        let sin_pitch = self.pitch.sin();
        let cos_pitch = self.pitch.cos();
        [sin_yaw * cos_pitch, sin_pitch, cos_yaw * cos_pitch]
    }

    /// `(view, proj)` rebuilt if dirty. Row-major Irrlicht `CMatrix4`
    /// layout.
    pub fn matrices(&mut self) -> ([f32; 16], [f32; 16]) {
        if self.dirty {
            self.rebuild();
            self.dirty = false;
        }
        (self.cached_view, self.cached_proj)
    }

    /// The six world-space frustum planes: order is left, right, bottom,
    /// top, near, far (Gribb–Hartmann over `view * proj`).
    pub fn frustum(&mut self) -> [FrustumPlane; 6] {
        if self.dirty {
            self.rebuild();
            self.dirty = false;
        }
        self.cached_frustum
    }

    /// Combined view-projection (for shader upload paths that want one
    /// matrix).
    pub fn viewproj(&mut self) -> [f32; 16] {
        if self.dirty {
            self.rebuild();
            self.dirty = false;
        }
        self.cached_viewproj
    }

    /// Frustum-sphere test: `true` when the sphere is (at least partly)
    /// visible — not fully behind any plane. Mirrors upstream's
    /// conservative per-plane culling.
    pub fn is_sphere_visible(&mut self, center: [f32; 3], radius: f32) -> bool {
        if self.dirty {
            self.rebuild();
            self.dirty = false;
        }
        self.cached_frustum
            .iter()
            .all(|p| p.distance(center) >= -radius)
    }

    /// Frustum-AABB test: `true` when the box is not fully behind any
    /// plane (upstream `SViewFrustum::getAABBoxRelation != BACK`).
    pub fn is_box_visible(&mut self, min: [f32; 3], max: [f32; 3]) -> bool {
        if self.dirty {
            self.rebuild();
            self.dirty = false;
        }
        self.cached_frustum.iter().all(|p| {
            // farthest point of the box along the plane normal: if even
            // that is on the negative side, the whole box is behind the
            // plane (upstream `getAABBoxRelation == BACK` culling)
            let fp = [
                if p.normal[0] >= 0.0 { max[0] } else { min[0] },
                if p.normal[1] >= 0.0 { max[1] } else { min[1] },
                if p.normal[2] >= 0.0 { max[2] } else { min[2] },
            ];
            p.distance(fp) >= 0.0
        })
    }

    /* ---------- internals ---------- */

    fn rebuild(&mut self) {
        self.cached_view = build_view_matrix(self.position, self.yaw, self.pitch);
        self.cached_proj = build_projection_matrix(
            self.fov_radians,
            self.aspect,
            self.z_near,
            self.z_far,
        );
        self.cached_viewproj = mul_row_major(&self.cached_view, &self.cached_proj);
        self.cached_frustum = extract_frustum_planes(&self.cached_viewproj);
    }
}

fn normalize_angle(a: f32) -> f32 {
    let two_pi = 2.0 * std::f32::consts::PI;
    let mut a = a % two_pi;
    if a < 0.0 {
        a += two_pi;
    }
    a
}

fn mul_row_major(a: &[f32; 16], b: &[f32; 16]) -> [f32; 16] {
    let mut out = [0.0f32; 16];
    for r in 0..4 {
        for c in 0..4 {
            let mut s = 0.0;
            for k in 0..4 {
                s += a[r * 4 + k] * b[k * 4 + c];
            }
            out[r * 4 + c] = s;
        }
    }
    out
}

/// View matrix: world → camera space for a left-handed system looking
/// along `look_direction()` from `position`, in Irrlicht's row-major /
/// row-vector convention (`p' = p · V`, translation in the last row —
/// `CMatrix4::setTranslation` layout). The rotation block is the
/// transposed camera basis (right, up, −forward as columns).
pub fn build_view_matrix(position: [f32; 3], yaw: f32, pitch: f32) -> [f32; 16] {
    let sin_yaw = yaw.sin();
    let cos_yaw = yaw.cos();
    let sin_pitch = pitch.sin();
    let cos_pitch = pitch.cos();

    // Camera basis (world-space, as the matrix columns): right, up,
    // forward. In the Irrlicht LH convention the camera looks down its
    // +Z, so the third basis vector is the look direction itself.
    let r0 = [cos_yaw, 0.0, -sin_yaw];
    let r1 = [-sin_yaw * sin_pitch, cos_pitch, -cos_yaw * sin_pitch];
    let r2 = [sin_yaw * cos_pitch, sin_pitch, cos_yaw * cos_pitch];
    [
        r0[0], r1[0], r2[0], 0.0, //
        r0[1], r1[1], r2[1], 0.0, //
        r0[2], r1[2], r2[2], 0.0, //
        -(r0[0] * position[0] + r0[1] * position[1] + r0[2] * position[2]),
        -(r1[0] * position[0] + r1[1] * position[1] + r1[2] * position[2]),
        -(r2[0] * position[0] + r2[1] * position[1] + r2[2] * position[2]),
        1.0,
    ]
}

/// Left-handed perspective projection, Irrlicht
/// `buildProjectionMatrixPerspectiveFovLH` layout (row-major, y-down clip
/// space, 0..1 depth):
/// `[x] = w, [y] = -h, [z] = zfar/(zfar-znear), [w_z] = 1,
///  [z translation] = -z_near*zfar/(zfar-znear)`.
pub fn build_projection_matrix(fov_radians: f32, aspect: f32, z_near: f32, z_far: f32) -> [f32; 16] {
    let h = 1.0 / (fov_radians * 0.5).tan();
    let w = h / aspect;
    let mut m = [0.0f32; 16];
    m[0] = w;
    m[5] = -h;
    m[10] = z_far / (z_far - z_near);
    m[11] = 1.0;
    m[14] = -z_near * z_far / (z_far - z_near);
    m
}

/// Gribb–Hartmann frustum plane extraction from a row-major view*proj
/// matrix in the row-vector convention (`clip = p · M`, so clip component
/// `j` is the dot product with matrix *column* `j`; 0..1 depth range:
/// near from column 2, far from col3−col2). Inside ⇒ plane·p ≥ 0.
pub fn extract_frustum_planes(m: &[f32; 16]) -> [FrustumPlane; 6] {
    let col = |j: usize| [m[j], m[4 + j], m[8 + j], m[12 + j]];
    let c0 = col(0);
    let c1 = col(1);
    let c2 = col(2);
    let c3 = col(3);

    fn plane(a: f32, b: f32, c: f32, d: f32) -> FrustumPlane {
        let len = (a * a + b * b + c * c).sqrt();
        if len.abs() < f32::EPSILON {
            FrustumPlane { normal: [a, b, c], d }
        } else {
            FrustumPlane {
                normal: [a / len, b / len, c / len],
                d: d / len,
            }
        }
    }

    let left = plane(
        c0[0] + c3[0],
        c0[1] + c3[1],
        c0[2] + c3[2],
        c0[3] + c3[3],
    );
    let right = plane(
        c3[0] - c0[0],
        c3[1] - c0[1],
        c3[2] - c0[2],
        c3[3] - c0[3],
    );
    let bottom = plane(
        c1[0] + c3[0],
        c1[1] + c3[1],
        c1[2] + c3[2],
        c1[3] + c3[3],
    );
    let top = plane(
        c3[0] - c1[0],
        c3[1] - c1[1],
        c3[2] - c1[2],
        c3[3] - c1[3],
    );
    let near = plane(c2[0], c2[1], c2[2], c2[3]);
    let far = plane(
        c3[0] - c2[0],
        c3[1] - c2[1],
        c3[2] - c2[2],
        c3[3] - c2[3],
    );

    [left, right, bottom, top, near, far]
}
