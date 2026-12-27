// SPDX-License-Identifier: LGPL-2.1-or-later
// Port of upstream `irr/include/quaternion.h`.
//
// f32-only class (as upstream). All quirks preserved: quaternion
// multiplication order (`p * (q * v) == (q * p) * v`), the f64 intermediates
// in `eulerXYZ`, the Kahan `angleTo`, the `normalize()` without zero check,
// and `slerp`'s linear-fallback threshold.

use crate::irr_math::{reciprocal_squareroot64, ROUNDING_ERROR_F32, PI, PI64};
use crate::matrix4::CMatrix4;
use crate::vector3d::Vector3d;

/// Quaternion class for representing rotations.
/// It provides cheap composition and avoids gimbal locks.
/// Also useful for interpolations.
/// See https://en.wikipedia.org/wiki/Quaternions_and_spatial_rotation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Quaternion {
    /// vectorial (imaginary) part
    pub x: f32,
    /// vectorial (imaginary) part
    pub y: f32,
    /// vectorial (imaginary) part
    pub z: f32,
    /// real part
    pub w: f32,
}

impl Default for Quaternion {
    /// Default Constructor
    fn default() -> Self {
        Quaternion::new(0.0, 0.0, 0.0, 1.0)
    }
}

impl Quaternion {
    /// Constructor
    pub const fn new(x: f32, y: f32, z: f32, w: f32) -> Self {
        Quaternion { x, y, z, w }
    }

    /// Constructor which converts Euler angles to a quaternion.
    /// note: Euler angles are in radians, left-handed, X-Y-Z rotation order.
    pub fn euler_xyz(pitch: f32, yaw: f32, roll: f32) -> Self {
        let mut angle = pitch as f64 * 0.5;
        let sr = angle.sin();
        let cr = angle.cos();

        angle = yaw as f64 * 0.5;
        let sp = angle.sin();
        let cp = angle.cos();

        angle = roll as f64 * 0.5;
        let sy = angle.sin();
        let cy = angle.cos();

        let cpcy = cp * cy;
        let spcy = sp * cy;
        let cpsy = cp * sy;
        let spsy = sp * sy;

        let mut q = Quaternion::new(
            (sr * cpcy - cr * spsy) as f32,
            (cr * spcy + sr * cpsy) as f32,
            (cr * cpsy - sr * spcy) as f32,
            (cr * cpcy + sr * spsy) as f32,
        );
        q.normalize();
        q
    }

    /// `eulerXYZ(vector3df v)`
    pub fn euler_xyz_v3(v: &Vector3d<f32>) -> Self {
        Self::euler_xyz(v.x, v.y, v.z)
    }

    /// Constructor which converts Euler angles to a quaternion.
    /// note: Euler angles are in radians, left-handed, Z-X-Y rotation order.
    pub fn euler_zxy(pitch: f32, yaw: f32, roll: f32) -> Self {
        let z = Self::euler_xyz(0.0, 0.0, roll);
        let xy = Self::euler_xyz(pitch, yaw, 0.0);
        z.mul(&xy)
    }

    /// Constructor which maps dir_from to dir_to by rotating
    /// in the plane spanned by the two vectors, along a shortest path.
    /// note: if the vectors lie in a common line, any plane containing the
    /// line may be chosen.
    pub fn maps_to(dir_from: &Vector3d<f32>, dir_to: &Vector3d<f32>) -> Self {
        let axis = dir_from.cross_product(dir_to);
        let dot = dir_from.dot_product(dir_to);
        #[allow(unused_assignments)]
        let mut angle = 0.0f32;
        let mut axis = axis;
        if axis.get_length() < ROUNDING_ERROR_F32 * (dir_from.get_length() * dir_to.get_length()) {
            // dirs are (almost) parallel
            // Choose any nonzero orthogonal vector as axis.
            let v = dir_from;
            axis = if v.x.abs() > v.y.abs() {
                Vector3d::new(-v.y, v.x, 0.0)
            } else {
                Vector3d::new(0.0, -v.z, v.y)
            };
            // opposite or same direction?
            angle = if dot < 0.0 { PI } else { 0.0 };
        } else {
            // Don't just do an acos of the dot product for numerical stability.
            // See https://www.jwwalker.com/pages/angle-between-vectors.html
            angle = axis.get_length().atan2(dot);
        }
        let mut q = Quaternion::default();
        axis.normalize();
        q.from_angle_axis(angle, &axis);
        q
    }

