//! Map-core Irrlicht math types (upstream: luanti-master/irr/include
//! vector3d.h, aabbox3d.h + irr_v3d.h).
//!
//! `SColor` is re-exported from crates/luanti-irr. The V3/V2/Aabb3f types
//! below remain local — see the NOTE below for the documented luanti-irr /
//! luanti-util API gaps that block re-pointing them.

use std::ops::{Add, AddAssign, Div, Mul, Neg, Sub, SubAssign};

pub const DEGTORAD64: f64 = core::f64::consts::PI / 180.0;

/// Irrlicht `rounding_cast`: round to nearest, half away from zero-ish
/// (floor(x + 0.5) semantics as used by Irrlicht).
fn rounding_cast(x: f64) -> f32 {
    (x + 0.5).floor() as f32
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct V3<T> {
    pub x: T,
    pub y: T,
    pub z: T,
}

impl<T> V3<T> {
    pub const fn new(x: T, y: T, z: T) -> Self {
        V3 { x, y, z }
    }
}

pub type V3s16 = V3<i16>;
pub type V3s32 = V3<i32>;
pub type V3f = V3<f32>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct V2<T> {
    pub x: T,
    pub y: T,
}
pub type V2u32 = V2<u32>;
pub type V2f = V2<f32>;

impl<T: Copy> V2<T> {
    pub const fn new(x: T, y: T) -> Self {
        V2 { x, y }
    }
}

macro_rules! impl_v3_int_arith {
    ($t:ty) => {
        impl V3<$t> {
            pub fn wrapping_add(a: Self, b: Self) -> Self {
                V3::new(
                    a.x.wrapping_add(b.x),
                    a.y.wrapping_add(b.y),
                    a.z.wrapping_add(b.z),
                )
            }
            pub fn wrapping_sub(a: Self, b: Self) -> Self {
                V3::new(
                    a.x.wrapping_sub(b.x),
                    a.y.wrapping_sub(b.y),
                    a.z.wrapping_sub(b.z),
                )
            }
        }
        impl Add for V3<$t> {
            type Output = V3<$t>;
            fn add(self, o: V3<$t>) -> V3<$t> {
                V3::new(self.x + o.x, self.y + o.y, self.z + o.z)
            }
        }
        impl Sub for V3<$t> {
            type Output = V3<$t>;
            fn sub(self, o: V3<$t>) -> V3<$t> {
                V3::new(self.x - o.x, self.y - o.y, self.z - o.z)
            }
        }
    };
}
impl_v3_int_arith!(i16);
impl_v3_int_arith!(i32);

impl AddAssign for V3s16 {
    fn add_assign(&mut self, o: V3s16) {
        *self = *self + o;
    }
}
impl SubAssign for V3s16 {
    fn sub_assign(&mut self, o: V3s16) {
        *self = *self - o;
    }
}
impl Mul<i32> for V3s32 {
    type Output = V3s32;
    fn mul(self, o: i32) -> V3s32 {
        V3::new(self.x * o, self.y * o, self.z * o)
    }
}

impl V3f {
    pub fn splat(v: f32) -> Self {
        V3::new(v, v, v)
    }
    pub fn rotate_xz_by(&mut self, degrees: f64, center: V3f) {
        let degrees = degrees * DEGTORAD64;
        let cs = degrees.cos();
        let sn = degrees.sin();
        let x = self.x - center.x;
        let z = self.z - center.z;
        let new_x = rounding_cast(x as f64 * cs - z as f64 * sn);
        let new_z = rounding_cast(x as f64 * sn + z as f64 * cs);
        self.x = new_x + center.x;
        self.z = new_z + center.z;
    }
    pub fn rotate_xy_by(&mut self, degrees: f64, center: V3f) {
        let degrees = degrees * DEGTORAD64;
        let cs = degrees.cos();
        let sn = degrees.sin();
        let x = self.x - center.x;
        let y = self.y - center.y;
        let new_x = rounding_cast(x as f64 * cs - y as f64 * sn);
        let new_y = rounding_cast(x as f64 * sn + y as f64 * cs);
        self.x = new_x + center.x;
        self.y = new_y + center.y;
    }
    pub fn rotate_yz_by(&mut self, degrees: f64, center: V3f) {
        let degrees = degrees * DEGTORAD64;
        let cs = degrees.cos();
        let sn = degrees.sin();
        let z = self.z - center.z;
        let y = self.y - center.y;
        let new_y = rounding_cast(y as f64 * cs - z as f64 * sn);
        let new_z = rounding_cast(y as f64 * sn + z as f64 * cs);
        self.y = new_y + center.y;
        self.z = new_z + center.z;
    }
}

impl Add for V3f {
    type Output = V3f;
    fn add(self, o: V3f) -> V3f {
        V3::new(self.x + o.x, self.y + o.y, self.z + o.z)
    }
}
impl Sub for V3f {
    type Output = V3f;
    fn sub(self, o: V3f) -> V3f {
        V3::new(self.x - o.x, self.y - o.y, self.z - o.z)
    }
}
impl Mul<f32> for V3f {
    type Output = V3f;
    fn mul(self, o: f32) -> V3f {
        V3::new(self.x * o, self.y * o, self.z * o)
    }
}
impl Div<f32> for V3f {
    type Output = V3f;
    fn div(self, o: f32) -> V3f {
        V3::new(self.x / o, self.y / o, self.z / o)
    }
}
impl Neg for V3f {
    type Output = V3f;
    fn neg(self) -> V3f {
        V3::new(-self.x, -self.y, -self.z)
    }
}

impl From<V3s16> for V3f {
    fn from(v: V3s16) -> V3f {
        V3::new(v.x as f32, v.y as f32, v.z as f32)
    }
}
impl From<V2u32> for V2f {
    fn from(v: V2u32) -> V2f {
        V2::new(v.x as f32, v.y as f32)
    }
}

/// Irrlicht `core::aabbox3d<f32>` (upstream: irr/include/aabbox3d.h).
/// Only the members used by the map-core slice are ported.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Aabb3f {
    pub min_edge: V3f,
    pub max_edge: V3f,
}

