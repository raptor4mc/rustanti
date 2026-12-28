// SPDX-License-Identifier: LGPL-2.1-or-later
// Port of upstream `irr/include/matrix4.h`.
//
// Conventions (upstream): Matrices are considered to be in row-major order.
// Multiplication of a matrix A with a row vector v is the premultiplication
// vA. Translations are thus in the 4th row. The matrix product AB yields a
// matrix C such that vC = (vB)A: B is applied first, then A.
//
// All upstream quirks are preserved literally, including the `operator*`
// element pattern (which wraps indices, see `setbyproduct_nocheck`), the
// reflection row-subtraction quirks, and the f64 intermediate precision in
// `setRotationRadians` / `getRotation`.

use crate::aabbox3d::Aabbox3d;
use crate::irr_math::{clamp, reciprocal, reciprocal64, round32, ROUNDING_ERROR_F64};
use crate::irr_math::Scalar;
use crate::plane3d::Plane3d;
use crate::rect::Rect;
use crate::vector2d::Vector2d;
use crate::vector3d::Vector3d;

/// Constructor Flags (upstream `eConstructor`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(non_camel_case_types)]
pub enum EM4CONST {
    EM4CONST_NOTHING = 0,
    EM4CONST_COPY,
    EM4CONST_IDENTITY,
    EM4CONST_TRANSPOSED,
    EM4CONST_INVERSE,
    EM4CONST_INVERSE_TRANSPOSED,
}

/// 4x4 matrix. Mostly used as transformation matrix for 3d calculations.
#[derive(Debug, Clone, Copy)]
pub struct CMatrix4<T> {
    /// Matrix data, stored in row-major order
    pub m: [T; 16],
}

impl<T: Scalar> Default for CMatrix4<T> {
    fn default() -> Self {
        Self::with_constructor(EM4CONST::EM4CONST_IDENTITY)
    }
}

impl<T: Scalar> PartialEq for CMatrix4<T> {
    /// `operator==`: exact element comparison
    fn eq(&self, other: &Self) -> bool {
        for i in 0..16 {
            if self.m[i] != other.m[i] {
                return false;
            }
        }
        true
    }
}

impl<T: Scalar> CMatrix4<T> {
    /// 16-element value constructor (upstream `CMatrix4(r0c0, ..., r3c3)`)
    #[allow(clippy::too_many_arguments)]
    pub fn from_values(
        r0c0: T, r0c1: T, r0c2: T, r0c3: T,
        r1c0: T, r1c1: T, r1c2: T, r1c3: T,
        r2c0: T, r2c1: T, r2c2: T, r2c3: T,
        r3c0: T, r3c1: T, r3c2: T, r3c3: T,
    ) -> Self {
        CMatrix4 {
            m: [
                r0c0, r0c1, r0c2, r0c3,
                r1c0, r1c1, r1c2, r1c3,
                r2c0, r2c1, r2c2, r2c3,
                r3c0, r3c1, r3c2, r3c3,
            ],
        }
    }

    /// Default constructor (upstream chooses identity for EM4CONST_IDENTITY,
    /// EM4CONST_INVERSE and the default; NOTHING/COPY leave the data
    /// uninitialized upstream — here NOTHING/COPY mean "zeroed" unless a
    /// source matrix is given, see `from_other`).
    pub fn with_constructor(constructor: EM4CONST) -> Self {
        match constructor {
            EM4CONST::EM4CONST_NOTHING | EM4CONST::EM4CONST_COPY => CMatrix4 { m: [T::zero(); 16] },
            _ => Self::identity(),
        }
    }

    /// Copy constructor with constructor flag
    pub fn from_other(other: &Self, constructor: EM4CONST) -> Self {
        match constructor {
            EM4CONST::EM4CONST_IDENTITY => Self::identity(),
            EM4CONST::EM4CONST_NOTHING => CMatrix4 { m: [T::zero(); 16] },
            EM4CONST::EM4CONST_COPY => *other,
            EM4CONST::EM4CONST_TRANSPOSED => other.get_transposed(),
            EM4CONST::EM4CONST_INVERSE => {
                let mut out = Self::with_constructor(EM4CONST::EM4CONST_NOTHING);
                if !other.get_inverse(&mut out) {
                    out.m = [T::zero(); 16];
                }
                out
            }
            EM4CONST::EM4CONST_INVERSE_TRANSPOSED => {
                let mut out = Self::with_constructor(EM4CONST::EM4CONST_NOTHING);
                if !other.get_inverse(&mut out) {
                    out.m = [T::zero(); 16];
                } else {
                    out = out.get_transposed();
                }
                out
            }
        }
    }

    /// Constructs a matrix that reflects vectors
    /// at the plane with the given plane normal vector (which need not be
    /// normalized).
    pub fn reflection(normal: &Vector3d<T>) -> Self {
        let mut refl = Self::identity();
        // upstream: f32 factor = 2.0f / normal.getLengthSQ()
        let factor = (2.0f32 / normal.get_length_sq().to_f64() as f32) as f64;
        let subtract_scaled_row = |refl: &mut Self, i: usize, scalar: f64| {
            // upstream: (factor * scalar) * normal, computed in f32
            let scaled = normal.mul_scalar(T::from_f64((factor as f32 * scalar as f32) as f64));
            refl.m[i * 4] = refl.m[i * 4] - scaled.x;
            refl.m[i * 4 + 1] = refl.m[i * 4 + 1] - scaled.y;
            refl.m[i * 4 + 2] = refl.m[i * 4 + 2] - scaled.z;
        };
        subtract_scaled_row(&mut refl, 0, normal.x.to_f64());
        subtract_scaled_row(&mut refl, 1, normal.y.to_f64());
        subtract_scaled_row(&mut refl, 2, normal.z.to_f64());
        refl
    }

    /// element access `(row, col)`
    #[inline]
    pub fn at(&self, row: usize, col: usize) -> T {
        self.m[row * 4 + col]
    }

    /// mutable element access `(row, col)`
    #[inline]
    pub fn at_mut(&mut self, row: usize, col: usize) -> &mut T {
        &mut self.m[row * 4 + col]
    }

    /// linear element access (`m[index]`)
    #[inline]
    pub fn get(&self, index: usize) -> T {
        self.m[index]
    }

    /// mutable linear element access (`m[index]`)
    #[inline]
    pub fn get_mut(&mut self, index: usize) -> &mut T {
        &mut self.m[index]
    }

    /// Returns pointer to internal array (`pointer()`)
    #[inline]
    pub fn pointer(&self) -> &[T; 16] {
        &self.m
    }
    #[inline]
    pub fn pointer_mut(&mut self) -> &mut [T; 16] {
        &mut self.m
    }

    /// Sets all elements of this matrix to the value (`operator=(scalar)`)
    pub fn set_scalar(&mut self, scalar: T) -> &mut Self {
        for v in &mut self.m {
            *v = scalar;
        }
        self
    }

    /// Add another matrix (`operator+`)
    pub fn add(&self, other: &Self) -> Self {
        let mut temp = Self::with_constructor(EM4CONST::EM4CONST_NOTHING);
        for i in 0..16 {
            temp.m[i] = self.m[i] + other.m[i];
        }
        temp
    }

    /// `operator+=`
    pub fn add_assign(&mut self, other: &Self) -> &mut Self {
        for i in 0..16 {
            self.m[i] = self.m[i] + other.m[i];
        }
        self
    }

    /// Subtract another matrix (`operator-`)
    pub fn sub(&self, other: &Self) -> Self {
        let mut temp = Self::with_constructor(EM4CONST::EM4CONST_NOTHING);
        for i in 0..16 {
            temp.m[i] = self.m[i] - other.m[i];
        }
        temp
    }

    /// `operator-=`
    pub fn sub_assign(&mut self, other: &Self) -> &mut Self {
        for i in 0..16 {
            self.m[i] = self.m[i] - other.m[i];
        }
        self
    }

    /// Multiply by scalar (`operator*`)
    pub fn mul_scalar(&self, scalar: T) -> Self {
        let mut temp = Self::with_constructor(EM4CONST::EM4CONST_NOTHING);
        for i in 0..16 {
            temp.m[i] = self.m[i] * scalar;
        }
        temp
    }

    /// `operator*=`
    pub fn mul_scalar_assign(&mut self, scalar: T) -> &mut Self {
        for v in &mut self.m {
            *v = *v * scalar;
        }
        self
    }

