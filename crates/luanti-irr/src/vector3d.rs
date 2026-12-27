// SPDX-License-Identifier: LGPL-2.1-or-later
// Port of upstream `irr/include/vector3d.h`.
//
// Kept quirks: `normalize()` computes the squared length in T first, then the
// reciprocal square root in f64; the rotate*By functions use f64 trig and
// `rounding_cast`; the integer specialization of
// `getSphericalCoordinateAngles` uses the quirky `round32` (floor(x+0.5)).

use crate::irr_math::{rounding_cast, Scalar, DEGTORAD64, RADTODEG64, ROUNDING_ERROR_F32};
use std::ops::Neg;

/// 3d vector template class with lots of operators and methods.
/// The vector3d class is used in Irrlicht for three main purposes:
/// 1) As a direction vector (most of the methods assume this).
/// 2) As a position in 3d space (which is synonymous with a direction vector
///    from the origin to this position).
/// 3) To hold three Euler rotations, where X is pitch, Y is yaw and Z is roll.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Vector3d<T> {
    /// X coordinate of the vector
    pub x: T,
    /// Y coordinate of the vector
    pub y: T,
    /// Z coordinate of the vector
    pub z: T,
}

impl<T: Scalar> Default for Vector3d<T> {
    fn default() -> Self {
        Self::new(T::zero(), T::zero(), T::zero())
    }
}

/// helper matching upstream `core::equals` default tolerance per type
#[inline]
pub fn default_equals(a: f64, b: f64, is_float32: bool) -> bool {
    let tol = if is_float32 {
        ROUNDING_ERROR_F32 as f64
    } else {
        crate::irr_math::ROUNDING_ERROR_F64
    };
    (a - b).abs() <= tol
}

impl<T: Scalar> Vector3d<T> {
    /// Constructor with three different values
    #[inline]
    pub const fn new(nx: T, ny: T, nz: T) -> Self {
        Self { x: nx, y: ny, z: nz }
    }

    /// Constructor with the same value for all elements
    #[inline]
    pub fn splat(n: T) -> Self {
        Self::new(n, n, n)
    }

    /// `vector3d::from<U>` conversion between vector types
    #[inline]
    pub fn from_vector<U: Scalar>(other: &Vector3d<U>) -> Self {
        Self::new(
            rounding_cast::<T>(other.x.to_f64()),
            rounding_cast::<T>(other.y.to_f64()),
            rounding_cast::<T>(other.z.to_f64()),
        )
    }

    /// Array - vector conversion
    #[inline]
    pub fn from_array(arr: [T; 3]) -> Self {
        Self::new(arr[0], arr[1], arr[2])
    }

    /// `toArray()`
    #[inline]
    pub fn to_array(self) -> [T; 3] {
        [self.x, self.y, self.z]
    }

    // ---- operators ----

    /// `operator-()`
    #[inline]
    pub fn neg(&self) -> Self
    where
        T: Neg<Output = T>,
    {
        Self::new(-self.x, -self.y, -self.z)
    }

    /// `operator+`
    #[inline]
    pub fn add(&self, other: &Self) -> Self {
        Self::new(self.x + other.x, self.y + other.y, self.z + other.z)
    }

    /// `operator+=`
    #[inline]
    pub fn add_assign(&mut self, other: &Self) -> &mut Self {
        self.x = self.x + other.x;
        self.y = self.y + other.y;
        self.z = self.z + other.z;
        self
    }

    /// `operator+(const T val)`
    #[inline]
    pub fn add_scalar(&self, val: T) -> Self {
        Self::new(self.x + val, self.y + val, self.z + val)
    }

    /// `operator+=`
    #[inline]
    pub fn add_scalar_assign(&mut self, val: T) -> &mut Self {
        self.x = self.x + val;
        self.y = self.y + val;
        self.z = self.z + val;
        self
    }

    /// `operator-`
    #[inline]
    pub fn sub(&self, other: &Self) -> Self {
        Self::new(self.x - other.x, self.y - other.y, self.z - other.z)
    }

    /// `operator-=`
    #[inline]
    pub fn sub_assign(&mut self, other: &Self) -> &mut Self {
        self.x = self.x - other.x;
        self.y = self.y - other.y;
        self.z = self.z - other.z;
        self
    }

