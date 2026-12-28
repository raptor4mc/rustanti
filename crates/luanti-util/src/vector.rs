// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
//
// Port of the Irrlicht vector types used by Luanti (irr_v2d.h / irr_v3d.h),
// including the members the upstream unit tests rely on.

use std::ops::{Add, AddAssign, Div, Mul, Neg, Sub};

pub type V2s16 = Vector2<i16>;
pub type V2s32 = Vector2<i32>;
pub type V2f = Vector2<f32>;
pub type V3s16 = Vector3<i16>;
pub type V3s32 = Vector3<i32>;
pub type V3f = Vector3<f32>;

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Vector2<T> {
    pub x: T,
    pub y: T,
}

impl<T> Vector2<T> {
    pub const fn new(x: T, y: T) -> Self {
        Vector2 { x, y }
    }
}

impl<T: PartialEq> Vector2<T> {
    #[allow(clippy::should_implement_trait)] // mirrors upstream v2s16 operator==
    pub fn eq(&self, other: &Self) -> bool {
        self.x == other.x && self.y == other.y
    }
}

impl<T: PartialOrd> Vector2<T> {
    pub fn lt(&self, other: &Self) -> bool {
        self.x < other.x && self.y < other.y
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Vector3<T> {
    pub x: T,
    pub y: T,
    pub z: T,
}

impl<T> Vector3<T> {
    pub const fn new(x: T, y: T, z: T) -> Self {
        Vector3 { x, y, z }
    }
}

impl Vector3<f32> {
    /// Upstream core::vector3d::rotateXZBy (f64 math, consistent convention).
    pub fn rotate_xz_by(&mut self, degrees: f64, center: Vector3<f32>) {
        let radians = degrees * (std::f64::consts::PI / 180.0);
        let cs = radians.cos();
        let sn = radians.sin();
        let expr = self.x - center.x;
        let expr2 = self.z - center.z;
        self.x = center.x + ((expr as f64 * cs - expr2 as f64 * sn) as f32);
        self.z = center.z + ((expr as f64 * sn + expr2 as f64 * cs) as f32);
    }

    /// Upstream core::vector3d::rotateXYBy (f64 math, consistent convention).
    pub fn rotate_xy_by(&mut self, degrees: f64, center: Vector3<f32>) {
        let radians = degrees * (std::f64::consts::PI / 180.0);
        let cs = radians.cos();
        let sn = radians.sin();
        let expr = self.x - center.x;
        let expr2 = self.y - center.y;
        self.x = center.x + ((expr as f64 * cs - expr2 as f64 * sn) as f32);
        self.y = center.y + ((expr as f64 * sn + expr2 as f64 * cs) as f32);
    }
}

impl Vector3<f32> {
    pub const fn from_v3s16(p: V3s16) -> Self {
        Vector3 {
            x: p.x as f32,
            y: p.y as f32,
            z: p.z as f32,
        }
    }

    pub fn dot_product(&self, other: &Self) -> f32 {
        self.x * other.x + self.y * other.y + self.z * other.z
    }

    pub fn get_length_sq(&self) -> f32 {
        self.x * self.x + self.y * self.y + self.z * self.z
    }

    pub fn get_length(&self) -> f32 {
        self.get_length_sq().sqrt()
    }
}

/// v3f::from(v3s16) upstream helper
pub fn v3f_from(p: V3s16) -> V3f {
    V3f::from_v3s16(p)
}

#[allow(unused_macros)]
macro_rules! impl_ops {
    ($t:ident, $tr_add:ty, $tr_sub:ty, $tr_mul:ty, $tr_div:ty) => {
        impl Add for $t {
            type Output = $t;
            fn add(self, o: $t) -> $t {
                $t::new(self.x + o.x, self.y + o.y, self.z + o.z)
            }
        }
        impl Sub for $t {
            type Output = $t;
            fn sub(self, o: $t) -> $t {
                $t::new(self.x - o.x, self.y - o.y, self.z - o.z)
            }
        }
        impl Mul<f32> for $t {
            type Output = $t;
            fn mul(self, o: f32) -> $t {
                $t::new(self.x * o, self.y * o, self.z * o)
            }
        }
    };
}

impl Add for V3f {
    type Output = V3f;
    fn add(self, o: V3f) -> V3f {
        V3f::new(self.x + o.x, self.y + o.y, self.z + o.z)
    }
}
impl AddAssign for V3f {
    fn add_assign(&mut self, o: V3f) {
        *self = V3f::new(self.x + o.x, self.y + o.y, self.z + o.z);
    }
}
impl Sub for V3f {
    type Output = V3f;
    fn sub(self, o: V3f) -> V3f {
        V3f::new(self.x - o.x, self.y - o.y, self.z - o.z)
    }
}
impl Mul<f32> for V3f {
    type Output = V3f;
    fn mul(self, o: f32) -> V3f {
        V3f::new(self.x * o, self.y * o, self.z * o)
    }
}
impl Neg for V3f {
    type Output = V3f;
    fn neg(self) -> V3f {
        V3f::new(-self.x, -self.y, -self.z)
    }
}
impl Div<f32> for V3f {
    type Output = V3f;
    fn div(self, o: f32) -> V3f {
        V3f::new(self.x / o, self.y / o, self.z / o)
    }
}
impl Mul<f32> for V3s16 {
    type Output = V3s16;
    fn mul(self, o: f32) -> V3s16 {
        V3s16::new((self.x as f32 * o) as i16, (self.y as f32 * o) as i16, (self.z as f32 * o) as i16)
    }
}
impl Mul<i16> for V3s16 {
    type Output = V3s16;
    fn mul(self, o: i16) -> V3s16 {
        V3s16::new(self.x.wrapping_mul(o), self.y.wrapping_mul(o), self.z.wrapping_mul(o))
    }
}
impl Sub<f32> for V3f {
    type Output = V3f;
    fn sub(self, o: f32) -> V3f {
        V3f::new(self.x - o, self.y - o, self.z - o)
    }
}
impl Add<f32> for V3f {
    type Output = V3f;
    fn add(self, o: f32) -> V3f {
        V3f::new(self.x + o, self.y + o, self.z + o)
    }
}
impl Add for V3s16 {
    type Output = V3s16;
    fn add(self, o: V3s16) -> V3s16 {
        V3s16::new(self.x.wrapping_add(o.x), self.y.wrapping_add(o.y), self.z.wrapping_add(o.z))
    }
}

impl V3s16 {
    pub const ZERO: V3s16 = V3s16::new(0, 0, 0);
}

impl Add for V2f {
    type Output = V2f;
    fn add(self, o: V2f) -> V2f {
        V2f::new(self.x + o.x, self.y + o.y)
    }
}
impl Sub for V2f {
    type Output = V2f;
    fn sub(self, o: V2f) -> V2f {
        V2f::new(self.x - o.x, self.y - o.y)
    }
}
impl Mul<f32> for V2f {
    type Output = V2f;
    fn mul(self, o: f32) -> V2f {
        V2f::new(self.x * o, self.y * o)
    }
}
