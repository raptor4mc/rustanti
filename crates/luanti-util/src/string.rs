// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2010-2013 celeron55, Perttu Ahola <celeron55@gmail.com>
//
// Port of util/string.h and util/string.cpp.

use crate::hex::{hex_digit_decode, hex_encode};
use crate::numeric::murmur_hash_64_ua;
use crate::vector::V3f;

/// Upstream `wchar_t` on supported platforms; strings are sequences of these.
pub type WString = Vec<u32>;

pub const INVALID_UTF8_STRING_WIDE: &str = "<invalid UTF-8 string>";
pub const INVALID_WIDE_STRING: &str = "<invalid wide string>";

// Checks whether a value is an ASCII printable character
#[inline]
pub fn is_ascii_printable_char(x: i32) -> bool {
    (x as u32) >= 0x20 && (x as u32) <= 0x7e
}

// Checks whether a byte is an inner byte for an utf-8 multibyte sequence
#[inline]
pub fn is_utf8_multb_inner(x: u8) -> bool {
    (0x80..=0xbf).contains(&x)
}

// Checks whether a byte is a start byte for an utf-8 multibyte sequence
#[inline]
pub fn is_utf8_multb_start(x: u8) -> bool {
    (0xc2..=0xf4).contains(&x)
}

// Given a start byte x for an utf-8 multibyte sequence
// it gives the length of the whole sequence in bytes.
#[inline]
pub fn utf8_multb_start_len(x: u8) -> usize {
    if x < 0xe0 {
        2
    } else if x < 0xf0 {
        3
    } else {
        4
    }
}

// Maximum length of an utf-8 multibyte sequence
pub const UTF8_MULTB_MAX: usize = 4;

// Use the noise.rs FlagDesc so all flag tables share one type
pub use crate::noise::FlagDesc;

/// Converts a letter to lowercase, with safe handling of the char type and non-ASCII.
#[inline]
pub fn my_tolower(c: char) -> char {
    // By design this function cannot handle any Unicode
    let b = c as u32;
    if b > 0x7f {
        return c;
    }
    c.to_ascii_lowercase()
}

#[inline]
pub fn my_tolower_u8(c: u8) -> u8 {
    if c > 0x7f {
        return c;
    }
    c.to_ascii_lowercase()
}

#[inline]
pub fn my_tolower_wide(c: u32) -> u32 {
    if c > 0x7f {
        return c;
    }
    (c as u8).to_ascii_lowercase() as u32
}

/// Returns a copy of str with spaces inserted at the right hand side to ensure
/// that the string is len characters in length.
pub fn pad_string_right(s: &str, len: usize) -> String {
    let mut s = s.to_string();
    if len > s.len() {
        s.extend(std::iter::repeat_n(' ', len - s.len()));
    }
    s
}

/// Returns a version of str with the first occurrence of a string contained
/// within ends[] removed from the end of the string.
pub fn remove_string_end(s: &str, ends: &[&str]) -> String {
    for &end in ends {
        if end.is_empty() {
            continue;
        }
        if s.len() >= end.len() && s.ends_with(end) {
            return s[..s.len() - end.len()].to_string();
        }
    }
    String::new()
}

/// Check two strings for equivalence. If case_insensitive is true then the
/// case of the strings is ignored (default is false).
pub fn str_equal(s1: &str, s2: &str, case_insensitive: bool) -> bool {
    if !case_insensitive {
        return s1 == s2;
    }
    s1.chars().zip(s2.chars()).all(|(a, b)| my_tolower(a) == my_tolower(b))
}

pub fn str_equal_wide(s1: &[u32], s2: &[u32], case_insensitive: bool) -> bool {
    if !case_insensitive {
        return s1 == s2;
    }
    s1.len() == s2.len()
        && s1.iter().zip(s2.iter()).all(|(&a, &b)| my_tolower_wide(a) == my_tolower_wide(b))
}

/// Check whether str begins with the string prefix.
pub fn str_starts_with(s: &str, prefix: &str, case_insensitive: bool) -> bool {
    if s.len() < prefix.len() {
        return false;
    }
    if !case_insensitive {
        return s.starts_with(prefix);
    }
    s.chars().zip(prefix.chars()).all(|(a, b)| my_tolower(a) == my_tolower(b))
}

pub fn str_ends_with(s: &str, suffix: &str, case_insensitive: bool) -> bool {
    if s.len() < suffix.len() {
        return false;
    }
    let start = s.len() - suffix.len();
    if !case_insensitive {
        return &s[start..] == suffix;
    }
    s[start..]
        .chars()
        .zip(suffix.chars())
        .all(|(a, b)| my_tolower(a) == my_tolower(b))
}

/// Splits a string into its component parts separated by the character delimiter.
pub fn str_split(s: &str, delimiter: char) -> Vec<String> {
    // std::getline semantics: split on delimiter, keeping empty fields,
    // and no trailing empty field when the string ends with the delimiter.
    let mut parts = Vec::new();
    let mut current = String::new();
    for c in s.chars() {
        if c == delimiter {
            parts.push(std::mem::take(&mut current));
        } else {
            current.push(c);
        }
    }
    parts.push(current);
    parts
}

/// Splits a string into its component parts separated by the character
/// delimiter. escape is interpreted as an escape character, but *not* removed.
pub fn split(s: &str, delim: char, escape: char) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut last_was_escape = false;
    for si in s.chars() {
        if last_was_escape {
            current.push(escape);
            current.push(si);
            last_was_escape = false;
        } else if si == delim {
            tokens.push(std::mem::take(&mut current));
            last_was_escape = false;
        } else if si == escape {
            last_was_escape = true;
        } else {
            current.push(si);
            last_was_escape = false;
        }
    }
    // push last element
    tokens.push(current);
    tokens
}

pub fn split_wide(s: &[u32], delim: u32, escape: u32) -> Vec<WString> {
    let mut tokens: Vec<WString> = Vec::new();
    let mut current: WString = Vec::new();
    let mut last_was_escape = false;
    for &si in s {
        if last_was_escape {
            current.push(escape);
            current.push(si);
            last_was_escape = false;
        } else if si == delim {
            tokens.push(std::mem::take(&mut current));
            last_was_escape = false;
        } else if si == escape {
            last_was_escape = true;
        } else {
            current.push(si);
            last_was_escape = false;
        }
    }
    tokens.push(current);
    tokens
}