    /// `operator-(const T val)`
    #[inline]
    pub fn sub_scalar(&self, val: T) -> Self {
        Self::new(self.x - val, self.y - val, self.z - val)
    }

    /// `operator-=(const T val)`
    #[inline]
    pub fn sub_scalar_assign(&mut self, val: T) -> &mut Self {
        self.x = self.x - val;
        self.y = self.y - val;
        self.z = self.z - val;
        self
    }

    /// `operator*` component-wise
    #[inline]
    pub fn mul(&self, other: &Self) -> Self {
        Self::new(self.x * other.x, self.y * other.y, self.z * other.z)
    }

    /// `operator*=`
    #[inline]
    pub fn mul_assign(&mut self, other: &Self) -> &mut Self {
        self.x = self.x * other.x;
        self.y = self.y * other.y;
        self.z = self.z * other.z;
        self
    }

    /// `operator*(const T v)`
    #[inline]
    pub fn mul_scalar(&self, v: T) -> Self {
        Self::new(self.x * v, self.y * v, self.z * v)
    }

    /// `operator*=(const T v)`
    #[inline]
    pub fn mul_scalar_assign(&mut self, v: T) -> &mut Self {
        self.x = self.x * v;
        self.y = self.y * v;
        self.z = self.z * v;
        self
    }

    /// `operator/` component-wise (for the s32 specialization this is plain
    /// truncating division, as upstream)
    #[inline]
    pub fn div(&self, other: &Self) -> Self {
        Self::new(self.x / other.x, self.y / other.y, self.z / other.z)
    }

    /// `operator/=`
    #[inline]
    pub fn div_assign(&mut self, other: &Self) -> &mut Self {
        self.x = self.x / other.x;
        self.y = self.y / other.y;
        self.z = self.z / other.z;
        self
    }

    /// `operator/(const T v)`
    #[inline]
    pub fn div_scalar(&self, v: T) -> Self {
        Self::new(self.x / v, self.y / v, self.z / v)
    }

    /// `operator/=(const T v)`
    #[inline]
    pub fn div_scalar_assign(&mut self, v: T) -> &mut Self {
        self.x = self.x / v;
        self.y = self.y / v;
        self.z = self.z / v;
        self
    }

    /// index access (`v[0]` is X, `v[1]` is Y, `v[2]` is Z)
    #[inline]
    pub fn get_index(&self, index: u32) -> Option<T> {
        match index {
            0 => Some(self.x),
            1 => Some(self.y),
            2 => Some(self.z),
            _ => None,
        }
    }

    /// sort in order X, Y, Z.
    #[inline]
    pub fn le(&self, other: &Self) -> bool {
        !self.gt(other)
    }

    /// sort in order X, Y, Z.
    #[inline]
    pub fn ge(&self, other: &Self) -> bool {
        !self.lt(other)
    }

    /// sort in order X, Y, Z.
    #[inline]
    pub fn lt(&self, other: &Self) -> bool {
        self.x < other.x
            || (self.x == other.x && self.y < other.y)
            || (self.x == other.x && self.y == other.y && self.z < other.z)
    }

    /// sort in order X, Y, Z.
    #[inline]
    pub fn gt(&self, other: &Self) -> bool {
        self.x > other.x
            || (self.x == other.x && self.y > other.y)
            || (self.x == other.x && self.y == other.y && self.z > other.z)
    }

    // ---- functions ----

    /// Checks if this vector equals the other one, taking rounding errors
    /// into account.
    pub fn equals(&self, other: &Self) -> bool {
        let is_f32 = std::mem::size_of::<T>() == 4 && T::IS_FLOAT;
        default_equals(self.x.to_f64(), other.x.to_f64(), is_f32)
            && default_equals(self.y.to_f64(), other.y.to_f64(), is_f32)
            && default_equals(self.z.to_f64(), other.z.to_f64(), is_f32)
    }

    /// `set(T nx, T ny, T nz)`
    #[inline]
    pub fn set(&mut self, nx: T, ny: T, nz: T) -> &mut Self {
        self.x = nx;
        self.y = ny;
        self.z = nz;
        self
    }

    /// `set(const vector3d<T> &p)`
    #[inline]
    pub fn set_from(&mut self, p: &Self) -> &mut Self {
        self.x = p.x;
        self.y = p.y;
        self.z = p.z;
        self
    }