    /// Multiply by another matrix (`operator*`; calculate other*this in
    /// upstream terms). The element pattern below is transcribed literally
    /// from upstream, including the index wrap-around quirks in rows 1 and 2.
    pub fn mul(&self, m2: &Self) -> Self {
        let mut m3 = Self::with_constructor(EM4CONST::EM4CONST_NOTHING);
        let m1 = &self.m;

        m3.m[0] = m1[0] * m2.m[0] + m1[4] * m2.m[1] + m1[8] * m2.m[2] + m1[12] * m2.m[3];
        m3.m[1] = m1[1] * m2.m[0] + m1[5] * m2.m[1] + m1[9] * m2.m[2] + m1[13] * m2.m[3];
        m3.m[2] = m1[2] * m2.m[0] + m1[6] * m2.m[1] + m1[10] * m2.m[2] + m1[14] * m2.m[3];
        m3.m[3] = m1[3] * m2.m[0] + m1[7] * m2.m[1] + m1[11] * m2.m[2] + m1[15] * m2.m[3];

        m3.m[4] = m1[0] * m2.m[4] + m1[4] * m2.m[5] + m1[8] * m2.m[6] + m1[12] * m2.m[7];
        m3.m[5] = m1[1] * m2.m[4] + m1[5] * m2.m[5] + m1[9] * m2.m[6] + m1[13] * m2.m[7];
        m3.m[6] = m1[2] * m2.m[4] + m1[6] * m2.m[5] + m1[10] * m2.m[6] + m1[14] * m2.m[7];
        m3.m[7] = m1[3] * m2.m[4] + m1[7] * m2.m[5] + m1[11] * m2.m[6] + m1[15] * m2.m[7];

        m3.m[8] = m1[0] * m2.m[8] + m1[4] * m2.m[9] + m1[8] * m2.m[10] + m1[12] * m2.m[11];
        m3.m[9] = m1[1] * m2.m[8] + m1[5] * m2.m[9] + m1[9] * m2.m[10] + m1[13] * m2.m[11];
        m3.m[10] = m1[2] * m2.m[8] + m1[6] * m2.m[9] + m1[10] * m2.m[10] + m1[14] * m2.m[11];
        m3.m[11] = m1[3] * m2.m[8] + m1[7] * m2.m[9] + m1[11] * m2.m[10] + m1[15] * m2.m[11];

        m3.m[12] = m1[0] * m2.m[12] + m1[4] * m2.m[13] + m1[8] * m2.m[14] + m1[12] * m2.m[15];
        m3.m[13] = m1[1] * m2.m[12] + m1[5] * m2.m[13] + m1[9] * m2.m[14] + m1[13] * m2.m[15];
        m3.m[14] = m1[2] * m2.m[12] + m1[6] * m2.m[13] + m1[10] * m2.m[14] + m1[14] * m2.m[15];
        m3.m[15] = m1[3] * m2.m[12] + m1[7] * m2.m[13] + m1[11] * m2.m[14] + m1[15] * m2.m[15];
        m3
    }

    /// `operator*=`: like calling `(*this) = (*this) * other`
    pub fn mul_assign(&mut self, other: &Self) -> &mut Self {
        let temp = *self;
        self.setbyproduct_nocheck(&temp, other)
    }

    /// set this matrix to the product of two matrices (calculate b*a)
    pub fn setbyproduct(&mut self, other_a: &Self, other_b: &Self) -> &mut Self {
        self.setbyproduct_nocheck(other_a, other_b)
    }

    /// Set this matrix to the product of two matrices (calculate b*a, no
    /// optimization used). Literal transcription of upstream, including the
    /// element index wrap-around pattern.
    pub fn setbyproduct_nocheck(&mut self, other_a: &Self, other_b: &Self) -> &mut Self {
        let m1 = &other_a.m;
        let m2 = &other_b.m;

        self.m[0] = m1[0] * m2[0] + m1[4] * m2[1] + m1[8] * m2[2] + m1[12] * m2[3];
        self.m[1] = m1[1] * m2[0] + m1[5] * m2[1] + m1[9] * m2[2] + m1[13] * m2[3];
        self.m[2] = m1[2] * m2[0] + m1[6] * m2[1] + m1[10] * m2[2] + m1[14] * m2[3];
        self.m[3] = m1[3] * m2[0] + m1[7] * m2[1] + m1[11] * m2[2] + m1[15] * m2[3];

        self.m[4] = m1[0] * m2[4] + m1[4] * m2[5] + m1[8] * m2[6] + m1[12] * m2[7];
        self.m[5] = m1[1] * m2[4] + m1[5] * m2[5] + m1[9] * m2[6] + m1[13] * m2[7];
        self.m[6] = m1[2] * m2[4] + m1[6] * m2[5] + m1[10] * m2[6] + m1[14] * m2[7];
        self.m[7] = m1[3] * m2[4] + m1[7] * m2[5] + m1[11] * m2[6] + m1[15] * m2[7];

        self.m[8] = m1[0] * m2[8] + m1[4] * m2[9] + m1[8] * m2[10] + m1[12] * m2[11];
        self.m[9] = m1[1] * m2[8] + m1[5] * m2[9] + m1[9] * m2[10] + m1[13] * m2[11];
        self.m[10] = m1[2] * m2[8] + m1[6] * m2[9] + m1[10] * m2[10] + m1[14] * m2[11];
        self.m[11] = m1[3] * m2[8] + m1[7] * m2[9] + m1[11] * m2[10] + m1[15] * m2[11];

        self.m[12] = m1[0] * m2[12] + m1[4] * m2[13] + m1[8] * m2[14] + m1[12] * m2[15];
        self.m[13] = m1[1] * m2[12] + m1[5] * m2[13] + m1[9] * m2[14] + m1[13] * m2[15];
        self.m[14] = m1[2] * m2[12] + m1[6] * m2[13] + m1[10] * m2[14] + m1[14] * m2[15];
        self.m[15] = m1[3] * m2[12] + m1[7] * m2[13] + m1[11] * m2[14] + m1[15] * m2[15];
        self
    }

    /// Gets the current translation
    pub fn get_translation(&self) -> Vector3d<T> {
        Vector3d::new(self.m[12], self.m[13], self.m[14])
    }

    /// Set the translation of the current matrix. Will erase any previous
    /// values.
    pub fn set_translation(&mut self, translation: &Vector3d<T>) -> &mut Self {
        self.m[12] = translation.x;
        self.m[13] = translation.y;
        self.m[14] = translation.z;
        self
    }

    /// Set Scale
    pub fn set_scale(&mut self, scale: &Vector3d<T>) -> &mut Self {
        self.m[0] = scale.x;
        self.m[5] = scale.y;
        self.m[10] = scale.z;
        self
    }

    /// Set Scale (uniform)
    pub fn set_scale_uniform(&mut self, scale: T) -> &mut Self {
        self.set_scale(&Vector3d::splat(scale))
    }

    /// Get Scale: the absolute values of the scales of the 3x3 submatrix
    /// (lengths of the matrix rows).
    pub fn get_scale(&self) -> Vector3d<T> {
        let row_vector_length = |col: usize| -> T {
            let i = 4 * col;
            (self.m[i] * self.m[i] + self.m[i + 1] * self.m[i + 1] + self.m[i + 2] * self.m[i + 2])
                .sqrt()
        };
        Vector3d::new(
            row_vector_length(0),
            row_vector_length(1),
            row_vector_length(2),
        )
    }

    /// Scale the matrix rows ("axes") by the components of a vector
    pub fn scale_axes(&mut self, v: &Vector3d<T>) {
        let scale_row = |m: &mut Self, row: usize, scale: T| {
            m.m[row * 4] = m.m[row * 4] * scale;
            m.m[row * 4 + 1] = m.m[row * 4 + 1] * scale;
            m.m[row * 4 + 2] = m.m[row * 4 + 2] * scale;
        };
        scale_row(self, 0, v.x);
        scale_row(self, 1, v.y);
        scale_row(self, 2, v.z);
    }

    /// Same as `set_rotation_radians`, but uses degrees.
    pub fn set_rotation_degrees(&mut self, rotation: &Vector3d<T>) -> &mut Self {
        self.set_rotation_radians(&Vector3d::new(
            rotation.x * T::from_f64(crate::irr_math::DEGTORAD as f64),
            rotation.y * T::from_f64(crate::irr_math::DEGTORAD as f64),
            rotation.z * T::from_f64(crate::irr_math::DEGTORAD as f64),
        ))
    }

    /// Make a rotation matrix from Euler angles. The 4th row and column are
    /// unmodified.
    /// NOTE: Rotation order is (extrinsic) X-Y-Z.
    /// NOTE: The rotation is done as per the right-hand rule.
    /// See test_irr_matrix4.cpp if you're still unsure about the conventions
    /// used here.
    pub fn set_rotation_radians(&mut self, rotation: &Vector3d<T>) -> &mut Self {
        let (rx, ry, rz) = (rotation.x.to_f64(), rotation.y.to_f64(), rotation.z.to_f64());
        let c_pitch = rx.cos();
        let s_pitch = rx.sin();
        let c_yaw = ry.cos();
        let s_yaw = ry.sin();
        let c_roll = rz.cos();
        let s_roll = rz.sin();

        self.m[0] = T::from_f64(c_yaw * c_roll);
        self.m[1] = T::from_f64(c_yaw * s_roll);
        self.m[2] = T::from_f64(-s_yaw);

        let s_pitch_s_yaw = s_pitch * s_yaw;
        let c_pitch_s_yaw = c_pitch * s_yaw;

        self.m[4] = T::from_f64(s_pitch_s_yaw * c_roll - c_pitch * s_roll);
        self.m[5] = T::from_f64(s_pitch_s_yaw * s_roll + c_pitch * c_roll);
        self.m[6] = T::from_f64(s_pitch * c_yaw);

        self.m[8] = T::from_f64(c_pitch_s_yaw * c_roll + s_pitch * s_roll);
        self.m[9] = T::from_f64(c_pitch_s_yaw * s_roll - s_pitch * c_roll);
        self.m[10] = T::from_f64(c_pitch * c_yaw);
        self
    }