/// @return A copy of str converted to all lowercase characters.
pub fn lowercase(s: &str) -> String {
    s.chars().map(my_tolower).collect()
}

#[inline]
pub fn my_isspace(c: char) -> bool {
    c.is_whitespace()
}

/// @return A view of str with leading and trailing whitespace removed.
pub fn trim(s: &str) -> &str {
    s.trim_matches(|c: char| my_isspace(c))
}

/// Returns whether str should be regarded as (bool) true.
pub fn is_yes(s: &str) -> bool {
    let s2 = lowercase(trim(s));
    s2 == "y" || s2 == "yes" || s2 == "true" || c_atoi(&s2) != 0
}

/// C atoi(3) prefix semantics: skip leading whitespace, optional sign,
/// then decimal digits. Returns 0 if no conversion.
pub fn c_atoi(s: &str) -> i32 {
    let t = s.trim_start();
    let b = t.as_bytes();
    let mut i = 0usize;
    let mut neg = false;
    if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
        neg = b[i] == b'-';
        i += 1;
    }
    let start = i;
    let mut acc: i64 = 0;
    while i < b.len() && b[i].is_ascii_digit() {
        acc = acc.wrapping_mul(10).wrapping_add((b[i] - b'0') as i64);
        i += 1;
    }
    if i == start {
        return 0;
    }
    let v = if neg { -acc } else { acc };
    v as i32
}

/// C strtoull prefix semantics: skips whitespace, optional sign (accepted!),
/// then digits in the given base. Returns (value, consumed_all) where
/// consumed_all means the whole input was digits (no trailing garbage).
pub fn c_strtoull_prefix(s: &str, base: u32) -> (u64, bool) {
    let t = s.trim_start();
    let b = t.as_bytes();
    let mut i = 0usize;
    if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
        i += 1;
    }
    let mut eff_base = base;
    if (base == 16 || base == 0) && i + 1 < b.len() && b[i] == b'0' && (b[i + 1] | 0x20) == b'x' {
        i += 2;
        eff_base = 16;
    } else if base == 0 {
        eff_base = 10;
    }
    let start = i;
    let mut acc: u64 = 0;
    let mut overflow = false;
    while i < b.len() {
        let c = b[i];
        let d = match c {
            b'0'..=b'9' => (c - b'0') as u32,
            b'a'..=b'z' => (c - b'a' + 10) as u32,
            b'A'..=b'Z' => (c - b'A' + 10) as u32,
            _ => break,
        };
        if d >= eff_base {
            break;
        }
        let (mul, added) = acc.overflowing_mul(eff_base as u64);
        let (added2, of1) = mul.overflowing_add(d as u64);
        acc = added2;
        overflow |= of1 || added;
        i += 1;
    }
    if i == start {
        return (0, false);
    }
    let value = if overflow { u64::MAX } else { acc };
    // negative sign wraps like strtoull
    let t2 = s.trim_start();
    if t2.starts_with('-') && !overflow {
        value.wrapping_neg()
    } else {
        value
    };
    let t3 = s.trim_start();
    let neg = t3.starts_with('-');
    let value = if neg && !overflow { value.wrapping_neg() } else { value };
    (value, i == b.len())
}

/// Converts the string str to a signed 32-bit integer. The converted value
/// is constrained so that min <= value <= max.
pub fn mystoi_clamped(s: &str, min: i32, max: i32) -> i32 {
    let mut i = c_atoi(s);
    if i < min {
        i = min;
    }
    if i > max {
        i = max;
    }
    i
}

/// Returns a 32-bit value represented by the string str (decimal).
pub fn mystoi(s: &str) -> i32 {
    c_atoi(s)
}

/// C atof(3)/strtod(3) prefix semantics for floats.
/// Returns None if no conversion could be performed.
#[allow(unused_assignments)] // upstream u16 conversion loop assigns before overwrite
pub fn c_strtod_prefix(s: &str) -> Option<f64> {
    let t = s.trim_start();
    let b = t.as_bytes();
    let mut i = 0usize;

    // inf / infinity / nan (case-insensitive); strtod parses the sign first
    let (sign_str, rest) = if let Some(r) = t.strip_prefix('-') {
        (true, r)
    } else if let Some(r) = t.strip_prefix('+') {
        (false, r)
    } else {
        (false, t)
    };
    let lower: String = rest.chars().take(8).map(|c| c.to_ascii_lowercase()).collect();
    for (word, val) in [
        ("infinity", f64::INFINITY),
        ("inf", f64::INFINITY),
        ("nan", f64::NAN),
    ] {
        if lower.starts_with(word) {
            return Some(if sign_str { -val } else { val });
        }
    }

    let mut neg = false;
    if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
        neg = b[i] == b'-';
        i += 1;
    }

    // Hexadecimal floating point
    if i + 1 < b.len() && b[i] == b'0' && (b[i + 1] | 0x20) == b'x' {
        let mut j = i + 2;
        let mut mant: f64 = 0.0;
        let mut digits = 0usize;
        while j < b.len() && b[j].is_ascii_hexdigit() {
            mant = mant * 16.0 + (hex_digit_decode(b[j] as char).unwrap_or(0) as f64);
            digits += 1;
            j += 1;
        }
        let mut frac_scale = 1.0 / 16.0;
        let mut frac_digits = 0usize;
        if j < b.len() && b[j] == b'.' {
            j += 1;
            while j < b.len() && b[j].is_ascii_hexdigit() {
                mant += hex_digit_decode(b[j] as char).unwrap_or(0) as f64 * frac_scale;
                frac_scale /= 16.0;
                frac_digits += 1;
                j += 1;
            }
        }
        if digits == 0 && frac_digits == 0 {
            return None;
        }
        let mut exp: i32 = 0;
        if j < b.len() && (b[j] | 0x20) == b'p' {
            let mut k = j + 1;
            let mut eneg = false;
            if k < b.len() && (b[k] == b'+' || b[k] == b'-') {
                eneg = b[k] == b'-';
                k += 1;
            }
            let estart = k;
            let mut e: i64 = 0;
            while k < b.len() && b[k].is_ascii_digit() {
                e = e * 10 + (b[k] - b'0') as i64;
                k += 1;
            }
            if k != estart {
                exp = (if eneg { -e } else { e }) as i32;
                j = k;
            }
        }
        if digits == 0 && frac_digits == 0 {
            return None;
        }
        let v = mant * 2.0_f64.powi(exp);
        return Some(if neg { -v } else { v });
    }

    let start = i;
    let mut int_digits = 0usize;
    while i < b.len() && b[i].is_ascii_digit() {
        i += 1;
        int_digits += 1;
    }
    let mut frac_digits = 0usize;
    if i < b.len() && b[i] == b'.' {
        let dot = i;
        i += 1;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
            frac_digits += 1;
        }
        if int_digits == 0 && frac_digits == 0 {
            // just "." is not a valid float
            i = dot;
        }
    }
    if int_digits + frac_digits == 0 {
        return None;
    }
    let mant_end = i;
    // exponent
    if i < b.len() && (b[i] | 0x20) == b'e' {
        let mut k = i + 1;
        if k < b.len() && (b[k] == b'+' || b[k] == b'-') {
            k += 1;
        }
        let estart = k;
        while k < b.len() && b[k].is_ascii_digit() {
            k += 1;
        }
        if k != estart {
            i = k;
        }
    }
    let text = &t[..mant_end.max(start)];
    // use Rust's parser for the mantissa portion; exponent handled by strtod
    // semantics through the same scanner: reparse with exponent included.
    // `full`/`text` already include the sign, so do not negate again
    // (the `neg` flag is only needed for the mantissa-free hex path above).
    let full = &t[..i];
    match full.parse::<f64>() {
        Ok(v) => Some(v),
        Err(_) => {
            // Fall back: parse mantissa only
            text.parse::<f64>().ok()
        }
    }
}