    /// Matrix assignment operator (`operator=(matrix4)`)
    pub fn from_matrix(m: &CMatrix4<f32>) -> Self {
        let mut q = Quaternion::default();
        q.set_from_matrix(m);
        q
    }

    /// Matrix assignment operator implementation
    pub fn set_from_matrix(&mut self, m: &CMatrix4<f32>) -> &mut Self {
        // Refer to getMatrixFast(), which this is the inverse of, for what
        // m[i] resolves to.
        let diag = m.get(0) + m.get(5) + m.get(10) + 1.0; // = 4(1 - x^2 - y^2 - z^2) = 4w^2

        // Solve for a large (c^2 >= 1/4) component c of x, y, z, w.
        if diag > 1.0 {
            // w^2 > 1/4
            let scale = diag.sqrt() * 2.0; // get scale from diagonal

            self.x = (m.get(6) - m.get(9)) / scale;
            self.y = (m.get(8) - m.get(2)) / scale;
            self.z = (m.get(1) - m.get(4)) / scale;
            self.w = 0.25 * scale;
        } else {
            // w^2 <= 1/4 => x^2 + y^2 + z^2 >= 3/4 => max{x^2, y^2, z^2} >= 1/4
            if m.get(0) > m.get(5) && m.get(0) > m.get(10) {
                // 1st element of diag is greatest value
                // => x is greatest component
                let scale = (1.0 + m.get(0) - m.get(5) - m.get(10)).sqrt() * 2.0;

                self.x = 0.25 * scale;
                self.y = (m.get(4) + m.get(1)) / scale;
                self.z = (m.get(2) + m.get(8)) / scale;
                self.w = (m.get(6) - m.get(9)) / scale;
            } else if m.get(5) > m.get(10) {
                // 2nd element of diag is greatest value
                // => y is greatest component
                let scale = (1.0 + m.get(5) - m.get(0) - m.get(10)).sqrt() * 2.0;

                self.x = (m.get(4) + m.get(1)) / scale;
                self.y = 0.25 * scale;
                self.z = (m.get(9) + m.get(6)) / scale;
                self.w = (m.get(8) - m.get(2)) / scale;
            } else {
                // 3rd element of diag is greatest value
                // => z is greatest component
                let scale = (1.0 + m.get(10) - m.get(0) - m.get(5)).sqrt() * 2.0;

                self.x = (m.get(8) + m.get(2)) / scale;
                self.y = (m.get(9) + m.get(6)) / scale;
                self.z = 0.25 * scale;
                self.w = (m.get(1) - m.get(4)) / scale;
            }
        }

        self.normalize();
        self
    }

    /// Component-wise addition
    pub fn add(&self, b: &Self) -> Self {
        Self::new(self.x + b.x, self.y + b.y, self.z + b.z, self.w + b.w)
    }

    /// Component-wise subtraction
    pub fn sub(&self, b: &Self) -> Self {
        Self::new(self.x - b.x, self.y - b.y, self.z - b.z, self.w - b.w)
    }

    /// Quaternion multiplication (composition of rotations).
    /// note: The returned quaternion applies `self` first, `other` second.
    /// That is, if `p` and `q` are quaternions and `v` is a vector,
    /// `p * (q * v)` equals `(q * p) * v` and *not* `(p * q) * v`.
    pub fn mul(&self, other: &Self) -> Self {
        Quaternion::new(
            (other.w * self.x) + (other.x * self.w) + (other.y * self.z) - (other.z * self.y),
            (other.w * self.y) + (other.y * self.w) + (other.z * self.x) - (other.x * self.z),
            (other.w * self.z) + (other.z * self.w) + (other.x * self.y) - (other.y * self.x),
            (other.w * self.w) - (other.x * self.x) - (other.y * self.y) - (other.z * self.z),
        )
    }