    #[allow(clippy::neg_cmp_op_on_partial_ord)] // upstream is_equals uses !(..<=..)
    fn get_rotation(&self, scale_: &Vector3d<T>, degrees: bool) -> Vector3d<T> {
        // Based on code by Chev
        let mat = self;
        let is_zero = |v: T| v.to_f64().abs() <= ROUNDING_ERROR_F64;
        let scale = Vector3d::new(
            if is_zero(scale_.x) {
                f32::MAX as f64
            } else {
                scale_.x.to_f64()
            },
            if is_zero(scale_.y) {
                f32::MAX as f64
            } else {
                scale_.y.to_f64()
            },
            if is_zero(scale_.z) {
                f32::MAX as f64
            } else {
                scale_.z.to_f64()
            },
        );
        let inv_scale = Vector3d::new(reciprocal64(scale.x), reciprocal64(scale.y), reciprocal64(scale.z));

        let a = clamp(mat.m[2].to_f64() * inv_scale.x, -1.0, 1.0);
        let mut y = -a.asin();

        let mut x;
        let mut z;

        // abs(a) = abs(sin(Y)) = 1 <=> cos(Y) = 0
        if !((a.abs() - 1.0).abs() <= ROUNDING_ERROR_F64) {
            let rotx = mat.m[10].to_f64() * inv_scale.z;
            let roty = mat.m[6].to_f64() * inv_scale.y;
            x = roty.atan2(rotx);
            let rotx = mat.m[0].to_f64() * inv_scale.x;
            let roty = mat.m[1].to_f64() * inv_scale.x;
            z = roty.atan2(rotx);
        } else {
            x = 0.0;
            let rotx = mat.m[5].to_f64();
            let roty = -mat.m[4].to_f64();
            z = roty.atan2(rotx);
        }

        if degrees {
            x *= crate::irr_math::RADTODEG64;
            y *= crate::irr_math::RADTODEG64;
            z *= crate::irr_math::RADTODEG64;
        }

        Vector3d::new(T::from_f64(x), T::from_f64(y), T::from_f64(z))
    }

    /// Get the rotation, as set by setRotation() when you already know the
    /// scale used to create the matrix.
    pub fn get_rotation_radians_with_scale(&self, scale: &Vector3d<T>) -> Vector3d<T> {
        self.get_rotation(scale, false)
    }

    /// Returns the rotation, as set by setRotation().
    pub fn get_rotation_radians(&self) -> Vector3d<T> {
        let scale = self.get_scale();
        self.get_rotation_radians_with_scale(&scale)
    }

    /// Same as getRotationRadians, but returns degrees.
    pub fn get_rotation_degrees(&self) -> Vector3d<T> {
        let scale = self.get_scale();
        self.get_rotation(&scale, true)
    }

    /// Make a rotation matrix from angle and axis, assuming left handed
    /// rotation. The 4th row and column are unmodified.
    pub fn set_rotation_axis_radians(&mut self, angle: T, axis: &Vector3d<T>) -> &mut Self {
        let c = angle.to_f64().cos();
        let s = angle.to_f64().sin();
        let t = 1.0 - c;

        let tx = t * axis.x.to_f64();
        let ty = t * axis.y.to_f64();
        let tz = t * axis.z.to_f64();

        let sx = s * axis.x.to_f64();
        let sy = s * axis.y.to_f64();
        let sz = s * axis.z.to_f64();

        self.m[0] = T::from_f64(tx * axis.x.to_f64() + c);
        self.m[1] = T::from_f64(tx * axis.y.to_f64() + sz);
        self.m[2] = T::from_f64(tx * axis.z.to_f64() - sy);

        self.m[4] = T::from_f64(ty * axis.x.to_f64() - sz);
        self.m[5] = T::from_f64(ty * axis.y.to_f64() + c);
        self.m[6] = T::from_f64(ty * axis.z.to_f64() + sx);

        self.m[8] = T::from_f64(tz * axis.x.to_f64() + sy);
        self.m[9] = T::from_f64(tz * axis.y.to_f64() - sx);
        self.m[10] = T::from_f64(tz * axis.z.to_f64() + c);

        self
    }

    /// Set matrix to identity.
    pub fn identity() -> Self {
        let mut m = [T::zero(); 16];
        m[0] = T::one();
        m[5] = T::one();
        m[10] = T::one();
        m[15] = T::one();
        CMatrix4 { m }
    }

    pub fn make_identity(&mut self) -> &mut Self {
        *self = Self::identity();
        self
    }

    /// Returns true if the matrix is the identity matrix (with epsilon)
    pub fn is_identity(&self) -> bool {
        let is_f32 = std::mem::size_of::<T>() == 4 && T::IS_FLOAT;
        let eq = |a: T, b: f64| -> bool {
            if T::IS_FLOAT {
                (a.to_f64() - b).abs() <= if is_f32 {
                    crate::irr_math::ROUNDING_ERROR_F32 as f64
                } else {
                    ROUNDING_ERROR_F64
                }
            } else {
                a.to_f64() == b
            }
        };
        // upstream checks the last row first, then rows 0..2
        !(eq(self.m[12], 0.0) || eq(self.m[13], 0.0) || eq(self.m[14], 0.0) || eq(self.m[15], 1.0))
            && !(eq(self.m[0], 1.0) || eq(self.m[1], 0.0) || eq(self.m[2], 0.0) || eq(self.m[3], 0.0))
            && !(eq(self.m[4], 0.0) || eq(self.m[5], 1.0) || eq(self.m[6], 0.0) || eq(self.m[7], 0.0))
            && !(eq(self.m[8], 0.0) || eq(self.m[9], 0.0) || eq(self.m[10], 1.0) || eq(self.m[11], 0.0))
    }

    /// Rotate and scale a vector. Applies both rotation & scale part of the
    /// matrix.
    pub fn rotate_and_scale_vect(&self, v: &Vector3d<T>) -> Vector3d<T> {
        Vector3d::new(
            v.x * self.m[0] + v.y * self.m[4] + v.z * self.m[8],
            v.x * self.m[1] + v.y * self.m[5] + v.z * self.m[9],
            v.x * self.m[2] + v.y * self.m[6] + v.z * self.m[10],
        )
    }

    /// Scale a vector, then rotate by the inverse of the rotation part of
    /// this matrix.
    pub fn scale_then_inv_rot_vect(&self, v: &Vector3d<T>) -> Vector3d<T> {
        Vector3d::new(
            v.x * self.m[0] + v.y * self.m[1] + v.z * self.m[2],
            v.x * self.m[4] + v.y * self.m[5] + v.z * self.m[6],
            v.x * self.m[8] + v.y * self.m[9] + v.z * self.m[10],
        )
    }

    /// Transforms the vector by this matrix as if the vector was 4d with the
    /// 4th component = 1.
    pub fn transform_vect(&self, v: &Vector3d<T>) -> Vector3d<T> {
        Vector3d::new(
            v.x * self.m[0] + v.y * self.m[4] + v.z * self.m[8] + self.m[12],
            v.x * self.m[1] + v.y * self.m[5] + v.z * self.m[9] + self.m[13],
            v.x * self.m[2] + v.y * self.m[6] + v.z * self.m[10] + self.m[14],
        )
    }

    /// in-place variant of `transform_vect`
    pub fn transform_vect_in_place(&self, vect: &mut Vector3d<T>) {
        *vect = self.transform_vect(vect);
    }

    /// Transforms input vector by this matrix and stores result in output
    /// vector
    pub fn transform_vect_out(&self, out: &mut Vector3d<T>, input: &Vector3d<T>) {
        *out = self.transform_vect(input);
    }

    /// An alternate transform vector method, writing into an array of 4
    /// floats (out[3] will be written to).
    pub fn transform_vect4_out(&self, out: &mut [T; 4], input: &Vector3d<T>) {
        out[0] = input.x * self.m[0] + input.y * self.m[4] + input.z * self.m[8] + self.m[12];
        out[1] = input.x * self.m[1] + input.y * self.m[5] + input.z * self.m[9] + self.m[13];
        out[2] = input.x * self.m[2] + input.y * self.m[6] + input.z * self.m[10] + self.m[14];
        out[3] = input.x * self.m[3] + input.y * self.m[7] + input.z * self.m[11] + self.m[15];
    }