/// Returns a float represented by the string str (decimal).
pub fn mystof(s: &str) -> f32 {
    c_strtod_prefix(s).unwrap_or(0.0) as f32
}

/// Returns a 64-bit signed value represented by the string str (decimal).
pub fn stoi64(s: &str) -> i64 {
    // upstream: istringstream >> s64 (prefix parse)
    let t = s.trim_start();
    let b = t.as_bytes();
    let mut i = 0usize;
    let mut neg = false;
    if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
        neg = b[i] == b'-';
        i += 1;
    }
    let start = i;
    let mut acc: i64 = 0;
    while i < b.len() && b[i].is_ascii_digit() {
        acc = acc.wrapping_mul(10).wrapping_add((b[i] - b'0') as i64);
        i += 1;
    }
    if i == start {
        return 0;
    }
    if neg {
        -acc
    } else {
        acc
    }
}

/// Returns a string representing the decimal value of the 32-bit value i.
pub fn itos(i: i32) -> String {
    i.to_string()
}

/// Returns a string representing the decimal value of the 64-bit value i.
pub fn i64tos(i: i64) -> String {
    i.to_string()
}

/// Returns a string representing the exact decimal value of the float value f.
pub fn ftos(f: f32) -> String {
    // std::setprecision(numeric_limits<float>::max_digits10) == 9 significant
    // digits, default (general) float format
    format_g(f as f64, 9)
}

/// @brief Converts double to string. Handles high precision and inf/nan.
pub fn my_double_to_string(number: f64) -> String {
    if number.is_finite() {
        return format_g(number, 17);
    }
    if number < 0.0 {
        return "-inf".to_string();
    }
    if number > 0.0 {
        return "inf".to_string();
    }
    "nan".to_string()
}

/// Equivalent of C's "%.<P>g" formatting.
fn format_g(x: f64, p: usize) -> String {
    if x == 0.0 {
        return if x.is_sign_negative() { "-0".to_string() } else { "0".to_string() };
    }
    // Determine decimal exponent like %g does
    let mag = x.abs();
    let mut exp = if mag >= 1.0 {
        mag.log10().floor() as i32
    } else {
        -(1.0 / mag).log10().floor() as i32 - 1
    };
    // log10 is imprecise; correct the estimate
    loop {
        let p = 10.0_f64.powi(exp);
        if mag / p >= 10.0 {
            exp += 1;
        } else if mag / p < 1.0 {
            exp -= 1;
        } else {
            break;
        }
    }
    let pp = p;
    if exp < -4 || exp >= pp as i32 {
        // %e style with precision pp-1
        let s = format!("{:.*e}", pp - 1, x);
        // Rust format: 1.234e5 → C format: 1.234e+05
        let (mant, e) = s.split_once('e').unwrap_or((s.as_str(), "0"));
        let exp_val: i32 = e.parse().unwrap_or(0);
        // strip trailing zeros in mantissa
        let mant = if mant.contains('.') {
            let t = mant.trim_end_matches('0').trim_end_matches('.');
            t.to_string()
        } else {
            mant.to_string()
        };
        format!("{}e{}{:02}", mant, if exp_val < 0 { "-" } else { "+" }, exp_val.abs())
    } else {
        // %f style with precision pp-1-exp
        let prec = (pp as i32 - 1 - exp).max(0) as usize;
        let s = format!("{:.*}", prec, x);
        if s.contains('.') {
            s.trim_end_matches('0').trim_end_matches('.').to_string()
        } else {
            s
        }
    }
}

/// @brief Converts string to double. Handles high precision and inf/nan.
pub fn my_string_to_double(s: &str) -> Option<f64> {
    if s.is_empty() {
        return None;
    }
    c_strtod_prefix(s).filter(|_| {
        // Require that the conversion consumed the entire string
        let t = s.trim_start();
        // replicate the endptr check: the prefix must cover all of s
        let consumed = consumed_prefix_len(t);
        consumed == t.len()
    })
}

