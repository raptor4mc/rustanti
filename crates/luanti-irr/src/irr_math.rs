// SPDX-License-Identifier: LGPL-2.1-or-later
// Port of upstream `irr/include/irrMath.h`.
//
// The C++ free function templates over arithmetic types become methods on a
// small `Scalar` trait; float-only helpers keep their exact upstream
// signatures and quirks (e.g. `round_` = `floor(x + 0.5)`).

use std::fmt::Debug;
use std::ops::{Add, Div, Mul, Sub};

/// Rounding error constant often used when comparing f32 values.
pub const ROUNDING_ERROR_F32: f32 = 0.000001;
/// Rounding error constant often used when comparing f64 values.
pub const ROUNDING_ERROR_F64: f64 = 0.00000001;

/// Constant for PI.
pub const PI: f32 = std::f32::consts::PI;
/// Constant for 64bit PI.
pub const PI64: f64 = std::f64::consts::PI;

/// 32bit Constant for converting from degrees to radians
pub const DEGTORAD: f32 = PI / 180.0;
/// 32bit constant for converting from radians to degrees (formally known as GRAD_PI)
pub const RADTODEG: f32 = 180.0 / PI;
/// 64bit constant for converting from degrees to radians (formally known as GRAD_PI2)
pub const DEGTORAD64: f64 = PI64 / 180.0;
/// 64bit constant for converting from radians to degrees
pub const RADTODEG64: f64 = 180.0 / PI64;

/// Utility function to convert a radian value to degrees
pub const fn rad_to_deg_f32(radians: f32) -> f32 {
    RADTODEG * radians
}
/// Utility function to convert a radian value to degrees (f64)
pub const fn rad_to_deg(radians: f64) -> f64 {
    RADTODEG64 * radians
}
/// Utility function to convert a degrees value to radians
pub const fn deg_to_rad_f32(degrees: f32) -> f32 {
    DEGTORAD * degrees
}
/// Utility function to convert a degrees value to radians (f64)
pub const fn deg_to_rad(degrees: f64) -> f64 {
    DEGTORAD64 * degrees
}

/// Common arithmetic/numeric behavior shared by the types the Irrlicht
/// templates were instantiated with upstream (`f32`, `f64`, `s32`, `s64`).
pub trait Scalar:
    Copy
    + PartialEq
    + PartialOrd
    + Debug
    + Add<Output = Self>
    + Sub<Output = Self>
    + Mul<Output = Self>
    + Div<Output = Self>
    + 'static
{
    /// True if the type is floating point (matters for `rounding_cast`).
    const IS_FLOAT: bool;

    fn zero() -> Self;
    fn one() -> Self;
    /// C++-style `(T)someF64` cast: truncating for integral types.
    /// Out-of-range values wrap (upstream is UB; we define it explicitly).
    fn from_f64(x: f64) -> Self;
    fn to_f64(self) -> f64;
    fn sqrt(self) -> Self;
    fn abs(self) -> Self;
    /// `core::equals(a, b, tolerance)`: exact equality for integral types,
    /// absolute-tolerance comparison for floating point types.
    fn equals(a: Self, b: Self, tolerance: Self) -> bool;
}

macro_rules! impl_float_scalar {
    ($t:ty, $rounding:expr) => {
        impl Scalar for $t {
            const IS_FLOAT: bool = true;
            #[inline]
            fn zero() -> Self {
                0.0
            }
            #[inline]
            fn one() -> Self {
                1.0
            }
            #[inline]
            fn from_f64(x: f64) -> Self {
                x as $t
            }
            #[inline]
            fn to_f64(self) -> f64 {
                self as f64
            }
            #[inline]
            fn sqrt(self) -> Self {
                self.sqrt()
            }
            #[inline]
            fn abs(self) -> Self {
                self.abs()
            }
            #[inline]
            fn equals(a: Self, b: Self, tolerance: Self) -> bool {
                (a - b).abs() <= tolerance
            }
        }
    };
}

impl_float_scalar!(f32, ROUNDING_ERROR_F32);
impl_float_scalar!(f64, ROUNDING_ERROR_F64);

/// `core::roundingError<T>()` for f32.
#[inline]
pub fn rounding_error_f32() -> f32 {
    ROUNDING_ERROR_F32
}