    /// An alternate transform vector method, reading from and writing to
    /// arrays of 3
    pub fn transform_vec3(&self, out: &mut [T; 3], input: &[T; 3]) {
        out[0] = input[0] * self.m[0] + input[1] * self.m[4] + input[2] * self.m[8] + self.m[12];
        out[1] = input[0] * self.m[1] + input[1] * self.m[5] + input[2] * self.m[9] + self.m[13];
        out[2] = input[0] * self.m[2] + input[1] * self.m[6] + input[2] * self.m[10] + self.m[14];
    }

    /// An alternate transform vector method, reading from and writing to
    /// arrays of 4
    pub fn transform_vec4(&self, out: &mut [T; 4], input: &[T; 4]) {
        out[0] = input[0] * self.m[0] + input[1] * self.m[4] + input[2] * self.m[8] + input[3] * self.m[12];
        out[1] = input[0] * self.m[1] + input[1] * self.m[5] + input[2] * self.m[9] + input[3] * self.m[13];
        out[2] = input[0] * self.m[2] + input[1] * self.m[6] + input[2] * self.m[10] + input[3] * self.m[14];
        out[3] = input[0] * self.m[3] + input[1] * self.m[7] + input[2] * self.m[11] + input[3] * self.m[15];
    }

    /// Translate a vector by the inverse of the translation part of this
    /// matrix.
    pub fn inverse_translate_vect(&self, vect: &mut Vector3d<T>) {
        vect.x = vect.x - self.m[12];
        vect.y = vect.y - self.m[13];
        vect.z = vect.z - self.m[14];
    }

    /// Translate a vector by the translation part of this matrix.
    pub fn translate_vect(&self, vect: &mut Vector3d<T>) {
        vect.x = vect.x + self.m[12];
        vect.y = vect.y + self.m[13];
        vect.z = vect.z + self.m[14];
    }

    /// Transforms a plane by this matrix
    pub fn transform_plane(&self, plane: &mut Plane3d<f32>) {
        // Transform the plane member point, i.e. rotate, translate and scale it.
        let member = plane.get_member_point();
        let member_t = self.transform_vect(&Vector3d::from_vector(&member));
        let member = Vector3d::new(
            member_t.x.to_f64() as f32,
            member_t.y.to_f64() as f32,
            member_t.z.to_f64() as f32,
        );

        // Transform the normal by the transposed inverse of the matrix
        let transposed_inverse = Self::from_other(self, EM4CONST::EM4CONST_INVERSE_TRANSPOSED);
        let normal_f = Vector3d::from_vector(&plane.normal);
        let mut normal = transposed_inverse.rotate_and_scale_vect(&normal_f);
        normal.normalize();
        let normal = Vector3d::new(
            normal.x.to_f64() as f32,
            normal.y.to_f64() as f32,
            normal.z.to_f64() as f32,
        );
        plane.set_plane(&member, &normal);
    }

    /// Transforms a plane by this matrix (out-of-place variant)
    pub fn transform_plane_out(&self, input: &Plane3d<f32>, out: &mut Plane3d<f32>) {
        *out = *input;
        self.transform_plane(out);
    }

    /// Transforms an axis aligned bounding box more accurately than
    /// transformBox()
    pub fn transform_box_ex(&self, bx: &mut Aabbox3d<f32>) {
        let amin = [
            bx.min_edge.x.to_f64() as f32,
            bx.min_edge.y.to_f64() as f32,
            bx.min_edge.z.to_f64() as f32,
        ];
        let amax = [
            bx.max_edge.x.to_f64() as f32,
            bx.max_edge.y.to_f64() as f32,
            bx.max_edge.z.to_f64() as f32,
        ];

        let mut bmin = [0.0f32; 3];
        let mut bmax = [0.0f32; 3];

        bmin[0] = self.m[12].to_f64() as f32;
        bmax[0] = bmin[0];
        bmin[1] = self.m[13].to_f64() as f32;
        bmax[1] = bmin[1];
        bmin[2] = self.m[14].to_f64() as f32;
        bmax[2] = bmin[2];

        for i in 0..3usize {
            for j in 0..3usize {
                let a = self.at(j, i).to_f64() as f32 * amin[j];
                let b = self.at(j, i).to_f64() as f32 * amax[j];

                if a < b {
                    bmin[i] += a;
                    bmax[i] += b;
                } else {
                    bmin[i] += b;
                    bmax[i] += a;
                }
            }
        }

        bx.min_edge = Vector3d::from_vector(&Vector3d::new(
            f64::from(bmin[0]),
            f64::from(bmin[1]),
            f64::from(bmin[2]),
        ));
        bx.max_edge = Vector3d::from_vector(&Vector3d::new(
            f64::from(bmax[0]),
            f64::from(bmax[1]),
            f64::from(bmax[2]),
        ));
    }

    /// Multiplies this matrix by a 1x4 matrix
    pub fn multiply_with_1x4_matrix(&self, matrix: &mut [T; 4]) {
        let mat: [T; 4] = *matrix;

        matrix[0] = self.m[0] * mat[0] + self.m[4] * mat[1] + self.m[8] * mat[2] + self.m[12] * mat[3];
        matrix[1] = self.m[1] * mat[0] + self.m[5] * mat[1] + self.m[9] * mat[2] + self.m[13] * mat[3];
        matrix[2] = self.m[2] * mat[0] + self.m[6] * mat[1] + self.m[10] * mat[2] + self.m[14] * mat[3];
        matrix[3] = self.m[3] * mat[0] + self.m[7] * mat[1] + self.m[11] * mat[2] + self.m[15] * mat[3];
    }

    /// Calculates the determinant using the rule of Sarrus.
    pub fn determinant(&self) -> T {
        let m = &self.m;
        T::from_f64(
            (m[0].to_f64() * m[5].to_f64() - m[1].to_f64() * m[4].to_f64())
                * (m[10].to_f64() * m[15].to_f64() - m[11].to_f64() * m[14].to_f64())
                - (m[0].to_f64() * m[6].to_f64() - m[2].to_f64() * m[4].to_f64())
                    * (m[9].to_f64() * m[15].to_f64() - m[11].to_f64() * m[13].to_f64())
                + (m[0].to_f64() * m[7].to_f64() - m[3].to_f64() * m[4].to_f64())
                    * (m[9].to_f64() * m[14].to_f64() - m[10].to_f64() * m[13].to_f64())
                + (m[1].to_f64() * m[6].to_f64() - m[2].to_f64() * m[5].to_f64())
                    * (m[8].to_f64() * m[15].to_f64() - m[11].to_f64() * m[12].to_f64())
                - (m[1].to_f64() * m[7].to_f64() - m[3].to_f64() * m[5].to_f64())
                    * (m[8].to_f64() * m[14].to_f64() - m[10].to_f64() * m[12].to_f64())
                + (m[2].to_f64() * m[7].to_f64() - m[3].to_f64() * m[6].to_f64())
                    * (m[8].to_f64() * m[13].to_f64() - m[9].to_f64() * m[12].to_f64()),
        )
    }