fn consumed_prefix_len(t: &str) -> usize {
    // Determine how much c_strtod_prefix would consume: simplest reliable way
    // is to scan the same grammar again.
    let b = t.as_bytes();
    let mut i = 0usize;
    let mut signed_len = 0usize;
    if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
        i += 1;
        signed_len = 1;
    }
    let rest = &t[i.min(t.len())..];
    let lower: String = rest.chars().take(8).map(|c| c.to_ascii_lowercase()).collect();
    for word in ["infinity", "inf", "nan"] {
        if lower.starts_with(word) {
            return signed_len + word.len();
        }
    }
    if i + 1 < b.len() && b[i] == b'0' && (b[i + 1] | 0x20) == b'x' {
        let mut j = i + 2;
        let mut digits = 0usize;
        while j < b.len() && b[j].is_ascii_hexdigit() {
            j += 1;
            digits += 1;
        }
        let mut frac = 0usize;
        if j < b.len() && b[j] == b'.' {
            j += 1;
            while j < b.len() && b[j].is_ascii_hexdigit() {
                j += 1;
                frac += 1;
            }
        }
        if digits + frac == 0 {
            return 0;
        }
        if j < b.len() && (b[j] | 0x20) == b'p' {
            let mut k = j + 1;
            if k < b.len() && (b[k] == b'+' || b[k] == b'-') {
                k += 1;
            }
            let estart = k;
            while k < b.len() && b[k].is_ascii_digit() {
                k += 1;
            }
            if k != estart {
                j = k;
            }
        }
        return j;
    }
    let start = i;
    let mut int_digits = 0usize;
    while i < b.len() && b[i].is_ascii_digit() {
        i += 1;
        int_digits += 1;
    }
    let mut frac_digits = 0usize;
    if i < b.len() && b[i] == b'.' {
        let dot = i;
        i += 1;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
            frac_digits += 1;
        }
        if int_digits == 0 && frac_digits == 0 {
            i = dot;
        }
    }
    if int_digits + frac_digits == 0 {
        return 0;
    }
    let mant_end = i;
    if i < b.len() && (b[i] | 0x20) == b'e' {
        let mut k = i + 1;
        if k < b.len() && (b[k] == b'+' || b[k] == b'-') {
            k += 1;
        }
        let estart = k;
        while k < b.len() && b[k].is_ascii_digit() {
            k += 1;
        }
        if k != estart {
            i = k;
        }
    }
    let _ = mant_end;
    i.max(start)
}

/// Replace all occurrences of the character from in str with to.
pub fn str_replace_char(s: &mut String, from: char, to: char) {
    if from != to {
        *s = s.replace(from, &to.to_string());
    }
}

/// Replace all occurrences of pattern in str with replacement.
pub fn str_replace(s: &mut String, pattern: &str, replacement: &str) {
    if pattern == replacement {
        return;
    }
    *s = s.replace(pattern, replacement);
}

/// Escapes characters that cannot be used in formspecs
pub fn str_formspec_escape(s: &mut String) {
    str_replace(s, "\\", "\\\\");
    str_replace(s, "]", "\\]");
    str_replace(s, "[", "\\[");
    str_replace(s, ";", "\\;");
    str_replace(s, ",", "\\,");
    str_replace(s, "$", "\\$");
}

/// Escapes characters to nest texture modifiers
pub fn str_texture_modifiers_escape(s: &mut String) {
    str_replace(s, "\\", "\\\\");
    str_replace(s, "^", "\\^");
    str_replace(s, ":", "\\:");
}

/// Check that a string only contains whitelisted characters.
pub fn string_allowed(s: &str, allowed_chars: &str) -> bool {
    s.chars().all(|c| allowed_chars.contains(c))
}

/// Check that a string contains no blacklisted characters.
pub fn string_allowed_blacklist(s: &str, blacklisted_chars: &str) -> bool {
    !s.chars().any(|c| blacklisted_chars.contains(c))
}

/// Create a string based on from where a newline is forcefully inserted
/// every row_len characters.
pub fn wrap_rows(from: &str, row_len: usize, has_color_codes: bool) -> String {
    let mut to = String::with_capacity(from.len());
    let mut last_color_code = String::new();

    let mut character_idx: usize = 0;
    let mut inside_colorize = false;
    for &b in from.as_bytes() {
        let c = b as char;
        if !is_utf8_multb_inner(b) {
            if inside_colorize {
                last_color_code.push(c);
                if c == ')' {
                    inside_colorize = false;
                }
            } else if has_color_codes && c == '\x1b' {
                inside_colorize = true;
                last_color_code = "\x1b".to_string();
            } else {
                // Wrap string after last inner byte of char
                if character_idx > 0 && character_idx.is_multiple_of(row_len) {
                    to.push('\n');
                    to.push_str(&last_color_code);
                }
                character_idx += 1;
            }
        }
        to.push(c);
    }

    to
}

/// @brief Unescapes a string
pub fn unescape_string(s: &str, esc: char) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    let mut pos = 0usize;
    while pos < chars.len() {
        let cpos = chars[pos..].iter().position(|&c| c == esc).map(|i| pos + i);
        match cpos {
            None => {
                out.extend(&chars[pos..]);
                break;
            }
            Some(cpos) => {
                out.extend(&chars[pos..cpos]); // preceding part
                if cpos + 1 != chars.len() {
                    out.push(chars[cpos + 1]); // the char after
                }
                pos = cpos + 2;
            }
        }
    }
    out
}

pub fn unescape_string_wide(s: &[u32], esc: u32) -> WString {
    let mut out: WString = Vec::with_capacity(s.len());
    let mut pos = 0usize;
    while pos < s.len() {
        match s[pos..].iter().position(|&c| c == esc) {
            None => {
                out.extend_from_slice(&s[pos..]);
                break;
            }
            Some(cpos) => {
                let cpos = pos + cpos;
                out.extend_from_slice(&s[pos..cpos]);
                if cpos + 1 != s.len() {
                    out.push(s[cpos + 1]);
                }
                pos = cpos + 2;
            }
        }
    }
    out
}

/// Remove all escape sequences in s.
pub fn unescape_enriched(s: &str) -> String {
    let mut output = String::with_capacity(s.len());
    let bytes = s.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == 0x1b {
            i += 1;
            if i == bytes.len() {
                continue;
            }
            if bytes[i] == b'(' {
                i += 1;
                while i < bytes.len() && bytes[i] != b')' {
                    if bytes[i] == b'\\' {
                        i += 1;
                    }
                    i += 1;
                }
            }
            i += 1;
            continue;
        }
        // push the full UTF-8 character starting at i
        let ch_len = utf8_char_len(bytes[i]);
        output.push_str(std::str::from_utf8(&bytes[i..i + ch_len.min(bytes.len() - i)]).unwrap_or("\u{FFFD}"));
        i += ch_len;
    }
    output
}