    /// Multiplication with scalar
    pub fn mul_scalar(&self, s: f32) -> Self {
        Self::new(s * self.x, s * self.y, s * self.z, s * self.w)
    }

    /// Multiplication with scalar (in place)
    pub fn mul_scalar_assign(&mut self, s: f32) -> &mut Self {
        self.x *= s;
        self.y *= s;
        self.z *= s;
        self.w *= s;
        self
    }

    /// `operator*=`: note *not* equivalent to `a = a * b`, but rather to
    /// `a = b * a`.
    pub fn mul_assign(&mut self, other: &Self) -> &mut Self {
        *self = other.mul(self);
        self
    }

    /// Quaternion-vector multiplication (application of a rotation).
    pub fn mul_vector(&self, v: &Vector3d<f32>) -> Vector3d<f32> {
        // nVidia SDK implementation
        let qvec = Vector3d::new(self.x, self.y, self.z);
        let mut uv = qvec.cross_product(v);
        let mut uuv = qvec.cross_product(&uv);
        uv.mul_scalar_assign(2.0 * self.w);
        uuv.mul_scalar_assign(2.0);

        v.add(&uv).add(&uuv)
    }

    /// Calculates the dot product
    pub fn dot_product(&self, other: &Self) -> f32 {
        (self.x * other.x) + (self.y * other.y) + (self.z * other.z) + (self.w * other.w)
    }

    /// Euclidean norm of the 4d vector
    pub fn norm(&self) -> f32 {
        self.dot_product(self).sqrt()
    }

    /// Calculates the (unsigned) angle between two normalized quaternions
    pub fn angle_to(&self, other: &Self) -> f32 {
        // Kahan's method
        let a = self.sub(other).norm();
        let b = self.add(other).norm();
        // Take the smaller of the two possible angles (unsigned angle)
        4.0 * a.min(b).atan2(a.max(b))
    }

    /// Sets new quaternion
    pub fn set(&mut self, x: f32, y: f32, z: f32, w: f32) -> &mut Self {
        self.x = x;
        self.y = y;
        self.z = z;
        self.w = w;
        self
    }

    /// Sets new quaternion based on other quaternion
    pub fn set_from(&mut self, quat: &Self) -> &mut Self {
        *self = *quat;
        self
    }

    /// returns if this quaternion equals the other one, taking floating point
    /// rounding errors into account
    pub fn equals(&self, other: &Self, tolerance: f32) -> bool {
        (self.x - other.x).abs() <= tolerance
            && (self.y - other.y).abs() <= tolerance
            && (self.z - other.z).abs() <= tolerance
            && (self.w - other.w).abs() <= tolerance
    }

    /// Normalizes the quaternion
    /// note: quaternion must not be zero
    pub fn normalize(&mut self) -> &mut Self {
        // removed conditional branch since it may slow down and anyway the
        // condition was false even after normalization in some cases.
        let s = reciprocal_squareroot64(
            (self.x * self.x + self.y * self.y + self.z * self.z + self.w * self.w) as f64,
        ) as f32;
        self.mul_scalar_assign(s)
    }

    /// Whether the quaternion is normalized.
    /// note: can be false even after normalize() due to a zero length or
    /// significant arithmetic errors.
    pub fn is_normalized(&self, tol: f32) -> bool {
        (self.norm() - 1.0).abs() < tol
    }

    /// Creates a matrix from this quaternion
    pub fn get_matrix(&self) -> CMatrix4<f32> {
        let mut m = CMatrix4::default();
        self.get_matrix_into(&mut m, &Vector3d::new(0.0, 0.0, 0.0));
        m
    }

