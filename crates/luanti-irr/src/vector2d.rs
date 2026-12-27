// SPDX-License-Identifier: LGPL-2.1-or-later
// Port of upstream `irr/include/vector2d.h` (+ `position2d.h`, which is a
// plain typedef synonym for vector2d upstream and here).
//
// Operators become methods with upstream names in snake_case; scalar ops use
// the `Scalar` trait. `rotateBy` keeps the f64 trig + `rounding_cast` quirk.

use crate::dimension2d::Dimension2d;
use crate::irr_math::{equals_relative, rounding_cast, Scalar, DEGTORAD64, RADTODEG64};

/// 2d vector template class with lots of operators and methods.
/// As of Irrlicht 1.6, this class supersedes position2d.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Vector2d<T> {
    /// X coordinate of vector.
    pub x: T,
    /// Y coordinate of vector.
    pub y: T,
}

impl<T: Scalar> Default for Vector2d<T> {
    fn default() -> Self {
        Self::new(T::zero(), T::zero())
    }
}

impl<T: Scalar> Vector2d<T> {
    /// Constructor with two different values
    #[inline]
    pub const fn new(x: T, y: T) -> Self {
        Self { x, y }
    }

    /// Constructor with the same value for both members
    #[inline]
    pub fn splat(n: T) -> Self {
        Self { x: n, y: n }
    }

    /// `vector2d(const dimension2d<T> &other)`
    #[inline]
    pub fn from_dimension(other: &Dimension2d<T>) -> Self {
        Self {
            x: other.width,
            y: other.height,
        }
    }

    /// `operator=(const dimension2d<T> &other)`
    #[inline]
    pub fn set_from_dimension(&mut self, other: &Dimension2d<T>) -> &mut Self {
        self.x = other.width;
        self.y = other.height;
        self
    }

    // ---- operators ----

    /// `operator-()` (negation)
    #[inline]
    pub fn neg(&self) -> Self
    where
        T: Neg<Output = T>,
    {
        Self::new(-self.x, -self.y)
    }

    /// `operator+` with another vector
    #[inline]
    pub fn add(&self, other: &Self) -> Self {
        Self::new(self.x + other.x, self.y + other.y)
    }

    /// `operator+` with a dimension
    #[inline]
    pub fn add_dimension(&self, other: &Dimension2d<T>) -> Self {
        Self::new(self.x + other.width, self.y + other.height)
    }

    /// `operator+=`
    #[inline]
    pub fn add_assign(&mut self, other: &Self) -> &mut Self {
        self.x = self.x + other.x;
        self.y = self.y + other.y;
        self
    }

    /// `operator+(const T v)`
    #[inline]
    pub fn add_scalar(&self, v: T) -> Self {
        Self::new(self.x + v, self.y + v)
    }

    /// `operator+=(const T v)`
    #[inline]
    pub fn add_scalar_assign(&mut self, v: T) -> &mut Self {
        self.x = self.x + v;
        self.y = self.y + v;
        self
    }

    /// `operator+=(const dimension2d<T> &other)`
    #[inline]
    pub fn add_dimension_assign(&mut self, other: &Dimension2d<T>) -> &mut Self {
        self.x = self.x + other.width;
        self.y = self.y + other.height;
        self
    }

    /// `operator-` with another vector
    #[inline]
    pub fn sub(&self, other: &Self) -> Self {
        Self::new(self.x - other.x, self.y - other.y)
    }

    /// `operator-` with a dimension
    #[inline]
    pub fn sub_dimension(&self, other: &Dimension2d<T>) -> Self {
        Self::new(self.x - other.width, self.y - other.height)
    }

    /// `operator-=`
    #[inline]
    pub fn sub_assign(&mut self, other: &Self) -> &mut Self {
        self.x = self.x - other.x;
        self.y = self.y - other.y;
        self
    }

    /// `operator-(const T v)`
    #[inline]
    pub fn sub_scalar(&self, v: T) -> Self {
        Self::new(self.x - v, self.y - v)
    }

    /// `operator-=(const T v)`
    #[inline]
    pub fn sub_scalar_assign(&mut self, v: T) -> &mut Self {
        self.x = self.x - v;
        self.y = self.y - v;
        self
    }

    /// `operator-=(const dimension2d<T> &other)`
    #[inline]
    pub fn sub_dimension_assign(&mut self, other: &Dimension2d<T>) -> &mut Self {
        self.x = self.x - other.width;
        self.y = self.y - other.height;
        self
    }