fn utf8_char_len(b: u8) -> usize {
    match b {
        0x00..=0x7f => 1,
        0xc0..=0xdf => 2,
        0xe0..=0xef => 3,
        0xf0..=0xf7 => 4,
        _ => 1,
    }
}

pub fn unescape_enriched_wide(s: &[u32]) -> WString {
    let mut output: WString = Vec::with_capacity(s.len());
    let mut i = 0usize;
    while i < s.len() {
        if s[i] == 0x1b {
            i += 1;
            if i == s.len() {
                continue;
            }
            if s[i] == ('(' as u32) {
                i += 1;
                while i < s.len() && s[i] != (')' as u32) {
                    if s[i] == ('\\' as u32) {
                        i += 1;
                    }
                    i += 1;
                }
            }
            i += 1;
            continue;
        }
        output.push(s[i]);
        i += 1;
    }
    output
}

/// Checks that all characters in to_check are decimal digits.
pub fn is_number(to_check: &str) -> bool {
    !to_check.is_empty() && to_check.bytes().all(|c| c.is_ascii_digit())
}

/// Returns a C-string, either "true" or "false", corresponding to val.
pub fn bool_to_cstr(val: bool) -> &'static str {
    if val {
        "true"
    } else {
        "false"
    }
}

/// Converts a duration in seconds to a pretty-printed duration.
pub fn duration_to_string(mut sec: i32) -> String {
    let mut ss = String::new();
    let mut neg = "";
    if sec < 0 {
        sec = -sec;
        neg = "-";
    }
    let total_sec = sec;
    let mut min = sec / 60;
    sec %= 60;
    let mut hour = min / 60;
    min %= 60;
    let day = hour / 24;
    hour %= 24;

    if day > 0 {
        ss.push_str(&format!("{}{}d", neg, day));
        if hour > 0 || min > 0 || sec > 0 {
            ss.push(' ');
        }
    }

    if hour > 0 {
        ss.push_str(&format!("{}{}h", neg, hour));
        if min > 0 || sec > 0 {
            ss.push(' ');
        }
    }

    if min > 0 {
        ss.push_str(&format!("{}{}min", neg, min));
        if sec > 0 {
            ss.push(' ');
        }
    }

    if sec > 0 || total_sec == 0 {
        ss.push_str(&format!("{}{}s", neg, sec));
    }

    ss
}

/// Joins a vector of strings by the string delimiter.
pub fn str_join(list: &[String], delimiter: &str) -> String {
    let mut ret = String::new();
    let mut first = true;
    for part in list {
        if !first {
            ret.push_str(delimiter);
        }
        ret.push_str(part);
        first = false;
    }
    ret
}

/// @brief turn string into a map seed. either directly if it's a number or by hashing it.
pub fn read_seed(s: &str) -> u64 {
    let t = s.trim_start();
    #[allow(clippy::manual_strip)] // byte-exact port of upstream strtoull prefix handling
    if t.starts_with("0x") {
        let (num, all) = c_strtoull_prefix(t, 16);
        if all && !t[2..].is_empty() {
            return num;
        }
    } else {
        let (num, all) = c_strtoull_prefix(t, 10);
        if all && !t.is_empty() {
            return num;
        }
    }
    murmur_hash_64_ua(s.as_bytes(), 0x1337)
}

pub fn mystrlcpy(dst: &mut [u8], src: &[u8]) -> usize {
    let srclen = src.len() + 1;
    let copylen = srclen.min(dst.len());

    if copylen > 0 {
        dst[..copylen - 1].copy_from_slice(&src[..copylen - 1]);
        dst[copylen - 1] = 0;
    }

    srclen
}

// Translated strings: \x1bT / \x1bE marks, \x1bF arguments. Translations are
// not available in this port, so the template is passed through unchanged
// (equivalent to upstream with a null Translations object).

#[allow(clippy::type_complexity)] // the translator callback mirrors upstream ITranslator
type TranslateFn = dyn Fn(&str, &[u32], bool, u64) -> WString;
fn translate_string_inner(s: &[u32], translations: Option<&TranslateFn>,
    textdomain: &WString, i: &mut usize, res: &mut WString, use_plural: bool, number: u64) {
    let mut args: Vec<WString> = Vec::new();
    let mut arg_number: u32 = 1;

    // Re-assemble the template.
    let mut output: WString = Vec::with_capacity(s.len());
    while *i < s.len() {
        // Not an escape sequence: just add the character.
        if s[*i] != 0x1b {
            output.push(s[*i]);
            // The character is a literal '@'; add it twice
            if s[*i] == '@' as u32 {
                output.push('@' as u32);
            }
            *i += 1;
            continue;
        }

        // We have an escape sequence: locate it and its data
        *i += 1;
        let mut start_index = *i;
        let length;
        if *i == s.len() {
            length = 0;
        } else if s[*i] == '(' as u32 {
            *i += 1;
            start_index += 1;
            while *i < s.len() && s[*i] != ')' as u32 {
                if s[*i] == '\\' as u32 {
                    *i += 1;
                }
                *i += 1;
            }
            length = *i - start_index;
            *i += 1;
            if *i > s.len() {
                *i = s.len();
            }
        } else {
            *i += 1;
            length = 1;
        }
        let escape_sequence = &s[start_index..start_index + length];

        // The escape sequence is now reconstructed.
        let parts = split_wide(escape_sequence, '@' as u32, '\\' as u32);
        if parts[0] == b"E".iter().map(|&c| c as u32).collect::<WString>() {
            // "End of translation" escape sequence. We are done.
            break;
        } else if parts[0] == b"F".iter().map(|&c| c as u32).collect::<WString>() {
            // "Start of argument" escape sequence.
            if arg_number >= 10 {
                let mut arg: WString = Vec::new();
                translate_all(s, i, translations, &mut arg);
                args.push(arg);
                continue;
            }
            output.push('@' as u32);
            output.push(arg_number + '0' as u32);
            arg_number += 1;
            let mut arg: WString = Vec::new();
            translate_all(s, i, translations, &mut arg);
            args.push(arg);
        } else {
            // Escape sequence inside the template; ignore (error upstream).
        }
    }

    // Translate the template.
    let toutput: WString = if let Some(t) = translations {
        t(&wide_to_string(textdomain), &output, use_plural, number)
    } else {
        output
    };

    // Put back the arguments in the translated template.
    let mut j = 0usize;
    res.clear();
    while j < toutput.len() {
        // Normal character, add it to output and continue.
        if toutput[j] != '@' as u32 || j == toutput.len() - 1 {
            res.push(toutput[j]);
            j += 1;
            continue;
        }

        j += 1;
        // Literal escape for '@'.
        if toutput[j] == '@' as u32 {
            res.push('@' as u32);
            j += 1;
            continue;
        }

        // Here we have an argument; get its index and add the translated argument.
        let arg_index = toutput[j] as i32 - ('1' as i32);
        j += 1;
        if 0 <= arg_index && (arg_index as usize) < args.len() {
            res.extend_from_slice(&args[arg_index as usize]);
        } else {
            // This is not allowed: ignored (error upstream).
        }
    }
}