    /// Creates a matrix from this quaternion with a translation
    pub fn get_matrix_into(&self, dest: &mut CMatrix4<f32>, center: &Vector3d<f32>) {
        // ok creating a copy may be slower, but at least avoid internal
        // state change (also because otherwise we cannot keep this method
        // "const").
        let mut q = *self;
        q.normalize();
        let (x, y, z, w) = (q.x, q.y, q.z, q.w);

        *dest.get_mut(0) = 1.0f32 - 2.0 * y * y - 2.0 * z * z;
        *dest.get_mut(1) = 2.0f32 * x * y + 2.0 * z * w;
        *dest.get_mut(2) = 2.0f32 * x * z - 2.0 * y * w;
        *dest.get_mut(3) = 0.0;

        *dest.get_mut(4) = 2.0f32 * x * y - 2.0 * z * w;
        *dest.get_mut(5) = 1.0f32 - 2.0 * x * x - 2.0 * z * z;
        *dest.get_mut(6) = 2.0f32 * z * y + 2.0 * x * w;
        *dest.get_mut(7) = 0.0;

        *dest.get_mut(8) = 2.0f32 * x * z + 2.0 * y * w;
        *dest.get_mut(9) = 2.0f32 * z * y - 2.0 * x * w;
        *dest.get_mut(10) = 1.0f32 - 2.0 * x * x - 2.0 * y * y;
        *dest.get_mut(11) = 0.0;

        *dest.get_mut(12) = center.x;
        *dest.get_mut(13) = center.y;
        *dest.get_mut(14) = center.z;
        *dest.get_mut(15) = 1.0;
    }

    /// Faster method to create a rotation matrix, you should normalize the
    /// quaternion before!
    pub fn get_matrix_fast(&self, dest: &mut CMatrix4<f32>) {
        *dest.get_mut(0) = 1.0f32 - 2.0 * self.y * self.y - 2.0 * self.z * self.z;
        *dest.get_mut(1) = 2.0f32 * self.x * self.y + 2.0 * self.z * self.w;
        *dest.get_mut(2) = 2.0f32 * self.x * self.z - 2.0 * self.y * self.w;
        *dest.get_mut(3) = 0.0;

        *dest.get_mut(4) = 2.0f32 * self.x * self.y - 2.0 * self.z * self.w;
        *dest.get_mut(5) = 1.0f32 - 2.0 * self.x * self.x - 2.0 * self.z * self.z;
        *dest.get_mut(6) = 2.0f32 * self.z * self.y + 2.0 * self.x * self.w;
        *dest.get_mut(7) = 0.0;

        *dest.get_mut(8) = 2.0f32 * self.x * self.z + 2.0 * self.y * self.w;
        *dest.get_mut(9) = 2.0f32 * self.z * self.y - 2.0 * self.x * self.w;
        *dest.get_mut(10) = 1.0f32 - 2.0 * self.x * self.x - 2.0 * self.y * self.y;
        *dest.get_mut(11) = 0.0;

        *dest.get_mut(12) = 0.0;
        *dest.get_mut(13) = 0.0;
        *dest.get_mut(14) = 0.0;
        *dest.get_mut(15) = 1.0;
    }

    /// Creates a matrix from this quaternion, rotating about a center point.
    /// Shortcut for getMatrix + center translation composition (see upstream
    /// comment).
    pub fn get_matrix_center(
        &self,
        dest: &mut CMatrix4<f32>,
        center: &Vector3d<f32>,
        translation: &Vector3d<f32>,
    ) {
        let mut q = *self;
        q.normalize();
        let (x, y, z, w) = (q.x, q.y, q.z, q.w);

        *dest.get_mut(0) = 1.0f32 - 2.0 * y * y - 2.0 * z * z;
        *dest.get_mut(1) = 2.0f32 * x * y + 2.0 * z * w;
        *dest.get_mut(2) = 2.0f32 * x * z - 2.0 * y * w;
        *dest.get_mut(3) = 0.0;

        *dest.get_mut(4) = 2.0f32 * x * y - 2.0 * z * w;
        *dest.get_mut(5) = 1.0f32 - 2.0 * x * x - 2.0 * z * z;
        *dest.get_mut(6) = 2.0f32 * z * y + 2.0 * x * w;
        *dest.get_mut(7) = 0.0;

        *dest.get_mut(8) = 2.0f32 * x * z + 2.0 * y * w;
        *dest.get_mut(9) = 2.0f32 * z * y - 2.0 * x * w;
        *dest.get_mut(10) = 1.0f32 - 2.0 * x * x - 2.0 * y * y;
        *dest.get_mut(11) = 0.0;

        dest.set_rotation_center(center, translation);
    }