/// `core::roundingError<T>()` for f64.
#[inline]
pub fn rounding_error_f64() -> f64 {
    ROUNDING_ERROR_F64
}

macro_rules! impl_int_scalar {
    ($t:ty) => {
        impl Scalar for $t {
            const IS_FLOAT: bool = false;
            #[inline]
            fn zero() -> Self {
                0
            }
            #[inline]
            fn one() -> Self {
                1
            }
            #[inline]
            fn from_f64(x: f64) -> Self {
                // Upstream (T) cast is UB out of range; define it as wrapping.
                // Positive/negative values beyond the range wrap around.
                let t = x as i64 as $t;
                t
            }
            #[inline]
            fn to_f64(self) -> f64 {
                self as f64
            }
            #[inline]
            fn sqrt(self) -> Self {
                // upstream: squareroot(s32) casts through f32
                (self as $t as f32).sqrt() as $t
            }
            #[inline]
            fn abs(self) -> Self {
                self.wrapping_abs()
            }
            #[inline]
            fn equals(a: Self, b: Self, _tolerance: Self) -> bool {
                a == b
            }
        }
    };
}

impl_int_scalar!(i16);
impl_int_scalar!(i32);
impl_int_scalar!(i64);

/// `core::rounding_cast<T>(x)`: like a `(T)` cast from a float, but rounds
/// instead of truncating when the target type is integral.
#[inline]
pub fn rounding_cast<T: Scalar>(x: f64) -> T {
    if T::IS_FLOAT {
        T::from_f64(x)
    } else {
        // (T)std::round(x)
        T::from_f64(x.round())
    }
}

/// returns minimum of two values.
#[inline]
pub fn min_<T: PartialOrd>(a: T, b: T) -> T {
    if a < b {
        a
    } else {
        b
    }
}

/// returns minimum of three values.
#[inline]
pub fn min3_<T: PartialOrd>(a: T, b: T, c: T) -> T {
    if a < b {
        min_(a, c)
    } else {
        min_(b, c)
    }
}

/// returns maximum of two values.
#[inline]
pub fn max_<T: PartialOrd>(a: T, b: T) -> T {
    if a < b {
        b
    } else {
        a
    }
}

/// returns maximum of three values.
#[inline]
pub fn max3_<T: PartialOrd>(a: T, b: T, c: T) -> T {
    if a < b {
        max3_(b, c, a)
    } else {
        max_(a, c)
    }
}

/// returns linear interpolation of a and b with ratio t
/// return: a if t==0, b if t==1, and the linear interpolation else
#[inline]
pub fn lerp(a: f32, b: f32, t: f32) -> f32 {
    (a * (1.0 - t)) + (b * t)
}

/// clamps a value between low and high
#[inline]
pub fn clamp<T: PartialOrd>(value: T, low: T, high: T) -> T {
    min_(max_(value, low), high)
}

/// `core::equalsRelative(a, b, factor)`: MAD-wise relative comparison
/// without division (kept bit-exact, including the float artifacts).
#[inline]
pub fn equals_relative<T: Scalar + std::ops::Neg<Output = T>>(a: T, b: T, factor: T) -> bool {
    let maxi = max_(a, b);
    let mini = min_(a, b);
    let max_magnitude = max_(maxi, -mini);
    (max_magnitude * factor + maxi) == (max_magnitude * factor + mini)
}

/// `core::relativeErrorFactor<T>()`: 1 by default, 4 for f32, 8 for f64.
#[inline]
pub fn relative_error_factor_f32() -> f32 {
    4.0
}
/// `core::relativeErrorFactor<T>()` for f64.
#[inline]
pub fn relative_error_factor_f64() -> f64 {
    8.0
}
/// `core::relativeErrorFactor<T>()` for integral types.
#[inline]
pub fn relative_error_factor_int<T: Scalar>() -> T {
    T::one()
}

/// returns if a equals zero, taking rounding errors into account (f64)
#[inline]
pub fn iszero_f64(a: f64, tolerance: f64) -> bool {
    a.abs() <= tolerance
}

/// returns if a equals zero, taking rounding errors into account (f32)
#[inline]
pub fn iszero_f32(a: f32, tolerance: f32) -> bool {
    a.abs() <= tolerance
}