    /// Get length of the vector.
    #[inline]
    pub fn get_length(&self) -> T {
        self.get_length_sq().sqrt()
    }

    /// Get squared length of the vector.
    #[inline]
    pub fn get_length_sq(&self) -> T {
        self.x * self.x + self.y * self.y + self.z * self.z
    }

    /// Get the dot product with another vector.
    #[inline]
    pub fn dot_product(&self, other: &Self) -> T {
        self.x * other.x + self.y * other.y + self.z * other.z
    }

    /// Get distance from another point.
    #[inline]
    pub fn get_distance_from(&self, other: &Self) -> T {
        Self::new(self.x - other.x, self.y - other.y, self.z - other.z).get_length()
    }

    /// Returns squared distance from another point.
    #[inline]
    pub fn get_distance_from_sq(&self, other: &Self) -> T {
        Self::new(self.x - other.x, self.y - other.y, self.z - other.z).get_length_sq()
    }

    /// Calculates the cross product with another vector.
    /// note: cross product of +X and +Y is +Z, not -Z.
    #[inline]
    pub fn cross_product(&self, p: &Self) -> Self {
        Self::new(
            self.y * p.z - self.z * p.y,
            self.z * p.x - self.x * p.z,
            self.x * p.y - self.y * p.x,
        )
    }

    /// Returns if this vector interpreted as a point is on a line between two
    /// other points. It is assumed that the point is on the line.
    pub fn is_between_points(&self, begin: &Self, end: &Self) -> bool {
        let f = Self::new(
            end.x - begin.x,
            end.y - begin.y,
            end.z - begin.z,
        )
        .get_length_sq();
        self.get_distance_from_sq(begin) <= f && self.get_distance_from_sq(end) <= f
    }

    /// Normalizes the vector.
    /// In case of the 0 vector the result is still 0, otherwise the length of
    /// the vector will be 1.
    pub fn normalize(&mut self) -> &mut Self {
        // upstream: length computed in T, then promoted to f64
        let mut length = self.get_length_sq().to_f64();
        if length == 0.0 {
            // this check isn't an optimization but prevents getting NAN in the sqrt.
            return self;
        }
        length = crate::irr_math::reciprocal_squareroot64(length);

        self.x = T::from_f64(self.x.to_f64() * length);
        self.y = T::from_f64(self.y.to_f64() * length);
        self.z = T::from_f64(self.z.to_f64() * length);
        self
    }

    /// Whether the vector is normalized.
    /// note: can be false even after normalize() due to a zero length or
    /// significant arithmetic errors.
    pub fn is_normalized(&self, tol: T) -> bool {
        (self.get_length().to_f64() - 1.0).abs() < tol.to_f64()
    }

    /// Sets the length of the vector to a new value
    pub fn set_length(&mut self, newlength: T) -> &mut Self {
        self.normalize();
        self.mul_scalar_assign(newlength)
    }

    /// Inverts the vector.
    pub fn invert(&mut self) -> &mut Self {
        self.x = T::zero() - self.x;
        self.y = T::zero() - self.y;
        self.z = T::zero() - self.z;
        self
    }

    /// Rotates the vector by a specified number of degrees around the Y axis
    /// and the specified center.
    /// CAREFUL: For historical reasons rotateXZBy uses a right-handed rotation
    /// (maybe to make it more similar to the 2D vector rotations which are
    /// counterclockwise). To have this work the same way as rest of Irrlicht
    /// (nodes, matrices, other rotateBy functions) pass -1*degrees in here.
    pub fn rotate_xz_by(&mut self, degrees: f64, center: &Self) {
        let degrees = degrees * DEGTORAD64;
        let cs = degrees.cos();
        let sn = degrees.sin();
        let x = self.x.to_f64() - center.x.to_f64();
        let z = self.z.to_f64() - center.z.to_f64();
        let y = self.y;
        self.set(
            rounding_cast::<T>(x * cs - z * sn),
            y,
            rounding_cast::<T>(x * sn + z * cs),
        );
        self.x = self.x + center.x;
        self.z = self.z + center.z;
    }