    /// Creates a matrix from this quaternion (transposed)
    pub fn get_matrix_transposed(&self, dest: &mut CMatrix4<f32>) {
        let mut q = *self;
        q.normalize();
        let (x, y, z, w) = (q.x, q.y, q.z, q.w);

        *dest.get_mut(0) = 1.0f32 - 2.0 * y * y - 2.0 * z * z;
        *dest.get_mut(4) = 2.0f32 * x * y + 2.0 * z * w;
        *dest.get_mut(8) = 2.0f32 * x * z - 2.0 * y * w;
        *dest.get_mut(12) = 0.0;

        *dest.get_mut(1) = 2.0f32 * x * y - 2.0 * z * w;
        *dest.get_mut(5) = 1.0f32 - 2.0 * x * x - 2.0 * z * z;
        *dest.get_mut(9) = 2.0f32 * z * y + 2.0 * x * w;
        *dest.get_mut(13) = 0.0;

        *dest.get_mut(2) = 2.0f32 * x * z + 2.0 * y * w;
        *dest.get_mut(6) = 2.0f32 * z * y - 2.0 * x * w;
        *dest.get_mut(10) = 1.0f32 - 2.0 * x * x - 2.0 * y * y;
        *dest.get_mut(14) = 0.0;

        *dest.get_mut(3) = 0.0;
        *dest.get_mut(7) = 0.0;
        *dest.get_mut(11) = 0.0;
        *dest.get_mut(15) = 1.0;
    }

    /// Inverts this quaternion
    pub fn make_inverse(&mut self) -> &mut Self {
        self.x = -self.x;
        self.y = -self.y;
        self.z = -self.z;
        self
    }

    /// Set this quaternion to the linear interpolation between two
    /// quaternions. NOTE: lerp result is *not* a normalized quaternion. In
    /// most cases you will want to use lerpN instead as most other
    /// quaternion functions expect to work with a normalized quaternion.
    /// For time=0 the result is q1, for time=1 the result is q2.
    pub fn lerp(&mut self, q1: &Self, q2: &Self, time: f32) -> &mut Self {
        let scale = 1.0f32 - time;
        *self = q1.mul_scalar(scale).add(&q2.mul_scalar(time));
        self
    }

    /// Set this quaternion to the linear interpolation between two
    /// quaternions and normalize the result.
    /// For time=0 the result is q1, for time=1 the result is q2.
    pub fn lerp_n(&mut self, q1: &Self, q2: &Self, time: f32) -> &mut Self {
        let scale = 1.0f32 - time;
        let mut q = q1.mul_scalar(scale).add(&q2.mul_scalar(time));
        q.normalize();
        *self = q;
        self
    }

    /// Set this quaternion to the result of the spherical interpolation
    /// between two quaternions.
    /// For time=0 the result is q1, for time=1 the result is q2.
    /// `threshold`: to avoid inaccuracies at the end (time=1) the
    /// interpolation switches to linear interpolation at some point. This
    /// value defines how much of the remaining interpolation will be
    /// calculated with lerp. Everything from 1-threshold up will be linear
    /// interpolation.
    pub fn slerp(&mut self, mut q1: Self, q2: &Self, time: f32, threshold: f32) -> &mut Self {
        let mut angle = q1.dot_product(q2);

        // make sure we use the short rotation
        if angle < 0.0 {
            q1.mul_scalar_assign(-1.0);
            angle *= -1.0;
        }

        if angle <= (1.0 - threshold) {
            // spherical interpolation
            let theta = angle.acos();
            let invsintheta = 1.0f32 / theta.sin();
            let scale = (theta * (1.0 - time)).sin() * invsintheta;
            let invscale = (theta * time).sin() * invsintheta;
            *self = q1.mul_scalar(scale).add(&q2.mul_scalar(invscale));
        } else {
            // linear interpolation
            self.lerp_n(&q1, q2, time);
        }
        self
    }