/// returns if a equals not zero, taking rounding errors into account (f32)
#[inline]
pub fn isnotzero(a: f32, tolerance: f32) -> bool {
    a.abs() > tolerance
}

/// returns if a equals zero, taking rounding errors into account (s32)
#[inline]
pub fn iszero_s32(a: i32, tolerance: i32) -> bool {
    (a & 0x7ffffff) <= tolerance
}

/// NOTE: This is not as exact as the c99/c++11 round function, especially at
/// high numbers starting with 8388609 (only low number which seems to go wrong
/// is 0.49999997 which is rounded to 1). Also negative 0.5 is rounded up not
/// down unlike with the standard function (e.g. input -0.5 will be 0 and not -1)
#[inline]
pub fn round_(x: f32) -> f32 {
    (x + 0.5).floor()
}

/// calculate: sqrt(x) (f32)
#[inline]
pub fn squareroot(f: f32) -> f32 {
    f.sqrt()
}

/// calculate: sqrt(x) (f64)
#[inline]
pub fn squareroot64(f: f64) -> f64 {
    f.sqrt()
}

/// calculate: sqrt(x) (s32, casts through f32)
#[inline]
pub fn squareroot_s32(f: i32) -> i32 {
    (f as f32).sqrt() as i32
}

/// calculate: sqrt(x) (s64, casts through f64)
#[inline]
pub fn squareroot_s64(f: i64) -> i64 {
    (f as f64).sqrt() as i64
}

/// calculate: 1 / sqrt(x) (f64)
#[inline]
pub fn reciprocal_squareroot64(x: f64) -> f64 {
    1.0 / x.sqrt()
}

/// calculate: 1 / sqrtf(x) (f32)
#[inline]
pub fn reciprocal_squareroot(f: f32) -> f32 {
    1.0 / f.sqrt()
}

/// calculate: 1 / sqrtf(x) (s32, casts through f32)
#[inline]
pub fn reciprocal_squareroot_s32(x: i32) -> i32 {
    reciprocal_squareroot(x as f32) as i32
}

/// calculate: 1 / x (f32)
#[inline]
pub fn reciprocal(f: f32) -> f32 {
    1.0 / f
}

/// calculate: 1 / x (f64)
#[inline]
pub fn reciprocal64(f: f64) -> f64 {
    1.0 / f
}

#[inline]
pub fn floor32(x: f32) -> i32 {
    x.floor() as i32
}

#[inline]
pub fn ceil32(x: f32) -> i32 {
    x.ceil() as i32
}

/// NOTE: Please check `round_` documentation about some inaccuracies in this
/// compared to the standard library round function.
#[inline]
pub fn round32(x: f32) -> i32 {
    round_(x) as i32
}

#[inline]
pub fn fract(x: f32) -> f32 {
    x - x.floor()
}

/// Remainder of lhs divided by rhs. Equivalent to `rhs - floor(lhs / rhs) * rhs`.
/// return remainder in [0, rhs) if rhs > 0, resp. (rhs, 0] if rhs < 0.
#[inline]
pub fn frem(lhs: f32, rhs: f32) -> f32 {
    let mut res = lhs % rhs;
    if (rhs > 0.0 && res < 0.0) || (rhs < 0.0 && res > 0.0) {
        res += rhs; // signs differ? wrap around once more
    }
    res
}

/// f64 variant of `frem`.
#[inline]
pub fn frem64(lhs: f64, rhs: f64) -> f64 {
    let mut res = lhs % rhs;
    if (rhs > 0.0 && res < 0.0) || (rhs < 0.0 && res > 0.0) {
        res += rhs;
    }
    res
}

// Integer log2 of an integer, returning 0 if denormal (upstream u32_log2).
#[inline]
pub fn u32_log2(mut input: u32) -> i32 {
    let mut ret = 0;
    while input > 1 {
        input >>= 1;
        ret += 1;
    }
    ret
}

#[inline]
pub fn s32_min(a: i32, b: i32) -> i32 {
    min_(a, b)
}
#[inline]
pub fn s32_max(a: i32, b: i32) -> i32 {
    max_(a, b)
}
#[inline]
pub fn s32_clamp(value: i32, low: i32, high: i32) -> i32 {
    clamp(value, low, high)
}

/// `core::abs_`
#[inline]
pub fn abs_<T: Scalar>(a: T) -> T {
    a.abs()
}