    /// Gets the inverse matrix of this one into `out`.
    /// Returns false if there is no inverse matrix.
    pub fn get_inverse(&self, out: &mut Self) -> bool {
        // Calculates the inverse of this Matrix
        // The inverse is calculated using Cramers rule.
        // If no inverse exists then 'false' is returned.
        let m = &self.m;
        let det_f32 = self.determinant().to_f64() as f32;
        let mut d = det_f32 as f64;

        // upstream: iszero(d, FLT_MIN)
        if d.abs() <= f32::MIN_POSITIVE as f64 {
            return false;
        }

        // upstream: d = reciprocal(d) computed in f32
        d = (1.0f32 / det_f32) as f64;

        out.m[0] = T::from_f64(d * (m[5].to_f64() * (m[10].to_f64() * m[15].to_f64() - m[11].to_f64() * m[14].to_f64())
            + m[6].to_f64() * (m[11].to_f64() * m[13].to_f64() - m[9].to_f64() * m[15].to_f64())
            + m[7].to_f64() * (m[9].to_f64() * m[14].to_f64() - m[10].to_f64() * m[13].to_f64())));
        out.m[1] = T::from_f64(d * (m[9].to_f64() * (m[2].to_f64() * m[15].to_f64() - m[3].to_f64() * m[14].to_f64())
            + m[10].to_f64() * (m[3].to_f64() * m[13].to_f64() - m[1].to_f64() * m[15].to_f64())
            + m[11].to_f64() * (m[1].to_f64() * m[14].to_f64() - m[2].to_f64() * m[13].to_f64())));
        out.m[2] = T::from_f64(d * (m[13].to_f64() * (m[2].to_f64() * m[7].to_f64() - m[3].to_f64() * m[6].to_f64())
            + m[14].to_f64() * (m[3].to_f64() * m[5].to_f64() - m[1].to_f64() * m[7].to_f64())
            + m[15].to_f64() * (m[1].to_f64() * m[6].to_f64() - m[2].to_f64() * m[5].to_f64())));
        out.m[3] = T::from_f64(d * (m[1].to_f64() * (m[7].to_f64() * m[10].to_f64() - m[6].to_f64() * m[11].to_f64())
            + m[2].to_f64() * (m[5].to_f64() * m[11].to_f64() - m[7].to_f64() * m[9].to_f64())
            + m[3].to_f64() * (m[6].to_f64() * m[9].to_f64() - m[5].to_f64() * m[10].to_f64())));
        out.m[4] = T::from_f64(d * (m[6].to_f64() * (m[8].to_f64() * m[15].to_f64() - m[11].to_f64() * m[12].to_f64())
            + m[7].to_f64() * (m[10].to_f64() * m[12].to_f64() - m[8].to_f64() * m[14].to_f64())
            + m[4].to_f64() * (m[11].to_f64() * m[14].to_f64() - m[10].to_f64() * m[15].to_f64())));
        out.m[5] = T::from_f64(d * (m[10].to_f64() * (m[0].to_f64() * m[15].to_f64() - m[3].to_f64() * m[12].to_f64())
            + m[11].to_f64() * (m[2].to_f64() * m[12].to_f64() - m[0].to_f64() * m[14].to_f64())
            + m[8].to_f64() * (m[3].to_f64() * m[14].to_f64() - m[2].to_f64() * m[15].to_f64())));
        out.m[6] = T::from_f64(d * (m[14].to_f64() * (m[0].to_f64() * m[7].to_f64() - m[3].to_f64() * m[4].to_f64())
            + m[15].to_f64() * (m[2].to_f64() * m[4].to_f64() - m[0].to_f64() * m[6].to_f64())
            + m[12].to_f64() * (m[3].to_f64() * m[6].to_f64() - m[2].to_f64() * m[7].to_f64())));
        out.m[7] = T::from_f64(d * (m[2].to_f64() * (m[7].to_f64() * m[8].to_f64() - m[4].to_f64() * m[11].to_f64())
            + m[3].to_f64() * (m[4].to_f64() * m[10].to_f64() - m[6].to_f64() * m[8].to_f64())
            + m[0].to_f64() * (m[6].to_f64() * m[11].to_f64() - m[7].to_f64() * m[10].to_f64())));
        out.m[8] = T::from_f64(d * (m[7].to_f64() * (m[8].to_f64() * m[13].to_f64() - m[9].to_f64() * m[12].to_f64())
            + m[4].to_f64() * (m[9].to_f64() * m[15].to_f64() - m[11].to_f64() * m[13].to_f64())
            + m[5].to_f64() * (m[11].to_f64() * m[12].to_f64() - m[8].to_f64() * m[15].to_f64())));
        out.m[9] = T::from_f64(d * (m[11].to_f64() * (m[0].to_f64() * m[13].to_f64() - m[1].to_f64() * m[12].to_f64())
            + m[8].to_f64() * (m[1].to_f64() * m[15].to_f64() - m[3].to_f64() * m[13].to_f64())
            + m[9].to_f64() * (m[3].to_f64() * m[12].to_f64() - m[0].to_f64() * m[15].to_f64())));
        out.m[10] = T::from_f64(d * (m[15].to_f64() * (m[0].to_f64() * m[5].to_f64() - m[1].to_f64() * m[4].to_f64())
            + m[12].to_f64() * (m[1].to_f64() * m[7].to_f64() - m[3].to_f64() * m[5].to_f64())
            + m[13].to_f64() * (m[3].to_f64() * m[4].to_f64() - m[0].to_f64() * m[7].to_f64())));
        out.m[11] = T::from_f64(d * (m[3].to_f64() * (m[5].to_f64() * m[8].to_f64() - m[4].to_f64() * m[9].to_f64())
            + m[0].to_f64() * (m[7].to_f64() * m[9].to_f64() - m[5].to_f64() * m[11].to_f64())
            + m[1].to_f64() * (m[4].to_f64() * m[11].to_f64() - m[7].to_f64() * m[8].to_f64())));
        out.m[12] = T::from_f64(d * (m[4].to_f64() * (m[10].to_f64() * m[13].to_f64() - m[9].to_f64() * m[14].to_f64())
            + m[5].to_f64() * (m[8].to_f64() * m[14].to_f64() - m[10].to_f64() * m[12].to_f64())
            + m[6].to_f64() * (m[9].to_f64() * m[12].to_f64() - m[8].to_f64() * m[13].to_f64())));
        out.m[13] = T::from_f64(d * (m[8].to_f64() * (m[2].to_f64() * m[13].to_f64() - m[1].to_f64() * m[14].to_f64())
            + m[9].to_f64() * (m[0].to_f64() * m[14].to_f64() - m[2].to_f64() * m[12].to_f64())
            + m[10].to_f64() * (m[1].to_f64() * m[12].to_f64() - m[0].to_f64() * m[13].to_f64())));
        out.m[14] = T::from_f64(d * (m[12].to_f64() * (m[2].to_f64() * m[5].to_f64() - m[1].to_f64() * m[6].to_f64())
            + m[13].to_f64() * (m[0].to_f64() * m[6].to_f64() - m[2].to_f64() * m[4].to_f64())
            + m[14].to_f64() * (m[1].to_f64() * m[4].to_f64() - m[0].to_f64() * m[5].to_f64())));
        out.m[15] = T::from_f64(d * (m[0].to_f64() * (m[5].to_f64() * m[10].to_f64() - m[6].to_f64() * m[9].to_f64())
            + m[1].to_f64() * (m[6].to_f64() * m[8].to_f64() - m[4].to_f64() * m[10].to_f64())
            + m[2].to_f64() * (m[4].to_f64() * m[9].to_f64() - m[5].to_f64() * m[8].to_f64())));

        true
    }

    /// Inverts a primitive matrix which only contains a translation and a
    /// rotation. Returns false (mirrors upstream bool, always true).
    pub fn get_inverse_primitive(&self, out: &mut Self) -> bool {
        out.m[0] = self.m[0];
        out.m[1] = self.m[4];
        out.m[2] = self.m[8];
        out.m[3] = T::zero();

        out.m[4] = self.m[1];
        out.m[5] = self.m[5];
        out.m[6] = self.m[9];
        out.m[7] = T::zero();

        out.m[8] = self.m[2];
        out.m[9] = self.m[6];
        out.m[10] = self.m[10];
        out.m[11] = T::zero();

        out.m[12] = T::from_f64(
            -(self.m[12].to_f64() * self.m[0].to_f64()
                + self.m[13].to_f64() * self.m[1].to_f64()
                + self.m[14].to_f64() * self.m[2].to_f64()),
        );
        out.m[13] = T::from_f64(
            -(self.m[12].to_f64() * self.m[4].to_f64()
                + self.m[13].to_f64() * self.m[5].to_f64()
                + self.m[14].to_f64() * self.m[6].to_f64()),
        );
        out.m[14] = T::from_f64(
            -(self.m[12].to_f64() * self.m[8].to_f64()
                + self.m[13].to_f64() * self.m[9].to_f64()
                + self.m[14].to_f64() * self.m[10].to_f64()),
        );
        out.m[15] = T::one();

        true
    }

    /// Calculates inverse of matrix. Slow. Returns false if there is no
    /// inverse matrix.
    pub fn make_inverse(&mut self) -> bool {
        let mut temp = Self::with_constructor(EM4CONST::EM4CONST_NOTHING);

        if self.get_inverse(&mut temp) {
            *self = temp;
            return true;
        }

        false
    }

    // ---- projection builders ----

    /// Builds a right-handed perspective projection matrix based on a field
    /// of view. zClipFromZero: Clipping of z can be projected from 0 to w
    /// when true (D3D style) and from -w to w when false (OGL style).
    pub fn build_projection_matrix_perspective_fov_rh(
        &mut self,
        field_of_view_radians: f32,
        aspect_ratio: f32,
        z_near: f32,
        z_far: f32,
        z_clip_from_zero: bool,
    ) -> &mut Self {
        let h = reciprocal64((field_of_view_radians * 0.5).to_f64().tan());
        let w = T::from_f64(h / aspect_ratio as f64);

        self.m[0] = w;
        self.m[1] = T::zero();
        self.m[2] = T::zero();
        self.m[3] = T::zero();

        self.m[4] = T::zero();
        self.m[5] = T::from_f64(h);
        self.m[6] = T::zero();
        self.m[7] = T::zero();

        self.m[8] = T::zero();
        self.m[9] = T::zero();
        // self.m[10]
        self.m[11] = T::from_f64(-1.0);

        self.m[12] = T::zero();
        self.m[13] = T::zero();
        // self.m[14]
        self.m[15] = T::zero();

        if z_clip_from_zero {
            // DirectX version
            self.m[10] = T::from_f64(z_far as f64 / (z_near - z_far) as f64);
            self.m[14] = T::from_f64(z_near as f64 * z_far as f64 / (z_near - z_far) as f64);
        } else {
            // OpenGL version
            self.m[10] = T::from_f64((z_far + z_near) as f64 / (z_near - z_far) as f64);
            self.m[14] = T::from_f64(2.0 * z_near as f64 * z_far as f64 / (z_near - z_far) as f64);
        }

        self
    }

