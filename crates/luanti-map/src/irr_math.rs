//! Vendor of the Irrlicht math subset needed by the map-core slice
//! (upstream: luanti-master/irr/include/vector3d.h, aabbox3d.h + irr_v3d.h,
//! and luanti-master/src/irrlichttypes_bloated.h color type).
//!
//! NOTE: crates/luanti-irr is being built concurrently and its final API is
//! not yet available; these are local shims mirroring upstream exactly so the
//! crate builds. Once luanti-irr lands, these can be re-pointed.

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
        let mut x = self.x - center.x;
        let y = self.y - center.y;
        let new_x = rounding_cast(x as f64 * cs - y as f64 * sn);
        let new_y = rounding_cast(x as f64 * sn + y as f64 * cs);
        self.x = new_x + center.x;
        self.y = new_y + center.y;
        let _ = x;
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

/// `video::SColor` shim (upstream: irr/include/SColor.h).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SColor(pub u32);

impl SColor {
    pub const fn new(a: u32, r: u32, g: u32, b: u32) -> Self {
        SColor(((a & 0xff) << 24) | ((r & 0xff) << 16) | ((g & 0xff) << 8) | (b & 0xff))
    }
    pub const fn from_argb(argb: u32) -> Self {
        SColor(argb)
    }
    pub fn get_red(&self) -> u8 {
        ((self.0 >> 16) & 0xff) as u8
    }
    pub fn get_green(&self) -> u8 {
        ((self.0 >> 8) & 0xff) as u8
    }
    pub fn get_blue(&self) -> u8 {
        (self.0 & 0xff) as u8
    }
    pub fn get_alpha(&self) -> u8 {
        ((self.0 >> 24) & 0xff) as u8
    }
    pub fn set_red(&mut self, v: u8) {
        self.0 = (self.0 & 0xff00ffff) | ((v as u32) << 16);
    }
    pub fn set_green(&mut self, v: u8) {
        self.0 = (self.0 & 0xffff00ff) | ((v as u32) << 8);
    }
    pub fn set_blue(&mut self, v: u8) {
        self.0 = (self.0 & 0xffffff00) | (v as u32);
    }
    pub fn set_alpha(&mut self, v: u8) {
        self.0 = (self.0 & 0x00ffffff) | ((v as u32) << 24);
    }
}

impl Div<V2f> for V2f {
    type Output = V2f;
    fn div(self, o: V2f) -> V2f {
        V2::new(self.x / o.x, self.y / o.y)
    }
}