fn translate_all(s: &[u32], i: &mut usize,
    translations: Option<&TranslateFn>, res: &mut WString) {
    res.clear();
    while *i < s.len() {
        // Not an escape sequence: just add the character.
        if s[*i] != 0x1b {
            res.push(s[*i]);
            *i += 1;
            continue;
        }

        // We have an escape sequence: locate it and its data
        let escape_start = *i;
        *i += 1;
        let mut start_index = *i;
        let length;
        if *i == s.len() {
            length = 0;
        } else if s[*i] == '(' as u32 {
            *i += 1;
            start_index += 1;
            while *i < s.len() && s[*i] != ')' as u32 {
                if s[*i] == '\\' as u32 {
                    *i += 1;
                }
                *i += 1;
            }
            length = *i - start_index;
            *i += 1;
            if *i > s.len() {
                *i = s.len();
            }
        } else {
            *i += 1;
            length = 1;
        }
        let escape_sequence = &s[start_index..start_index + length];

        let parts = split_wide(escape_sequence, '@' as u32, '\\' as u32);
        if parts[0] == b"E".iter().map(|&c| c as u32).collect::<WString>() {
            // "End of argument" escape sequence. Exit.
            break;
        } else if parts[0] == b"T".iter().map(|&c| c as u32).collect::<WString>() {
            // Beginning of translated string.
            let mut textdomain: WString = Vec::new();
            let mut use_plural = false;
            let mut number: u64 = 0;
            if parts.len() > 1 {
                textdomain = parts[1].clone();
            }
            if parts.len() > 2 && !parts[2].is_empty() {
                const MAX: u64 = 1000000;
                use_plural = true;
                number = 0;
                for &c in &parts[2] {
                    if ('0' as u32) <= c && c <= ('9' as u32) {
                        number = 10 * number + (c - '0' as u32) as u64;
                        if number >= 2 * MAX {
                            number = number % MAX + MAX;
                        }
                    } else {
                        // Invalid number
                        use_plural = false;
                        break;
                    }
                }
            }
            let mut translated: WString = Vec::new();
            translate_string_inner(s, translations, &textdomain, i, &mut translated, use_plural, number);
            res.extend_from_slice(&translated);
        } else {
            // Another escape sequence, such as colors. Preserve it.
            res.extend_from_slice(&s[escape_start..*i]);
        }
    }
}

fn wide_to_string(s: &[u32]) -> String {
    s.iter().filter_map(|&c| char::from_u32(c)).collect()
}

/// Translate string (no translations available; identity through the escape
/// structure, like upstream with a null Translations object).
pub fn translate_string(s: &[u32]) -> WString {
    let mut i = 0usize;
    let mut res: WString = Vec::new();
    translate_all(s, &mut i, None, &mut res);
    res
}

pub fn unescape_translate(s: &[u32]) -> WString {
    unescape_enriched_wide(&translate_string(s))
}

const DISALLOWED_DIR_NAMES: [&str; 30] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6",
    "COM7", "COM8", "COM9", "COM\u{00B2}", "COM\u{00B3}", "COM\u{00B9}",
    "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
    "LPT\u{00B2}", "LPT\u{00B3}", "LPT\u{00B9}", "CONIN$", "CONOUT$",
];

const DISALLOWED_PATH_CHARS: &str = "<>:\"/\\|?*.";

/// Sanitize the name of a new directory.
pub fn sanitize_dir_name(s: &str, optional_prefix: &str) -> String {
    let mut safe_name: Vec<char> = s.chars().collect();

    for disallowed_name in DISALLOWED_DIR_NAMES {
        let dn: Vec<char> = disallowed_name.chars().collect();
        if safe_name.len() == dn.len()
            && safe_name
                .iter()
                .zip(dn.iter())
                .all(|(a, b)| a.to_lowercase().eq(b.to_lowercase()))
        {
            let prefix: Vec<char> = optional_prefix.chars().collect();
            let mut new_name = prefix;
            new_name.extend(safe_name);
            safe_name = new_name;
            break;
        }
    }

    // Replace leading and trailing spaces with underscores.
    let first = safe_name.iter().position(|&c| c != ' ');
    let last = safe_name.iter().rposition(|&c| c != ' ');
    let (start, end) = match (first, last) {
        (Some(a), Some(b)) => (a, b),
        _ => (safe_name.len(), safe_name.len()),
    };
    #[allow(clippy::needless_range_loop)] // mirrors upstream ws_safe_path loop bounds
    for i in 0..start {
        safe_name[i] = '_';
    }
    #[allow(clippy::needless_range_loop)] // mirrors upstream ws_safe_path loop bounds
    for i in end + 1..safe_name.len() {
        safe_name[i] = '_';
    }

    // Replace other disallowed characters with underscores
    for c in safe_name.iter_mut() {
        let is_valid = if *c < ' ' {
            false
        } else if *c < '\u{80}' {
            !DISALLOWED_PATH_CHARS.contains(*c)
        } else {
            true
        };
        if !is_valid {
            *c = '_';
        }
    }

    wide_to_utf8(&safe_name.iter().map(|&c| c as u32).collect::<Vec<u32>>())
}