    /// `operator*` component-wise
    #[inline]
    pub fn mul(&self, other: &Self) -> Self {
        Self::new(self.x * other.x, self.y * other.y)
    }

    /// `operator*=`
    #[inline]
    pub fn mul_assign(&mut self, other: &Self) -> &mut Self {
        self.x = self.x * other.x;
        self.y = self.y * other.y;
        self
    }

    /// `operator*(const T v)`
    #[inline]
    pub fn mul_scalar(&self, v: T) -> Self {
        Self::new(self.x * v, self.y * v)
    }

    /// `operator*=(const T v)`
    #[inline]
    pub fn mul_scalar_assign(&mut self, v: T) -> &mut Self {
        self.x = self.x * v;
        self.y = self.y * v;
        self
    }

    /// `operator/` component-wise
    #[inline]
    pub fn div(&self, other: &Self) -> Self {
        Self::new(self.x / other.x, self.y / other.y)
    }

    /// `operator/=`
    #[inline]
    pub fn div_assign(&mut self, other: &Self) -> &mut Self {
        self.x = self.x / other.x;
        self.y = self.y / other.y;
        self
    }

    /// `operator/(const T v)`
    #[inline]
    pub fn div_scalar(&self, v: T) -> Self {
        Self::new(self.x / v, self.y / v)
    }

    /// `operator/=(const T v)`
    #[inline]
    pub fn div_scalar_assign(&mut self, v: T) -> &mut Self {
        self.x = self.x / v;
        self.y = self.y / v;
        self
    }

    /// index access (`v[0]` is X, `v[1]` is Y); returns None on bad index
    #[inline]
    pub fn get_index(&self, index: u32) -> Option<T> {
        match index {
            0 => Some(self.x),
            1 => Some(self.y),
            _ => None,
        }
    }

    /// sort in order X, Y.
    #[inline]
    pub fn le(&self, other: &Self) -> bool {
        !(self.gt(other))
    }

    /// sort in order X, Y.
    #[inline]
    pub fn ge(&self, other: &Self) -> bool {
        !(self.lt(other))
    }

    /// sort in order X, Y.
    #[inline]
    pub fn lt(&self, other: &Self) -> bool {
        self.x < other.x || (self.x == other.x && self.y < other.y)
    }

    /// sort in order X, Y.
    #[inline]
    pub fn gt(&self, other: &Self) -> bool {
        self.x > other.x || (self.x == other.x && self.y > other.y)
    }

    // ---- functions ----

    /// Checks if this vector equals the other one, taking rounding errors
    /// into account.
    #[inline]
    pub fn equals(&self, other: &Self) -> bool {
        Self::equals_component(self.x, other.x) && Self::equals_component(self.y, other.y)
    }

    // helper: core::equals with default rounding error per type
    fn equals_component(a: T, b: T) -> bool {
        if T::IS_FLOAT {
            (a.to_f64() - b.to_f64()).abs() <= if std::mem::size_of::<T>() == 4 {
                crate::irr_math::ROUNDING_ERROR_F32 as f64
            } else {
                crate::irr_math::ROUNDING_ERROR_F64
            }
        } else {
            a == b
        }
    }

    /// `set(T nx, T ny)`
    #[inline]
    pub fn set(&mut self, nx: T, ny: T) -> &mut Self {
        self.x = nx;
        self.y = ny;
        self
    }

    /// `set(const vector2d<T> &p)`
    #[inline]
    pub fn set_from(&mut self, p: &Self) -> &mut Self {
        self.x = p.x;
        self.y = p.y;
        self
    }

    /// Gets the length of the vector.
    #[inline]
    pub fn get_length(&self) -> T {
        (self.x * self.x + self.y * self.y).sqrt()
    }

    /// Get the squared length of this vector
    #[inline]
    pub fn get_length_sq(&self) -> T {
        self.x * self.x + self.y * self.y
    }

    /// Get the dot product of this vector with another.
    #[inline]
    pub fn dot_product(&self, other: &Self) -> T {
        self.x * other.x + self.y * other.y
    }

    /// check if this vector is parallel to another vector
    #[inline]
    pub fn nearly_parallel(&self, other: &Self, factor: T) -> bool
    where
        T: Neg<Output = T>,
    {
        // https://eagergames.wordpress.com/2017/04/01/fast-parallel-lines-and-vectors-test/
        // if a || b then  a.x/a.y = b.x/b.y (similar triangles)
        // if a || b then either both x are 0 or both y are 0.
        equals_relative(self.x * other.y, other.x * self.y, factor)
            && (self.x * other.x + self.y * other.y) != T::zero()
    }

