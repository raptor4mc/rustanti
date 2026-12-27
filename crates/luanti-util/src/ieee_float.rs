/*
 * Conversion of f32 to IEEE-754 and vice versa.
 *
 * © Copyright 2018 Pedro Gimeno Fortea.
 *
 * Permission is hereby granted, free of charge, to any person obtaining
 * a copy of this software and associated documentation files (the
 * "Software"), to deal in the Software without restriction, including
 * without limitation the rights to use, copy, modify, merge, publish,
 * distribute, sublicense, and/or sell copies of the Software, and to
 * permit persons to whom the Software is furnished to do so, subject to
 * the following conditions:
 *
 * The above copyright notice and this permission notice shall be included
 * in all copies or substantial portions of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND,
 * EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF
 * MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT.
 * IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY
 * CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT,
 * TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE
 * SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.
 *
 * Port of util/ieee_float.cpp.
 */

// Given an unsigned 32-bit integer representing an IEEE-754 single-precision
// float, return the float.
pub fn u32_to_f32_slow(i: u32) -> f32 {
    let exp = ((i >> 23) & 0xFF) as i32;
    let sign = i & 0x80000000;
    let imant = i & 0x7FFFFF;
    if exp == 0xFF {
        // Inf/NaN
        if imant == 0 {
            return if sign != 0 {
                f32::NEG_INFINITY
            } else {
                f32::INFINITY
            };
        }
        return f32::NAN;
    }

    if exp == 0 {
        // Denormal or zero
        let v = (imant as f32) * 2.0_f32.powi(-149);
        return if sign != 0 { -v } else { v };
    }

    let v = ((imant | 0x800000) as f32) * 2.0_f32.powi(exp - 150);
    if sign != 0 { -v } else { v }
}

// Given a float, return an unsigned 32-bit integer representing the f32
// in IEEE-754 single-precision format.
pub fn f32_to_u32_slow(f: f32) -> u32 {
    let signbit = if f.is_sign_negative() { 0x80000000 } else { 0 };
    if f == 0.0_f32 {
        return signbit;
    }
    if f.is_nan() {
        return signbit | 0x7FC00000;
    }
    if f.is_infinite() {
        return signbit | 0x7F800000;
    }
    // frexp-equivalent: decompose into mantissa in [0.5, 1) and exponent
    let (mant, exp) = frexpf(f);
    let imant = (if signbit != 0 { -16777216.0_f32 } else { 16777216.0_f32 } * mant).floor() as u32;
    let exp = exp + 126;
    if exp <= 0 {
        // Denormal
        return signbit | if exp <= -31 { 0 } else { imant >> (1 - exp) };
    }

    if exp >= 255 {
        // Overflow due to the platform having exponents bigger than IEEE ones.
        // Return signed infinity.
        return signbit | 0x7F800000;
    }

    // Regular number
    signbit | ((exp as u32) << 23) | (imant & 0x7FFFFF)
}

/// C frexpf equivalent: returns (m, e) with f = m * 2^e, m in [0.5, 1) (sign kept).
fn frexpf(f: f32) -> (f32, i32) {
    if f == 0.0 || f.is_nan() || f.is_infinite() {
        return (f, 0);
    }
    let bits = f.to_bits();
    let exp_field = ((bits >> 23) & 0xFF) as i32;
    if exp_field == 0 {
        // subnormal: scale up
        let scaled = f * 2.0_f32.powi(24);
        let (m, e) = frexpf(scaled);
        return (m, e - 24);
    }
    let mant_bits = (bits & !(0xFFu32 << 23)) | (126u32 << 23); // exponent -> 0.5..1
    (f32::from_bits(mant_bits), exp_field - 126)
}

// On IEEE-754 systems (all supported targets) the fast path is used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FloatType {
    System,
    Slow,
    Unknown,
}

// This test needs the following requisites in order to work:
// - The float type must be a 32 bits IEEE-754 single-precision float.
pub fn get_float_serialization_type() -> FloatType {
    const CF: f32 = -22220490.0_f32;
    const CU: u32 = 0xCBA98765;
    if f32::from_bits(CU) == CF {
        // u32_to_f32_slow and f32_to_u32_slow are not needed, use to_bits/from_bits
        FloatType::System
    } else {
        FloatType::Slow
    }
}

pub static G_SERIALIZE_F32_TYPE: std::sync::OnceLock<FloatType> = std::sync::OnceLock::new();

fn f32_type() -> FloatType {
    *G_SERIALIZE_F32_TYPE.get_or_init(get_float_serialization_type)
}

pub fn read_f32_bits(data: &[u8]) -> f32 {
    let u = u32::from_be_bytes([data[0], data[1], data[2], data[3]]);
    match f32_type() {
        FloatType::System => f32::from_bits(u),
        FloatType::Slow => u32_to_f32_slow(u),
        FloatType::Unknown => unreachable!(),
    }
}

pub fn write_f32_bits(f: f32) -> [u8; 4] {
    let u = match f32_type() {
        FloatType::System => f.to_bits(),
        FloatType::Slow => f32_to_u32_slow(f),
        FloatType::Unknown => unreachable!(),
    };
    u.to_be_bytes()
}