    /// Set this quaternion to represent a rotation from angle and axis.
    /// Axis must be unit length.
    /// The quaternion representing the rotation is
    /// q = cos(A/2)+sin(A/2)*(x*i+y*j+z*k).
    pub fn from_angle_axis(&mut self, angle: f32, axis: &Vector3d<f32>) -> &mut Self {
        let f_half_angle = 0.5 * angle;
        let f_sin = f_half_angle.sin();
        self.w = f_half_angle.cos();
        self.x = f_sin * axis.x;
        self.y = f_sin * axis.y;
        self.z = f_sin * axis.z;
        self
    }

    /// Fills an angle (radians) around an axis (unit vector).
    /// Returns (angle, axis).
    pub fn to_angle_axis(&self) -> (f32, Vector3d<f32>) {
        let scale = (self.x * self.x + self.y * self.y + self.z * self.z).sqrt();
        let mut axis = Vector3d::new(0.0, 0.0, 0.0);
        #[allow(unused_assignments)]
        let mut angle = 0.0f32;

        if scale.abs() <= ROUNDING_ERROR_F32 || self.w > 1.0 || self.w < -1.0 {
            angle = 0.0;
            axis.x = 0.0;
            axis.y = 1.0;
            axis.z = 0.0;
        } else {
            let invscale = 1.0 / scale;
            angle = 2.0 * self.w.acos();
            axis.x = self.x * invscale;
            axis.y = self.y * invscale;
            axis.z = self.z * invscale;
        }
        (angle, axis)
    }

    /// Output this quaternion to an Euler angle.
    /// X-Y-Z rotation order, left-handed, radians.
    pub fn to_euler_xyz(&self) -> Vector3d<f32> {
        let mut euler = Vector3d::new(0.0, 0.0, 0.0);
        let sqw = (self.w * self.w) as f64;
        let sqx = (self.x * self.x) as f64;
        let sqy = (self.y * self.y) as f64;
        let sqz = (self.z * self.z) as f64;
        let test = 2.0 * ((self.y * self.w - self.x * self.z) as f64);

        if (test - 1.0).abs() <= 0.000001 {
            // heading = rotation about z-axis
            euler.z = (-2.0 * (self.x as f64).atan2(self.w as f64)) as f32;
            // bank = rotation about x-axis
            euler.x = 0.0;
            // attitude = rotation about y-axis
            euler.y = (PI64 / 2.0) as f32;
        } else if (test - (-1.0)).abs() <= 0.000001 {
            // heading = rotation about z-axis
            euler.z = (2.0 * (self.x as f64).atan2(self.w as f64)) as f32;
            // bank = rotation about x-axis
            euler.x = 0.0;
            // attitude = rotation about y-axis
            euler.y = (PI64 / -2.0) as f32;
        } else {
            // heading = rotation about z-axis
            euler.z = (2.0 * ((self.x * self.y + self.z * self.w) as f64))
                .atan2(sqx - sqy - sqz + sqw) as f32;
            // bank = rotation about x-axis
            euler.x = (2.0 * ((self.y * self.z + self.x * self.w) as f64))
                .atan2(-sqx - sqy + sqz + sqw) as f32;
            // attitude = rotation about y-axis
            euler.y = crate::irr_math::clamp(test, -1.0, 1.0).asin() as f32;
        }
        euler
    }

    /// Set quaternion to identity
    pub fn make_identity(&mut self) -> &mut Self {
        self.w = 1.0;
        self.x = 0.0;
        self.y = 0.0;
        self.z = 0.0;
        self
    }
}

// Silence unused import while keeping upstream include parity (PI is used by
// quaternion::mapsTo upstream; ROUNDING_ERROR_F32 as well).
#[allow(unused)]
fn _unused(a: f32) -> f32 {
    let _ = PI;
    a
}

/// upstream `core::quaternion`
#[allow(non_camel_case_types)]
pub type quaternion = Quaternion;