/// `aabb3f({0,0,0})` — the upstream "dummybox" / degenerate box.
pub const DUMMY_BOX: Aabb3f = Aabb3f {
    min_edge: V3f { x: 0.0, y: 0.0, z: 0.0 },
    max_edge: V3f { x: 0.0, y: 0.0, z: 0.0 },
};

impl Aabb3f {
    pub const fn new(min_edge: V3f, max_edge: V3f) -> Self {
        Aabb3f { min_edge, max_edge }
    }
    pub const fn from_point(p: V3f) -> Self {
        Aabb3f { min_edge: p, max_edge: p }
    }
    pub const fn from_coords(
        min_x: f32, min_y: f32, min_z: f32, max_x: f32, max_y: f32, max_z: f32,
    ) -> Self {
        Aabb3f {
            min_edge: V3f::new(min_x, min_y, min_z),
            max_edge: V3f::new(max_x, max_y, max_z),
        }
    }

    /// `addInternalPoint`
    pub fn add_internal_point(&mut self, p: V3f) {
        if p.x < self.min_edge.x {
            self.min_edge.x = p.x;
        }
        if p.y < self.min_edge.y {
            self.min_edge.y = p.y;
        }
        if p.z < self.min_edge.z {
            self.min_edge.z = p.z;
        }
        if p.x > self.max_edge.x {
            self.max_edge.x = p.x;
        }
        if p.y > self.max_edge.y {
            self.max_edge.y = p.y;
        }
        if p.z > self.max_edge.z {
            self.max_edge.z = p.z;
        }
    }

    /// `addInternalBox`
    pub fn add_internal_box(&mut self, b: Aabb3f) {
        self.add_internal_point(b.min_edge);
        self.add_internal_point(b.max_edge);
    }

    /// `repair`
    pub fn repair(&mut self) {
        let t = self.min_edge;
        self.min_edge = V3::new(
            self.min_edge.x.min(self.max_edge.x),
            self.min_edge.y.min(self.max_edge.y),
            self.min_edge.z.min(self.max_edge.z),
        );
        self.max_edge = V3::new(
            self.max_edge.x.max(t.x),
            self.max_edge.y.max(t.y),
            self.max_edge.z.max(t.z),
        );
    }
}

/// `video::SColor` — re-exported from crates/luanti-irr (upstream: irr/include/SColor.h).
/// The local shim that used to live here was removed in favor of the shared port.
pub use luanti_irr::SColor;

// NOTE: the V3<T> / V2<T> / Aabb3f / DUMMY_BOX types below are NOT yet
// re-pointed to luanti-irr/luanti-util, for two documented API gaps:
//   1. luanti-irr's Vector3d/Vector2d implement no std::ops operators
//      (only `add`/`sub`/`mul_scalar` methods), no `Ord`, and no
//      wrapping_add — while every map-core module uses `+`, `-`, `+=`,
//      `*`, hashing and ordering on V3s16/V3s32.
//   2. luanti-util's Vector2/Vector3 lack Eq/Hash/Ord, and luanti-util's
//      `Aabb3f` lacks `from_point`/`from_coords`/`add_internal_box`/`repair`.
// Call sites must stay byte-exact, so re-pointing requires either extending
// luanti-irr/luanti-util or a mechanical rewrite of every call site.

impl Div<V2f> for V2f {
    type Output = V2f;
    fn div(self, o: V2f) -> V2f {
        V2::new(self.x / o.x, self.y / o.y)
    }
}

impl V3<f32> {
    /// `getDistanceFrom`
    pub fn get_distance_from(&self, other: &Self) -> f32 {
        let d = *self - *other;
        (d.x * d.x + d.y * d.y + d.z * d.z).sqrt()
    }
    /// `getDistanceFromSQ`
    pub fn get_distance_from_sq(&self, other: &Self) -> f32 {
        let d = *self - *other;
        d.x * d.x + d.y * d.y + d.z * d.z
    }
    /// `getLength`
    pub fn length(&self) -> f32 {
        (self.x * self.x + self.y * self.y + self.z * self.z).sqrt()
    }
    /// `getInterpolated`
    pub fn get_interpolated(&self, other: &Self, d: f64) -> Self {
        let inv = 1.0 - d as f32;
        V3f::new(
            other.x * inv + self.x * d as f32,
            other.y * inv + self.y * d as f32,
            other.z * inv + self.z * d as f32,
        )
    }
}