/// Sanitize an untrusted string (e.g. from the network).
pub fn sanitize_untrusted(s: &str, keep_escapes: bool) -> String {
    // truncate on NULL
    let s0 = match s.find('\0') {
        Some(p) => &s[..p],
        None => s,
    };
    let mut bytes: Vec<u8> = s0.bytes().collect();

    // remove control characters except tab, feed and escape
    bytes.retain(|&c| !(c < 9 || (13..27).contains(&c) || (28..32).contains(&c)));

    if !keep_escapes {
        bytes.retain(|&c| c != 0x1b);
        return String::from_utf8_lossy(&bytes).into_owned();
    }

    // Note: Luanti escapes generally just look like \x1b# or \x1b(###)
    let check = |c: u8| c.is_ascii_alphabetic();
    // remove_indexed equivalent
    let mut keep: Vec<bool> = vec![true; bytes.len()];
    for i in 0..bytes.len() {
        if bytes[i] == 0x1b {
            let valid = if i + 1 >= bytes.len() {
                false
            } else if bytes[i + 1] == b'(' {
                i + 2 < bytes.len() && check(bytes[i + 2])
            } else {
                check(bytes[i + 1])
            };
            if !valid {
                keep[i] = false;
            }
        }
    }
    let mut result: Vec<u8> = Vec::with_capacity(bytes.len());
    for (i, &b) in bytes.iter().enumerate() {
        if keep[i] {
            result.push(b);
        }
    }
    String::from_utf8_lossy(&result).into_owned()
}

/// Parses a string of form `(1, 2, 3)` or `1, 2, 4` to a v3f
pub fn str_to_v3f(s: &str) -> Option<V3f> {
    let s = trim(s);

    if s.is_empty() {
        return None;
    }

    // Strip parentheses if they exist
    let s = if s.starts_with('(') && s.ends_with(')') {
        trim(&s[1..s.len() - 1])
    } else {
        s
    };

    // Upstream uses an istream: skip whitespace, parse float, expect ' ' or ','
    let mut it = s.char_indices().peekable();

    let parse_float = |it: &mut std::iter::Peekable<std::str::CharIndices>| -> Option<f32> {
        while let Some(&(_, c)) = it.peek() {
            if c.is_whitespace() {
                it.next();
            } else {
                break;
            }
        }
        let start = match it.peek() {
            Some(&(i, _)) => i,
            None => return None,
        };
        let mut end = start;
        let mut seen_digit = false;
        let mut seen_dot = false;
        let mut seen_exp = false;
        let mut prev = '\0';
        for (i, c) in it.clone() {
            match c {
                '0'..='9' => {
                    seen_digit = true;
                    end = i + c.len_utf8();
                }
                '+' | '-' => {
                    if prev == 'e' || prev == 'E' || i == start {
                        end = i + c.len_utf8();
                    } else {
                        break;
                    }
                }
                '.' if !seen_dot && !seen_exp => {
                    seen_dot = true;
                    end = i + c.len_utf8();
                }
                'e' | 'E' if seen_digit && !seen_exp => {
                    seen_exp = true;
                    end = i + c.len_utf8();
                }
                _ => break,
            }
            prev = c;
        }
        if !seen_digit {
            return None;
        }
        let text = &s[start..end];
        // advance iterator past the float
        while let Some(&(i, _)) = it.peek() {
            if i < end {
                it.next();
            } else {
                break;
            }
        }
        // strtod-style: "1f" style suffix not allowed; Rust parse is strict
        text.parse::<f32>().ok()
    };

    let x = parse_float(&mut it)?;

    let expect_delimiter = |it: &mut std::iter::Peekable<std::str::CharIndices>| -> bool {
        match it.next() {
            Some((_, c)) => c == ' ' || c == ',',
            None => false,
        }
    };

    if !expect_delimiter(&mut it) {
        return None;
    }

    let y = parse_float(&mut it)?;

    if !expect_delimiter(&mut it) {
        return None;
    }

    let z = parse_float(&mut it)?;

    // require EOF (istream >> consumes trailing whitespace before eof)
    while let Some(&(_, c)) = it.peek() {
        if c.is_whitespace() {
            it.next();
        } else {
            break;
        }
    }
    if it.next().is_some() {
        return None;
    }

    Some(V3f::new(x, y, z))
}

pub fn utf8_to_wide(input: &str) -> WString {
    let mut out = WString::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b < 0x80 {
            out.push(b as u32);
            i += 1;
        } else if is_utf8_multb_start(b) {
            let len = utf8_multb_start_len(b);
            if i + len > bytes.len() {
                return INVALID_UTF8_STRING_WIDE
                    .chars()
                    .map(|c| c as u32)
                    .collect();
            }
            let seq = &bytes[i..i + len];
            for &inner in &seq[1..] {
                if !is_utf8_multb_inner(inner) {
                    return INVALID_UTF8_STRING_WIDE
                        .chars()
                        .map(|c| c as u32)
                        .collect();
                }
            }
            let cp: u32 = match len {
                2 => ((seq[0] & 0x1f) as u32) << 6 | (seq[1] & 0x3f) as u32,
                3 => {
                    ((seq[0] & 0x0f) as u32) << 12
                        | ((seq[1] & 0x3f) as u32) << 6
                        | (seq[2] & 0x3f) as u32
                }
                4 => {
                    ((seq[0] & 0x07) as u32) << 18
                        | ((seq[1] & 0x3f) as u32) << 12
                        | ((seq[2] & 0x3f) as u32) << 6
                        | (seq[3] & 0x3f) as u32
                }
                _ => 0xFFFD,
            };
            out.push(cp);
            i += len;
        } else {
            return INVALID_UTF8_STRING_WIDE
                .chars()
                .map(|c| c as u32)
                .collect();
        }
    }
    out
}

pub fn wide_to_utf8(input: &[u32]) -> String {
    let mut out = String::with_capacity(input.len() * 4);
    for &c in input {
        match char::from_u32(c) {
            Some(ch) => out.push(ch),
            None => return INVALID_WIDE_STRING.to_string(),
        }
    }
    out
}

pub fn wide_add_codepoint(result: &mut WString, codepoint: u32) {
    if (0xD800..=0xDFFF).contains(&codepoint) || codepoint > 0x10FFFF {
        // Invalid codepoint, replace with unicode replacement character
        result.push(0xFFFD);
        return;
    }
    result.push(codepoint);
}

