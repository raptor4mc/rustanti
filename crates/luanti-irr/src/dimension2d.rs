// SPDX-License-Identifier: LGPL-2.1-or-later
// Port of upstream `irr/include/dimension2d.h`.
//
// The cross-type constructor/assignment templates (`dimension2d<U>`) are
// covered by `from` / `from_other` helpers instead of trait conversions.

use crate::irr_math::{rounding_cast, Scalar};

/// Specifies a 2 dimensional size.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub struct Dimension2d<T> {
    /// Width of the dimension.
    pub width: T,
    /// Height of the dimension.
    pub height: T,
}

impl<T: Scalar> Dimension2d<T> {
    /// Constructor with width and height
    #[inline]
    pub fn with(width: T, height: T) -> Self {
        Self { width, height }
    }

    /// `explicit dimension2d(const dimension2d<U> &other)`
    #[inline]
    pub fn from_other<U: Scalar>(other: Dimension2d<U>) -> Self {
        Self {
            width: rounding_cast::<T>(other.width.to_f64()),
            height: rounding_cast::<T>(other.height.to_f64()),
        }
    }

    /// Set to new values
    #[inline]
    pub fn set(&mut self, width: T, height: T) -> &mut Self {
        self.width = width;
        self.height = height;
        self
    }

    /// Divide width and height by scalar
    #[inline]
    pub fn div_assign(&mut self, scale: T) -> &mut Self {
        self.width = self.width / scale;
        self.height = self.height / scale;
        self
    }

    /// Divide width and height by scalar
    #[inline]
    pub fn div(&self, scale: T) -> Self {
        Self {
            width: self.width / scale,
            height: self.height / scale,
        }
    }

    /// Multiply width and height by scalar
    #[inline]
    pub fn mul_assign(&mut self, scale: T) -> &mut Self {
        self.width = self.width * scale;
        self.height = self.height * scale;
        self
    }

    /// Multiply width and height by scalar
    #[inline]
    pub fn mul(&self, scale: T) -> Self {
        Self {
            width: self.width * scale,
            height: self.height * scale,
        }
    }

    /// Add another dimension to this one.
    #[inline]
    pub fn add_assign(&mut self, other: &Self) -> &mut Self {
        self.width = self.width + other.width;
        self.height = self.height + other.height;
        self
    }

    /// Add two dimensions
    #[inline]
    pub fn add(&self, other: &Self) -> Self {
        Self {
            width: self.width + other.width,
            height: self.height + other.height,
        }
    }

    /// Subtract a dimension from this one
    #[inline]
    pub fn sub_assign(&mut self, other: &Self) -> &mut Self {
        self.width = self.width - other.width;
        self.height = self.height - other.height;
        self
    }

    /// Subtract one dimension from another
    #[inline]
    pub fn sub(&self, other: &Self) -> Self {
        Self {
            width: self.width - other.width,
            height: self.height - other.height,
        }
    }

    /// Get area
    #[inline]
    pub fn get_area(&self) -> T {
        self.width * self.height
    }

    /// Get the optimal size according to some properties
    ///
    /// This is a function often used for texture dimension calculations.
    /// The function returns the next larger or smaller dimension which is a
    /// power-of-two dimension (2^n,2^m) and/or square (width=height).
    #[allow(clippy::needless_range_loop)]
    pub fn get_optimal_size(
        &self,
        require_power_of_two: bool,
        require_square: bool,
        larger: bool,
        max_value: u32,
    ) -> Self {
        let width_u32 = self.width.to_f64() as u32;
        let height_u32 = self.height.to_f64() as u32;
        let mut i: u32 = 1;
        let mut j: u32 = 1;
        if require_power_of_two {
            while i < width_u32 {
                i <<= 1;
            }
            if !larger && i != 1 && i != width_u32 {
                i >>= 1;
            }
            while j < height_u32 {
                j <<= 1;
            }
            if !larger && j != 1 && j != height_u32 {
                j >>= 1;
            }
        } else {
            i = width_u32;
            j = height_u32;
        }

        if require_square {
            if (larger && (i > j)) || (!larger && (i < j)) {
                j = i;
            } else {
                i = j;
            }
        }

        if max_value > 0 && i > max_value {
            i = max_value;
        }

        if max_value > 0 && j > max_value {
            j = max_value;
        }

        Self::with(rounding_cast::<T>(i as f64), rounding_cast::<T>(j as f64))
    }

    /// Get the interpolated dimension
    /// d=0 returns other, d=1 returns this, values between interpolate.
    pub fn get_interpolated(&self, other: &Self, d: f32) -> Self {
        let inv = 1.0 - d;
        Self::with(
            rounding_cast::<T>(other.width.to_f64() * inv as f64 + self.width.to_f64() * d as f64),
            rounding_cast::<T>(
                other.height.to_f64() * inv as f64 + self.height.to_f64() * d as f64,
            ),
        )
    }
}

impl<T: PartialEq> PartialEq<(T, T)> for Dimension2d<T> {
    fn eq(&self, other: &(T, T)) -> bool {
        self.width == other.0 && self.height == other.1
    }
}

/// Typedef for an f32 dimension.
pub type Dimension2df = Dimension2d<f32>;
/// Typedef for an unsigned integer dimension.
pub type Dimension2du = Dimension2d<u32>;
/// Typedef for an integer dimension.
pub type Dimension2di = Dimension2d<i32>;