    /// Gets distance from another point.
    #[inline]
    pub fn get_distance_from(&self, other: &Self) -> T {
        Self::new(self.x - other.x, self.y - other.y).get_length()
    }

    /// Returns squared distance from another point.
    #[inline]
    pub fn get_distance_from_sq(&self, other: &Self) -> T {
        Self::new(self.x - other.x, self.y - other.y).get_length_sq()
    }

    /// rotates the point anticlockwise around a center by an amount of degrees.
    pub fn rotate_by(&mut self, degrees: f64, center: &Self) -> &mut Self {
        let degrees = degrees * DEGTORAD64;
        let cs = degrees.cos();
        let sn = degrees.sin();

        let x = self.x.to_f64() - center.x.to_f64();
        let y = self.y.to_f64() - center.y.to_f64();

        self.set(
            rounding_cast::<T>(x * cs - y * sn),
            rounding_cast::<T>(x * sn + y * cs),
        );

        self.x = self.x + center.x;
        self.y = self.y + center.y;
        self
    }

    /// Normalize the vector. The null vector is left untouched.
    pub fn normalize(&mut self) -> &mut Self {
        let length = (self.x * self.x + self.y * self.y).to_f64() as f32;
        if length == 0.0 {
            return self;
        }
        let length = crate::irr_math::reciprocal_squareroot(length) as f64;
        self.x = T::from_f64(self.x.to_f64() * length);
        self.y = T::from_f64(self.y.to_f64() * length);
        self
    }

    /// Calculates the angle of this vector in degrees in the trigonometric sense.
    /// 0 is to the right (3 o'clock), values increase counter-clockwise.
    /// Returns a value between 0 and 360.
    pub fn get_angle_trig(&self) -> f64 {
        let x = self.x.to_f64();
        let y = self.y.to_f64();
        if y == 0.0 {
            return if x < 0.0 { 180.0 } else { 0.0 };
        } else if x == 0.0 {
            return if y < 0.0 { 270.0 } else { 90.0 };
        }

        if y > 0.0 {
            if x > 0.0 {
                (y / x).atan() * RADTODEG64
            } else {
                180.0 - (y / -x).atan() * RADTODEG64
            }
        } else if x > 0.0 {
            360.0 - (-y / x).atan() * RADTODEG64
        } else {
            180.0 + (-y / -x).atan() * RADTODEG64
        }
    }

    /// Calculates the angle of this vector in degrees in the counter
    /// trigonometric sense. 0 is to the right (3 o'clock), values increase
    /// clockwise. Returns a value between 0 and 360.
    pub fn get_angle(&self) -> f64 {
        let x = self.x.to_f64();
        let y = self.y.to_f64();
        if y == 0.0 {
            // corrected thanks to a suggestion by Jox
            return if x < 0.0 { 180.0 } else { 0.0 };
        } else if x == 0.0 {
            return if y < 0.0 { 90.0 } else { 270.0 };
        }

        // don't use getLength here to avoid precision loss with s32 vectors
        // avoid floating-point trouble as sqrt(y*y) is occasionally larger than y, so clamp
        let length_sq = (self.x * self.x + self.y * self.y).to_f64();
        let tmp = crate::irr_math::clamp(y / length_sq.sqrt(), -1.0, 1.0);
        let angle = (1.0 - tmp * tmp).sqrt() / tmp * RADTODEG64;

        if x > 0.0 && y > 0.0 {
            angle + 270.0
        } else if x > 0.0 && y < 0.0 {
            angle + 90.0
        } else if x < 0.0 && y < 0.0 {
            90.0 - angle
        } else if x < 0.0 && y > 0.0 {
            270.0 - angle
        } else {
            angle
        }
    }

    /// Calculates the angle between this vector and another one in degree.
    /// Returns a value between 0 and 90.
    pub fn get_angle_with(&self, b: &Self) -> f64 {
        let mut tmp = self.x.to_f64() * b.x.to_f64() + self.y.to_f64() * b.y.to_f64();

        if tmp == 0.0 {
            return 90.0;
        }

        tmp /= ((self.x * self.x + self.y * self.y).to_f64()
            * (b.x * b.x + b.y * b.y).to_f64())
        .sqrt();
        if tmp < 0.0 {
            tmp = -tmp;
        }
        if tmp > 1.0 {
            // avoid floating-point trouble
            tmp = 1.0;
        }

        (1.0 - tmp * tmp).sqrt() / tmp * RADTODEG64
    }