    /// Rotates the vector by a specified number of degrees around the Z axis
    /// and the specified center.
    pub fn rotate_xy_by(&mut self, degrees: f64, center: &Self) {
        let degrees = degrees * DEGTORAD64;
        let cs = degrees.cos();
        let sn = degrees.sin();
        let x = self.x.to_f64() - center.x.to_f64();
        let y = self.y.to_f64() - center.y.to_f64();
        let z = self.z;
        self.set(
            rounding_cast::<T>(x * cs - y * sn),
            rounding_cast::<T>(x * sn + y * cs),
            z,
        );
        self.x = self.x + center.x;
        self.y = self.y + center.y;
    }

    /// Rotates the vector by a specified number of degrees around the X axis
    /// and the specified center.
    pub fn rotate_yz_by(&mut self, degrees: f64, center: &Self) {
        let degrees = degrees * DEGTORAD64;
        let cs = degrees.cos();
        let sn = degrees.sin();
        let z = self.z.to_f64() - center.z.to_f64();
        let y = self.y.to_f64() - center.y.to_f64();
        let x = self.x;
        self.set(
            x,
            rounding_cast::<T>(y * cs - z * sn),
            rounding_cast::<T>(y * sn + z * cs),
        );
        self.z = self.z + center.z;
        self.y = self.y + center.y;
    }

    /// Creates an interpolated vector between this vector and another vector.
    /// d=0.0 returns the other vector, d=1.0 returns this vector.
    pub fn get_interpolated(&self, other: &Self, d: f64) -> Self {
        let inv = 1.0 - d;
        Self::new(
            T::from_f64(other.x.to_f64() * inv + self.x.to_f64() * d),
            T::from_f64(other.y.to_f64() * inv + self.y.to_f64() * d),
            T::from_f64(other.z.to_f64() * inv + self.z.to_f64() * d),
        )
    }