    /// Builds a left-handed perspective projection matrix based on a field
    /// of view.
    pub fn build_projection_matrix_perspective_fov_lh(
        &mut self,
        field_of_view_radians: f32,
        aspect_ratio: f32,
        z_near: f32,
        z_far: f32,
        z_clip_from_zero: bool,
    ) -> &mut Self {
        let h = reciprocal64((field_of_view_radians * 0.5).to_f64().tan());
        let w = T::from_f64(h / aspect_ratio as f64);

        self.m[0] = w;
        self.m[1] = T::zero();
        self.m[2] = T::zero();
        self.m[3] = T::zero();

        self.m[4] = T::zero();
        self.m[5] = T::from_f64(h);
        self.m[6] = T::zero();
        self.m[7] = T::zero();

        self.m[8] = T::zero();
        self.m[9] = T::zero();
        // self.m[10]
        self.m[11] = T::one();

        self.m[12] = T::zero();
        self.m[13] = T::zero();
        // self.m[14]
        self.m[15] = T::zero();

        if z_clip_from_zero {
            // DirectX version
            self.m[10] = T::from_f64(z_far as f64 / (z_far - z_near) as f64);
            self.m[14] = T::from_f64(-(z_near * z_far) as f64 / (z_far - z_near) as f64);
        } else {
            // OpenGL version
            self.m[10] = T::from_f64((z_far + z_near) as f64 / (z_far - z_near) as f64);
            self.m[14] = T::from_f64(2.0 * z_near as f64 * z_far as f64 / (z_near - z_far) as f64);
        }

        self
    }

    /// Builds a left-handed perspective projection matrix based on a field
    /// of view, with far plane culling at infinity.
    pub fn build_projection_matrix_perspective_fov_infinity_lh(
        &mut self,
        field_of_view_radians: f32,
        aspect_ratio: f32,
        z_near: f32,
        epsilon: f32,
    ) -> &mut Self {
        let h = reciprocal64((field_of_view_radians * 0.5).to_f64().tan());
        let w = T::from_f64(h / aspect_ratio as f64);

        self.m[0] = w;
        self.m[1] = T::zero();
        self.m[2] = T::zero();
        self.m[3] = T::zero();

        self.m[4] = T::zero();
        self.m[5] = T::from_f64(h);
        self.m[6] = T::zero();
        self.m[7] = T::zero();

        self.m[8] = T::zero();
        self.m[9] = T::zero();
        self.m[10] = T::from_f64((1.0 - epsilon) as f64);
        self.m[11] = T::one();

        self.m[12] = T::zero();
        self.m[13] = T::zero();
        self.m[14] = T::from_f64((z_near * (epsilon - 1.0)) as f64);
        self.m[15] = T::zero();

        self
    }

    /// Builds a right-handed perspective projection matrix.
    pub fn build_projection_matrix_perspective_rh(
        &mut self,
        width_of_view_volume: f32,
        height_of_view_volume: f32,
        z_near: f32,
        z_far: f32,
        z_clip_from_zero: bool,
    ) -> &mut Self {
        self.m[0] = T::from_f64((2.0 * z_near / width_of_view_volume) as f64);
        self.m[1] = T::zero();
        self.m[2] = T::zero();
        self.m[3] = T::zero();

        self.m[4] = T::zero();
        self.m[5] = T::from_f64((2.0 * z_near / height_of_view_volume) as f64);
        self.m[6] = T::zero();
        self.m[7] = T::zero();

        self.m[8] = T::zero();
        self.m[9] = T::zero();
        // self.m[10]
        self.m[11] = T::from_f64(-1.0);

        self.m[12] = T::zero();
        self.m[13] = T::zero();
        // self.m[14]
        self.m[15] = T::zero();

        if z_clip_from_zero {
            // DirectX version
            self.m[10] = T::from_f64(z_far as f64 / (z_near - z_far) as f64);
            self.m[14] = T::from_f64(z_near as f64 * z_far as f64 / (z_near - z_far) as f64);
        } else {
            // OpenGL version
            self.m[10] = T::from_f64((z_far + z_near) as f64 / (z_near - z_far) as f64);
            self.m[14] = T::from_f64(2.0 * z_near as f64 * z_far as f64 / (z_near - z_far) as f64);
        }

        self
    }

    /// Builds a left-handed perspective projection matrix.
    pub fn build_projection_matrix_perspective_lh(
        &mut self,
        width_of_view_volume: f32,
        height_of_view_volume: f32,
        z_near: f32,
        z_far: f32,
        z_clip_from_zero: bool,
    ) -> &mut Self {
        self.m[0] = T::from_f64((2.0 * z_near / width_of_view_volume) as f64);
        self.m[1] = T::zero();
        self.m[2] = T::zero();
        self.m[3] = T::zero();

        self.m[4] = T::zero();
        self.m[5] = T::from_f64((2.0 * z_near / height_of_view_volume) as f64);
        self.m[6] = T::zero();
        self.m[7] = T::zero();

        self.m[8] = T::zero();
        self.m[9] = T::zero();
        // self.m[10]
        self.m[11] = T::one();

        self.m[12] = T::zero();
        self.m[13] = T::zero();
        self.m[15] = T::zero();

        if z_clip_from_zero {
            // DirectX version
            self.m[10] = T::from_f64(z_far as f64 / (z_far - z_near) as f64);
            self.m[14] = T::from_f64(z_near as f64 * z_far as f64 / (z_near - z_far) as f64);
        } else {
            // OpenGL version
            self.m[10] = T::from_f64((z_far + z_near) as f64 / (z_far - z_near) as f64);
            self.m[14] = T::from_f64(2.0 * z_near as f64 * z_far as f64 / (z_near - z_far) as f64);
        }

        self
    }

    /// Builds a left-handed orthogonal projection matrix.
    /// zClipFromZero: Clipping of z can be projected from 0 to 1 when true
    /// (D3D style) and from -1 to 1 when false (OGL style).
    pub fn build_projection_matrix_ortho_lh(
        &mut self,
        width_of_view_volume: f32,
        height_of_view_volume: f32,
        z_near: f32,
        z_far: f32,
        z_clip_from_zero: bool,
    ) -> &mut Self {
        self.m[0] = T::from_f64(2.0 / width_of_view_volume as f64);
        self.m[1] = T::zero();
        self.m[2] = T::zero();
        self.m[3] = T::zero();

        self.m[4] = T::zero();
        self.m[5] = T::from_f64(2.0 / height_of_view_volume as f64);
        self.m[6] = T::zero();
        self.m[7] = T::zero();

        self.m[8] = T::zero();
        self.m[9] = T::zero();
        // self.m[10]
        self.m[11] = T::zero();

        self.m[12] = T::zero();
        self.m[13] = T::zero();
        // self.m[14]
        self.m[15] = T::one();

        if z_clip_from_zero {
            self.m[10] = T::from_f64(1.0 / (z_far - z_near) as f64);
            self.m[14] = T::from_f64(z_near as f64 / (z_near - z_far) as f64);
        } else {
            self.m[10] = T::from_f64(2.0 / (z_far - z_near) as f64);
            self.m[14] = T::from_f64(-(z_far + z_near) as f64 / (z_far - z_near) as f64);
        }

        self
    }

    /// Builds a right-handed orthogonal projection matrix.
    pub fn build_projection_matrix_ortho_rh(
        &mut self,
        width_of_view_volume: f32,
        height_of_view_volume: f32,
        z_near: f32,
        z_far: f32,
        z_clip_from_zero: bool,
    ) -> &mut Self {
        self.m[0] = T::from_f64(2.0 / width_of_view_volume as f64);
        self.m[1] = T::zero();
        self.m[2] = T::zero();
        self.m[3] = T::zero();

        self.m[4] = T::zero();
        self.m[5] = T::from_f64(2.0 / height_of_view_volume as f64);
        self.m[6] = T::zero();
        self.m[7] = T::zero();

        self.m[8] = T::zero();
        self.m[9] = T::zero();
        // self.m[10]
        self.m[11] = T::zero();

        self.m[12] = T::zero();
        self.m[13] = T::zero();
        // self.m[14]
        self.m[15] = T::one();

        if z_clip_from_zero {
            self.m[10] = T::from_f64(1.0 / (z_near - z_far) as f64);
            self.m[14] = T::from_f64(z_near as f64 / (z_near - z_far) as f64);
        } else {
            self.m[10] = T::from_f64(2.0 / (z_near - z_far) as f64);
            self.m[14] = T::from_f64(-(z_far + z_near) as f64 / (z_far - z_near) as f64);
        }

        self
    }