    /// Returns if this vector interpreted as a point is on a line between two
    /// other points. It is assumed that the point is on the line.
    pub fn is_between_points(&self, begin: &Self, end: &Self) -> bool {
        if begin.x != end.x {
            (begin.x <= self.x && self.x <= end.x) || (begin.x >= self.x && self.x >= end.x)
        } else {
            (begin.y <= self.y && self.y <= end.y) || (begin.y >= self.y && self.y >= end.y)
        }
    }

    /// Creates an interpolated vector between this vector and another vector.
    /// d=0.0 returns the other vector, d=1.0 returns this vector.
    pub fn get_interpolated(&self, other: &Self, d: f64) -> Self {
        let inv = 1.0 - d;
        Self::new(
            T::from_f64(other.x.to_f64() * inv + self.x.to_f64() * d),
            T::from_f64(other.y.to_f64() * inv + self.y.to_f64() * d),
        )
    }

    /// Creates a quadratically interpolated vector between this and two other
    /// vectors.
    pub fn get_interpolated_quadratic(&self, v2: &Self, v3: &Self, d: f64) -> Self {
        // this*(1-d)*(1-d) + 2 * v2 * (1-d) + v3 * d * d;
        let inv = 1.0 - d;
        let mul0 = inv * inv;
        let mul1 = 2.0 * d * inv;
        let mul2 = d * d;

        Self::new(
            T::from_f64(
                self.x.to_f64() * mul0 + v2.x.to_f64() * mul1 + v3.x.to_f64() * mul2,
            ),
            T::from_f64(
                self.y.to_f64() * mul0 + v2.y.to_f64() * mul1 + v3.y.to_f64() * mul2,
            ),
        )
    }

    /// Test if this point and another 2 points taken as triplet are colinear,
    /// clockwise, anticlockwise.
    /// Returns 0 if points are colinear, 1 if clockwise, 2 if anticlockwise
    pub fn check_orientation(&self, b: &Self, c: &Self) -> i32 {
        let val = (b.y - self.y) * (c.x - b.x) - (b.x - self.x) * (c.y - b.y);

        if val == T::zero() {
            return 0; // colinear
        }

        if val > T::zero() {
            1
        } else {
            2
        }
    }

    /// Returns true if points (a,b,c) are clockwise on the X,Y plane
    #[inline]
    pub fn are_clockwise(&self, b: &Self, c: &Self) -> bool {
        let val = (b.y - self.y) * (c.x - b.x) - (b.x - self.x) * (c.y - b.y);
        val > T::zero()
    }

    /// Returns true if points (a,b,c) are counterclockwise on the X,Y plane
    #[inline]
    pub fn are_counter_clockwise(&self, b: &Self, c: &Self) -> bool {
        let val = (b.y - self.y) * (c.x - b.x) - (b.x - self.x) * (c.y - b.y);
        val < T::zero()
    }

    /// Sets this vector to the linearly interpolated vector between a and b.
    /// a is maximum at 1.0, b is maximum at 0.0 (upstream interpolation direction).
    pub fn interpolate(&mut self, a: &Self, b: &Self, d: f64) -> &mut Self {
        self.x = T::from_f64(b.x.to_f64() + ((a.x.to_f64() - b.x.to_f64()) * d));
        self.y = T::from_f64(b.y.to_f64() + ((a.y.to_f64() - b.y.to_f64()) * d));
        self
    }
}

// `operator*(scalar, vector)` (scalar on the left)
impl<T: Scalar> Vector2d<T> {
    #[inline]
    pub fn mul_scalar_left(scalar: T, vector: &Self) -> Self {
        vector.mul_scalar(scalar)
    }
}

impl<T: Scalar> From<Dimension2d<T>> for Vector2d<T> {
    fn from(other: Dimension2d<T>) -> Self {
        Self::from_dimension(&other)
    }
}

use std::ops::Neg;

/// Typedef for f32 2d vector.
pub type Vector2df = Vector2d<f32>;
/// Typedef for integer 2d vector.
pub type Vector2di = Vector2d<i32>;

/// `position2d` is a synonym for vector2d (upstream position2d.h).
pub type Position2d<T> = Vector2d<T>;
pub type Position2df = Vector2df;
pub type Position2di = Vector2di;