/// Count the number of codepoints truncated from a string cut off at an
/// arbitrary byte position (operates on raw bytes, like upstream).
pub fn utf8_truncate_count(input: &[u8]) -> usize {
    let bytes = input;
    // Iterate from end to find an UTF-8 start byte
    for i in 1..=UTF8_MULTB_MAX {
        if i > bytes.len() {
            break;
        }
        let c = bytes[bytes.len() - i];
        if is_utf8_multb_start(c) {
            // Check if the sequence is complete
            if utf8_multb_start_len(c) != i {
                return i;
            }
            break;
        } else if !is_utf8_multb_inner(c) {
            // Byte is ASCII or something else, bail out
            break;
        }
    }
    0
}

pub fn urlencode(s: &str) -> String {
    // Encodes reserved URI characters by a percent sign followed by two hex
    // digits. See RFC 3986, section 2.3.
    const URL_HEX_CHARS: &[u8; 16] = b"0123456789ABCDEF";
    let mut ret = String::with_capacity(s.len());
    for &c in s.as_bytes() {
        if c.is_ascii_alphanumeric() || c == b'-' || c == b'.' || c == b'_' || c == b'~' {
            ret.push(c as char);
        } else {
            ret.push('%');
            ret.push(URL_HEX_CHARS[((c & 0xf0) >> 4) as usize] as char);
            ret.push(URL_HEX_CHARS[(c & 0x0f) as usize] as char);
        }
    }
    ret
}

pub fn urldecode(s: &str) -> String {
    // Inverse of urlencode
    let mut ret = String::with_capacity(s.len());
    let bytes = s.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(h), Some(l)) = (
                hex_digit_decode(bytes[i + 1] as char),
                hex_digit_decode(bytes[i + 2] as char),
            ) {
                ret.push(((h << 4) | l) as char);
                i += 3;
                continue;
            }
        }
        ret.push(bytes[i] as char);
        i += 1;
    }
    ret
}

pub fn read_flag_string(s: &str, flagdesc: &[FlagDesc], flagmask: Option<&mut u32>) -> u32 {
    let mut result: u32 = 0;
    let mut mask: u32 = 0;

    for flagstr_raw in s.split(',') {
        let mut flagstr = flagstr_raw;
        while flagstr.starts_with(' ') || flagstr.starts_with('\t') {
            flagstr = &flagstr[1..];
        }

        let mut flagset = true;
        let lower2: String = flagstr.chars().take(2).map(|c| c.to_ascii_lowercase()).collect();
        if lower2 == "no" {
            flagset = false;
            flagstr = &flagstr[2..];
        }

        for fd in flagdesc {
            if flagstr.eq_ignore_ascii_case(fd.name) {
                mask |= fd.flag;
                if flagset {
                    result |= fd.flag;
                }
                break;
            }
        }
    }

    if let Some(m) = flagmask {
        *m = mask;
    }

    result
}

pub fn write_flag_string(flags: u32, flagdesc: &[FlagDesc], flagmask: u32) -> String {
    let mut result = String::new();

    for fd in flagdesc {
        if flagmask & fd.flag != 0 {
            if flags & fd.flag == 0 {
                result += "no";
            }
            result += fd.name;
            result += ", ";
        }
    }

    let len = result.len();
    if len >= 2 {
        result.truncate(len - 2);
    }

    result
}

fn parse_hex_color_string(value: &str, default_alpha: u8) -> Option<[u8; 4]> {
    let mut components: [u8; 4] = [0x00, 0x00, 0x00, default_alpha]; // R,G,B,A

    let len = value.len();
    let short_form = if len == 9 || len == 7 {
        // #RRGGBBAA or #RRGGBB
        false
    } else if len == 5 || len == 4 {
        // #RGBA or #RGB
        true
    } else {
        return None;
    };

    let bytes = value.as_bytes();
    let mut pos = 1usize;
    let mut cc = 0usize;
    while pos < len {
        if short_form {
            let d = hex_digit_decode(bytes[pos] as char)?;
            components[cc] = (d & 0xf) << 4 | (d & 0xf);
        } else {
            if pos + 1 >= len {
                return None;
            }
            let d1 = hex_digit_decode(bytes[pos] as char)?;
            let d2 = hex_digit_decode(bytes[pos + 1] as char)?;
            components[cc] = (d1 & 0xf) << 4 | (d2 & 0xf);
            pos += 1; // skip the second digit -- it's already used
        }
        pos += 1;
        cc += 1;
    }

    Some(components)
}

fn parse_named_color_string(value: &str) -> Option<u32> {
    let (color_name, alpha_string) = match value.find('#') {
        Some(alpha_pos) => (value[..alpha_pos].to_string(), value[alpha_pos + 1..].to_string()),
        None => (value.to_string(), String::new()),
    };

    let color_name = lowercase(&color_name);

    let color_temp = get_named_color(&color_name)?;

    let mut color_temp = color_temp;
    // An empty string for alpha is ok. Color strings without an alpha
    // specified are interpreted as fully opaque
    if !alpha_string.is_empty() {
        if alpha_string.len() == 1 {
            let d = hex_digit_decode(alpha_string.chars().next()?)?;
            color_temp |= (((d & 0xf) << 4 | (d & 0xf)) as u32) << 24;
        } else if alpha_string.len() == 2 {
            let mut chars = alpha_string.chars();
            let d1 = hex_digit_decode(chars.next()?)?;
            let d2 = hex_digit_decode(chars.next()?)?;
            color_temp |= (((d1 & 0xf) << 4 | (d2 & 0xf)) as u32) << 24;
        } else {
            return None;
        }
    } else {
        color_temp |= 0xff << 24; // Fully opaque
    }

    Some(color_temp)
}

/// Parses a color string. Returns the ARGB value (SColor).
pub fn parse_color_string(value: &str, default_alpha: u8) -> Option<u32> {
    if value.starts_with('#') {
        let comps = parse_hex_color_string(value, default_alpha)?;
        Some(((comps[3] as u32) << 24) | ((comps[0] as u32) << 16) | ((comps[1] as u32) << 8) | comps[2] as u32)
    } else {
        parse_named_color_string(value)
    }
}

pub fn encode_hex_color_string(color: u32) -> String {
    let mut color_string = "#".to_string();
    color_string += &hex_encode(&[(color >> 16) as u8]);
    color_string += &hex_encode(&[(color >> 8) as u8]);
    color_string += &hex_encode(&[color as u8]);
    color_string += &hex_encode(&[(color >> 24) as u8]);
    color_string
}

include!("named_colors.rs");