    /// Builds a left-handed look-at matrix.
    /// NOTE: upVector must not be collinear to the position-to-target vector
    pub fn build_camera_look_at_matrix_lh(
        &mut self,
        position: &Vector3d<f32>,
        target: &Vector3d<f32>,
        up_vector: &Vector3d<f32>,
    ) -> &mut Self {
        let mut zaxis = target.sub(position);
        zaxis.normalize();

        let mut xaxis = up_vector.cross_product(&zaxis);
        xaxis.normalize();

        let yaxis = zaxis.cross_product(&xaxis);

        self.m[0] = T::from_f64(xaxis.x.to_f64());
        self.m[1] = T::from_f64(yaxis.x.to_f64());
        self.m[2] = T::from_f64(zaxis.x.to_f64());
        self.m[3] = T::zero();

        self.m[4] = T::from_f64(xaxis.y.to_f64());
        self.m[5] = T::from_f64(yaxis.y.to_f64());
        self.m[6] = T::from_f64(zaxis.y.to_f64());
        self.m[7] = T::zero();

        self.m[8] = T::from_f64(xaxis.z.to_f64());
        self.m[9] = T::from_f64(yaxis.z.to_f64());
        self.m[10] = T::from_f64(zaxis.z.to_f64());
        self.m[11] = T::zero();

        self.m[12] = T::from_f64(-xaxis.dot_product(position).to_f64());
        self.m[13] = T::from_f64(-yaxis.dot_product(position).to_f64());
        self.m[14] = T::from_f64(-zaxis.dot_product(position).to_f64());
        self.m[15] = T::one();

        self
    }

    /// Builds a right-handed look-at matrix.
    /// NOTE: upVector must not be collinear to the position-to-target vector
    pub fn build_camera_look_at_matrix_rh(
        &mut self,
        position: &Vector3d<f32>,
        target: &Vector3d<f32>,
        up_vector: &Vector3d<f32>,
    ) -> &mut Self {
        let mut zaxis = position.sub(target);
        zaxis.normalize();

        let mut xaxis = up_vector.cross_product(&zaxis);
        xaxis.normalize();

        let yaxis = zaxis.cross_product(&xaxis);

        self.m[0] = T::from_f64(xaxis.x.to_f64());
        self.m[1] = T::from_f64(yaxis.x.to_f64());
        self.m[2] = T::from_f64(zaxis.x.to_f64());
        self.m[3] = T::zero();

        self.m[4] = T::from_f64(xaxis.y.to_f64());
        self.m[5] = T::from_f64(yaxis.y.to_f64());
        self.m[6] = T::from_f64(zaxis.y.to_f64());
        self.m[7] = T::zero();

        self.m[8] = T::from_f64(xaxis.z.to_f64());
        self.m[9] = T::from_f64(yaxis.z.to_f64());
        self.m[10] = T::from_f64(zaxis.z.to_f64());
        self.m[11] = T::zero();

        self.m[12] = T::from_f64(-xaxis.dot_product(position).to_f64());
        self.m[13] = T::from_f64(-yaxis.dot_product(position).to_f64());
        self.m[14] = T::from_f64(-zaxis.dot_product(position).to_f64());
        self.m[15] = T::one();

        self
    }

    /// Builds a matrix that flattens geometry into a plane.
    /// `point` is a value between 0 and 1 describing the light source:
    /// 1 is a point light, 0 is a directional light.
    pub fn build_shadow_matrix(&mut self, light: &Vector3d<f32>, plane: &Plane3d<f32>, point: f32) -> &mut Self {
        let mut plane = *plane;
        plane.normal.normalize();
        let d = plane.normal.dot_product(light);

        self.m[0] = T::from_f64((-plane.normal.x * light.x + d) as f64);
        self.m[1] = T::from_f64((-plane.normal.x * light.y) as f64);
        self.m[2] = T::from_f64((-plane.normal.x * light.z) as f64);
        self.m[3] = T::from_f64((-plane.normal.x * point) as f64);

        self.m[4] = T::from_f64((-plane.normal.y * light.x) as f64);
        self.m[5] = T::from_f64((-plane.normal.y * light.y + d) as f64);
        self.m[6] = T::from_f64((-plane.normal.y * light.z) as f64);
        self.m[7] = T::from_f64((-plane.normal.y * point) as f64);

        self.m[8] = T::from_f64((-plane.normal.z * light.x) as f64);
        self.m[9] = T::from_f64((-plane.normal.z * light.y) as f64);
        self.m[10] = T::from_f64((-plane.normal.z * light.z + d) as f64);
        self.m[11] = T::from_f64((-plane.normal.z * point) as f64);

        self.m[12] = T::from_f64((-plane.d * light.x) as f64);
        self.m[13] = T::from_f64((-plane.d * light.y) as f64);
        self.m[14] = T::from_f64((-plane.d * light.z) as f64);
        self.m[15] = T::from_f64((-plane.d * point + d) as f64);

        self
    }

    /// Builds a matrix which transforms a normalized Device Coordinate to
    /// Device Coordinates. Used to scale <-1,-1><1,1> to viewport, for
    /// example from <-1,-1> <1,1> to the viewport <0,0><0,640>.
    pub fn build_ndc_to_dc_matrix(&mut self, viewport: &Rect<i32>, z_scale: f32) -> &mut Self {
        let scale_x = (viewport.get_width().to_f64() as f32 - 0.75) * 0.5;
        let scale_y = -(viewport.get_height().to_f64() as f32 - 0.75) * 0.5;

        let dx = -0.5f32
            + ((viewport.upper_left_corner.x as f32 + viewport.lower_right_corner.x as f32) * 0.5);
        let dy = -0.5f32
            + ((viewport.upper_left_corner.y as f32 + viewport.lower_right_corner.y as f32) * 0.5);

        self.make_identity();
        self.m[12] = T::from_f64(dx as f64);
        self.m[13] = T::from_f64(dy as f64);
        self.set_scale(&Vector3d::new(
            T::from_f64(scale_x as f64),
            T::from_f64(scale_y as f64),
            T::from_f64(z_scale as f64),
        ))
    }

    /// Creates a new matrix as interpolated matrix from this and the passed
    /// one. `time` must be a value between 0 and 1.
    pub fn interpolate(&self, b: &Self, time: f32) -> Self {
        let mut mat = Self::with_constructor(EM4CONST::EM4CONST_NOTHING);

        for i in (0..16usize).step_by(4) {
            mat.m[i] = T::from_f64(
                self.m[i].to_f64() + ((b.m[i].to_f64() - self.m[i].to_f64()) * time as f64),
            );
            mat.m[i + 1] = T::from_f64(
                self.m[i + 1].to_f64()
                    + ((b.m[i + 1].to_f64() - self.m[i + 1].to_f64()) * time as f64),
            );
            mat.m[i + 2] = T::from_f64(
                self.m[i + 2].to_f64()
                    + ((b.m[i + 2].to_f64() - self.m[i + 2].to_f64()) * time as f64),
            );
            mat.m[i + 3] = T::from_f64(
                self.m[i + 3].to_f64()
                    + ((b.m[i + 3].to_f64() - self.m[i + 3].to_f64()) * time as f64),
            );
        }
        mat
    }

    /// Gets transposed matrix
    pub fn get_transposed(&self) -> Self {
        let mut t = Self::with_constructor(EM4CONST::EM4CONST_NOTHING);
        self.get_transposed_into(&mut t);
        t
    }

    /// Gets transposed matrix into `o`
    pub fn get_transposed_into(&self, o: &mut Self) {
        o.m[0] = self.m[0];
        o.m[1] = self.m[4];
        o.m[2] = self.m[8];
        o.m[3] = self.m[12];

        o.m[4] = self.m[1];
        o.m[5] = self.m[5];
        o.m[6] = self.m[9];
        o.m[7] = self.m[13];

        o.m[8] = self.m[2];
        o.m[9] = self.m[6];
        o.m[10] = self.m[10];
        o.m[11] = self.m[14];

        o.m[12] = self.m[3];
        o.m[13] = self.m[7];
        o.m[14] = self.m[11];
        o.m[15] = self.m[15];
    }

    /// Builds a matrix that rotates from one vector to another.
    /// http://www.euclideanspace.com/maths/geometry/rotations/conversions/angleToMatrix/index.htm
    pub fn build_rotate_from_to(&mut self, from: &Vector3d<f32>, to: &Vector3d<f32>) -> &mut Self {
        // unit vectors
        let mut f = *from;
        let mut t = *to;
        f.normalize();
        t.normalize();

        // axis multiplication by sin
        let vs = t.cross_product(&f);

        // axis of rotation
        let mut v = vs;
        v.normalize();

        // cosine angle
        let ca = f.dot_product(&t);

        // upstream does all of this math in f32 (vector3df) and converts the
        // results on assignment to M[]
        let mut vt = v.mul_scalar(1.0f32 - ca);

        self.m[0] = T::from_f64((vt.x * v.x + ca) as f64);
        self.m[5] = T::from_f64((vt.y * v.y + ca) as f64);
        self.m[10] = T::from_f64((vt.z * v.z + ca) as f64);

        vt.x *= v.y;
        vt.z *= v.x;
        vt.y *= v.z;

        self.m[1] = T::from_f64((vt.x - vs.z) as f64);
        self.m[2] = T::from_f64((vt.z + vs.y) as f64);
        self.m[3] = T::zero();

        self.m[4] = T::from_f64((vt.x + vs.z) as f64);
        self.m[6] = T::from_f64((vt.y - vs.x) as f64);
        self.m[7] = T::zero();

        self.m[8] = T::from_f64((vt.z - vs.y) as f64);
        self.m[9] = T::from_f64((vt.y + vs.x) as f64);
        self.m[11] = T::zero();

        self.m[12] = T::zero();
        self.m[13] = T::zero();
        self.m[14] = T::zero();
        self.m[15] = T::one();

        self
    }