    /// Creates a quadratically interpolated vector between this and two other
    /// vectors. d=0.0 returns this vector, d=1.0 returns v3.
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
            T::from_f64(
                self.z.to_f64() * mul0 + v2.z.to_f64() * mul1 + v3.z.to_f64() * mul2,
            ),
        )
    }

    /// Sets this vector to the linearly interpolated vector between a and b.
    /// a is maximum at 1.0, b is maximum at 0.0 (upstream interpolation
    /// direction, opposite to get_interpolated_quadratic()).
    pub fn interpolate(&mut self, a: &Self, b: &Self, d: f64) -> &mut Self {
        self.x = T::from_f64(b.x.to_f64() + ((a.x.to_f64() - b.x.to_f64()) * d));
        self.y = T::from_f64(b.y.to_f64() + ((a.y.to_f64() - b.y.to_f64()) * d));
        self.z = T::from_f64(b.z.to_f64() + ((a.z.to_f64() - b.z.to_f64()) * d));
        self
    }

    /// Get the rotations that would make a (0,0,1) direction vector point in
    /// the same direction as this direction vector.
    /// Returns a rotation vector containing the X (pitch) and Y (yaw)
    /// rotations (in degrees) that when applied to a +Z (e.g. 0, 0, 1)
    /// direction vector would make it point in the same direction as this
    /// vector. The Z (roll) rotation is always 0.
    pub fn get_horizontal_angle(&self) -> Self {
        let mut angle = Self::default();

        // tmp avoids some precision troubles on some compilers when working with T=s32
        let tmp = self.x.to_f64().atan2(self.z.to_f64()) * RADTODEG64;
        angle.y = T::from_f64(tmp);

        if angle.y.to_f64() < 0.0 {
            angle.y = angle.y + T::from_f64(360.0);
        }
        if angle.y.to_f64() >= 360.0 {
            angle.y = angle.y - T::from_f64(360.0);
        }

        let z1 = (self.x * self.x + self.z * self.z).to_f64().sqrt();

        let tmp = z1.atan2(self.y.to_f64()) * RADTODEG64 - 90.0;
        angle.x = T::from_f64(tmp);

        if angle.x.to_f64() < 0.0 {
            angle.x = angle.x + T::from_f64(360.0);
        }
        if angle.x.to_f64() >= 360.0 {
            angle.x = angle.x - T::from_f64(360.0);
        }

        angle
    }

    /// Get the spherical coordinate angles.
    /// This returns Euler degrees for the point represented by this vector.
    /// The calculation assumes the pole at (0,1,0) and returns the angles in
    /// X and Y.
    pub fn get_spherical_coordinate_angles(&self) -> Self {
        let mut angle = Self::default();
        let length = self.get_length_sq().to_f64();

        if length != 0.0 {
            if self.x.to_f64() != 0.0 {
                angle.y = T::from_f64(
                    self.z.to_f64().atan2(self.x.to_f64()) * RADTODEG64,
                );
            } else if self.z.to_f64() < 0.0 {
                angle.y = T::from_f64(180.0);
            }

            angle.x = T::from_f64(
                (self.y.to_f64() * crate::irr_math::reciprocal_squareroot64(length))
                    .acos()
                    * RADTODEG64,
            );
        }
        angle
    }

    /// Builds a direction vector from (this) rotation vector.
    /// This vector is assumed to be a rotation vector composed of 3 Euler
    /// angle rotations, in degrees.
    /// `forwards` is the direction representing "forwards" which will be
    /// rotated by this vector (defaults to +Z (0, 0, 1) when None).
    pub fn rotation_to_direction(&self, forwards: Option<&Self>) -> Self {
        let forwards = forwards.copied().unwrap_or_else(|| Self::new(
            T::from_f64(0.0),
            T::from_f64(0.0),
            T::from_f64(1.0),
        ));

        let cr = (DEGTORAD64 * self.x.to_f64()).cos();
        let sr = (DEGTORAD64 * self.x.to_f64()).sin();
        let cp = (DEGTORAD64 * self.y.to_f64()).cos();
        let sp = (DEGTORAD64 * self.y.to_f64()).sin();
        let cy = (DEGTORAD64 * self.z.to_f64()).cos();
        let sy = (DEGTORAD64 * self.z.to_f64()).sin();

        let srsp = sr * sp;
        let crsp = cr * sp;

        let pseudo_matrix: [f64; 9] = [
            (cp * cy),
            (cp * sy),
            (-sp),
            (srsp * cy - cr * sy),
            (srsp * sy + cr * cy),
            (sr * cp),
            (crsp * cy + sr * sy),
            (crsp * sy - sr * cy),
            (cr * cp),
        ];

        Self::new(
            T::from_f64(
                forwards.x.to_f64() * pseudo_matrix[0]
                    + forwards.y.to_f64() * pseudo_matrix[3]
                    + forwards.z.to_f64() * pseudo_matrix[6],
            ),
            T::from_f64(
                forwards.x.to_f64() * pseudo_matrix[1]
                    + forwards.y.to_f64() * pseudo_matrix[4]
                    + forwards.z.to_f64() * pseudo_matrix[7],
            ),
            T::from_f64(
                forwards.x.to_f64() * pseudo_matrix[2]
                    + forwards.y.to_f64() * pseudo_matrix[5]
                    + forwards.z.to_f64() * pseudo_matrix[8],
            ),
        )
    }
}

/// Partial specialization for integer vectors: the s32 specialization of
/// `getSphericalCoordinateAngles` rounds via the quirky `round32`
/// (floor(x+0.5)) instead of truncating.
impl Vector3d<i32> {
    pub fn get_spherical_coordinate_angles_i32(&self) -> Self {
        let mut angle = Self::default();
        let length = self.get_length_sq().to_f64();

        if length != 0.0 {
            if self.x != 0 {
                angle.y = crate::irr_math::round32(
                    (self.z.to_f64().atan2(self.x.to_f64()) * RADTODEG64) as f32,
                );
            } else if self.z < 0 {
                angle.y = 180;
            }

            angle.x = crate::irr_math::round32(
                ((self.y.to_f64() * crate::irr_math::reciprocal_squareroot64(length))
                    .acos()
                    * RADTODEG64) as f32,
            );
        }
        angle
    }
}

/// Function multiplying a scalar and a vector component-wise.
impl<T: Scalar> Vector3d<T> {
    #[inline]
    pub fn mul_scalar_left(scalar: T, vector: &Self) -> Self {
        vector.mul_scalar(scalar)
    }
}

/// Typedef for a f32 3d vector.
pub type Vector3df = Vector3d<f32>;
/// Typedef for an integer 3d vector.
pub type Vector3di = Vector3d<i32>;