    /// Builds a matrix which rotates a source vector to a look vector over an
    /// arbitrary axis.
    pub fn build_axis_aligned_billboard(
        &mut self,
        cam_pos: &Vector3d<f32>,
        center: &Vector3d<f32>,
        translation: &Vector3d<f32>,
        axis: &Vector3d<f32>,
        from: &Vector3d<f32>,
    ) {
        // axis of rotation
        let mut up = *axis;
        up.normalize();
        let forward = cam_pos.sub(center);
        let mut forward = forward;
        forward.normalize();
        let mut right = up.cross_product(&forward);
        right.normalize();

        // correct look vector
        let look = right.cross_product(&up);

        // rotate from to
        // axis multiplication by sin
        let vs = look.cross_product(from);

        // cosine angle
        let ca = from.dot_product(&look);

        let mut vt = up.mul_scalar(1.0f32 - ca);

        self.m[0] = T::from_f64((vt.x * up.x + ca) as f64);
        self.m[5] = T::from_f64((vt.y * up.y + ca) as f64);
        self.m[10] = T::from_f64((vt.z * up.z + ca) as f64);

        vt.x *= up.y;
        vt.z *= up.x;
        vt.y *= up.z;

        self.m[1] = T::from_f64((vt.x - vs.z) as f64);
        self.m[2] = T::from_f64((vt.z + vs.y) as f64);
        self.m[3] = T::zero();

        self.m[4] = T::from_f64((vt.x + vs.z) as f64);
        self.m[6] = T::from_f64((vt.y - vs.x) as f64);
        self.m[7] = T::zero();

        self.m[8] = T::from_f64((vt.z - vs.y) as f64);
        self.m[9] = T::from_f64((vt.y + vs.x) as f64);
        self.m[11] = T::zero();

        self.set_rotation_center(center, translation);
    }

    /// Builds a combined matrix which translates to a center before rotation
    /// and translates from origin afterwards.
    pub fn set_rotation_center(&mut self, center: &Vector3d<f32>, translation: &Vector3d<f32>) {
        self.m[12] = T::from_f64(
            -(self.m[0].to_f64() * center.x.to_f64())
                - (self.m[4].to_f64() * center.y.to_f64())
                - (self.m[8].to_f64() * center.z.to_f64())
                + (center.x.to_f64() - translation.x.to_f64()),
        );
        self.m[13] = T::from_f64(
            -(self.m[1].to_f64() * center.x.to_f64())
                - (self.m[5].to_f64() * center.y.to_f64())
                - (self.m[9].to_f64() * center.z.to_f64())
                + (center.y.to_f64() - translation.y.to_f64()),
        );
        self.m[14] = T::from_f64(
            -(self.m[2].to_f64() * center.x.to_f64())
                - (self.m[6].to_f64() * center.y.to_f64())
                - (self.m[10].to_f64() * center.z.to_f64())
                + (center.z.to_f64() - translation.z.to_f64()),
        );
        self.m[15] = T::one();
    }

    /// Set to a texture transformation matrix with the given parameters.
    /// Generate texture coordinates as linear functions so that:
    ///   u = Ux*x + Uy*y + Uz*z + Uw
    ///   v = Vx*x + Vy*y + Vz*z + Vw
    pub fn build_texture_transform(
        &mut self,
        rotate_rad: f32,
        rotatecenter: &Vector2d<f32>,
        translate: &Vector2d<f32>,
        scale: &Vector2d<f32>,
    ) -> &mut Self {
        let c = rotate_rad.cos();
        let s = rotate_rad.sin();

        self.m[0] = T::from_f64((c * scale.x) as f64);
        self.m[1] = T::from_f64((s * scale.y) as f64);
        self.m[2] = T::zero();
        self.m[3] = T::zero();

        self.m[4] = T::from_f64((-s * scale.x) as f64);
        self.m[5] = T::from_f64((c * scale.y) as f64);
        self.m[6] = T::zero();
        self.m[7] = T::zero();

        self.m[8] = T::from_f64(
            (c * scale.x * rotatecenter.x + -s * rotatecenter.y + translate.x) as f64,
        );
        self.m[9] = T::from_f64(
            (s * scale.y * rotatecenter.x + c * rotatecenter.y + translate.y) as f64,
        );
        self.m[10] = T::one();
        self.m[11] = T::zero();

        self.m[12] = T::zero();
        self.m[13] = T::zero();
        self.m[14] = T::zero();
        self.m[15] = T::one();

        self
    }

    /// Set texture transformation rotation. Rotate about z axis, recenter at
    /// (0.5,0.5). Doesn't clear other elements than those affected.
    pub fn set_texture_rotation_center(&mut self, rotate_rad: f32) -> &mut Self {
        let c = rotate_rad.cos();
        let s = rotate_rad.sin();
        self.m[0] = T::from_f64(c as f64);
        self.m[1] = T::from_f64(s as f64);

        self.m[4] = T::from_f64((-s) as f64);
        self.m[5] = T::from_f64(c as f64);

        self.m[8] = T::from_f64((0.5f32 * (s - c) + 0.5) as f64);
        self.m[9] = T::from_f64((-0.5f32 * (s + c) + 0.5) as f64);

        self
    }

    /// Set texture transformation translation
    pub fn set_texture_translate(&mut self, x: f32, y: f32) -> &mut Self {
        self.m[8] = T::from_f64(x as f64);
        self.m[9] = T::from_f64(y as f64);
        self
    }

    /// Get texture transformation translation
    pub fn get_texture_translate(&self) -> (f32, f32) {
        (self.m[8].to_f64() as f32, self.m[9].to_f64() as f32)
    }

    /// Set texture transformation translation, using a transposed
    /// representation
    pub fn set_texture_translate_transposed(&mut self, x: f32, y: f32) -> &mut Self {
        self.m[2] = T::from_f64(x as f64);
        self.m[6] = T::from_f64(y as f64);
        self
    }

    /// Set texture transformation scale
    pub fn set_texture_scale(&mut self, sx: f32, sy: f32) -> &mut Self {
        self.m[0] = T::from_f64(sx as f64);
        self.m[5] = T::from_f64(sy as f64);
        self
    }

    /// Get texture transformation scale
    pub fn get_texture_scale(&self) -> (f32, f32) {
        (self.m[0].to_f64() as f32, self.m[5].to_f64() as f32)
    }

    /// Set texture transformation scale, and recenter at (0.5,0.5)
    pub fn set_texture_scale_center(&mut self, sx: f32, sy: f32) -> &mut Self {
        self.m[0] = T::from_f64(sx as f64);
        self.m[5] = T::from_f64(sy as f64);
        self.m[8] = T::from_f64((0.5f32 - 0.5f32 * sx) as f64);
        self.m[9] = T::from_f64((0.5f32 - 0.5f32 * sy) as f64);
        self
    }

    /// Sets all matrix data members at once
    pub fn set_m(&mut self, data: &[T; 16]) -> &mut Self {
        self.m = *data;
        self
    }

    /// Compare two matrices using the equal method
    pub fn equals(&self, other: &Self, tolerance: T) -> bool {
        for i in 0..16 {
            if !T::equals(self.m[i], other.m[i], tolerance) {
                return false;
            }
        }
        true
    }

    /// Check whether matrix is a 3d affine transform (last column is
    /// approximately 0, 0, 0, 1)
    pub fn is_affine(&self, tolerance: T) -> bool {
        let eq = |a: T, b: T| T::equals(a, b, tolerance);
        eq(self.at(0, 3), T::zero())
            && eq(self.at(1, 3), T::zero())
            && eq(self.at(2, 3), T::zero())
            && eq(self.at(3, 3), T::one())
    }
}

// `operator*(scalar, matrix)` (scalar on the left)
impl<T: Scalar> CMatrix4<T> {
    pub fn mul_scalar_left(scalar: T, mat: &Self) -> Self {
        mat.mul_scalar(scalar)
    }
}

/// Typedef for f32 matrix (`core::matrix4`)
#[allow(non_camel_case_types)]
pub type Matrix4 = CMatrix4<f32>;

/// upstream default rounding tolerance for `CMatrix4<f32>::equals`
/// (`ROUNDING_ERROR_f64` cast to f32)
pub fn matrix4_default_tolerance() -> f32 {
    ROUNDING_ERROR_F64 as f32
}

/// Silence unused-import warnings while keeping upstream include parity
/// (irrMath.h's `round32`, `reciprocal` and `iszero` are part of the surface).
#[allow(unused)]
fn _unused(x: f32) -> f32 {
    let _ = (round32(x), reciprocal(x));
    x
}
