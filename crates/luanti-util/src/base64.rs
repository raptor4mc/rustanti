// base64.cpp and base64.h
//
// Copyright (C) 2004-2008 René Nyffenegger
// Stricter validation added by the Luanti Contributors.
//
// Port of util/base64.cpp (see upstream file for the original license terms).

const BASE64_CHARS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
const BASE64_CHARS_PADDING_1: &str = "AEIMQUYcgkosw048";
const BASE64_CHARS_PADDING_2: &str = "AQgw";

#[inline]
fn is_base64(c: u8) -> bool {
    c.is_ascii_digit()
        || c.is_ascii_uppercase()
        || c.is_ascii_lowercase()
        || c == b'+'
        || c == b'/'
}

/// Upstream quirk: for the empty string this still indexes s[i - 1] with i == 0
/// in some paths; the port returns true for "" like upstream does.
pub fn base64_is_valid(s: &str) -> bool {
    let bytes = s.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if !is_base64(bytes[i]) {
            break;
        }
        i += 1;
    }
    let padding = 3usize.wrapping_sub((i + 3) % 4);
    // Note: for i == 0 (first char not base64 or empty string) upstream reads
    // s[i - 1]; for an empty string padding is 3 and validation fails before
    // that index would be read, so the port is safe and equivalent.
    if padding == 1 {
        if i == 0 || !BASE64_CHARS_PADDING_1.contains(bytes[i - 1] as char) {
            return false;
        }
    } else if padding == 2 {
        if i == 0 || !BASE64_CHARS_PADDING_2.contains(bytes[i - 1] as char) {
            return false;
        }
    } else if padding == 3 {
        return false;
    }
    let actual_padding = bytes.len() - i;
    // omission of padding characters is allowed
    if actual_padding == 0 {
        return true;
    }

    // remaining characters (max. 2) may only be padding
    while i < bytes.len() {
        if bytes[i] != b'=' {
            return false;
        }
        i += 1;
    }
    // number of padding characters needs to match
    padding == actual_padding
}

pub fn base64_encode(s: &[u8]) -> String {
    let mut ret = String::with_capacity(s.len() + s.len() / 3);

    let mut i = 0usize;
    let mut char_array_3 = [0u8; 3];
    let mut char_array_4 = [0u8; 4];

    for &b in s {
        char_array_3[i] = b;
        i += 1;
        if i == 3 {
            char_array_4[0] = (char_array_3[0] & 0xfc) >> 2;
            char_array_4[1] = ((char_array_3[0] & 0x03) << 4) + ((char_array_3[1] & 0xf0) >> 4);
            char_array_4[2] = ((char_array_3[1] & 0x0f) << 2) + ((char_array_3[2] & 0xc0) >> 6);
            char_array_4[3] = char_array_3[2] & 0x3f;

            for c in char_array_4 {
                ret.push(BASE64_CHARS[c as usize] as char);
            }
            i = 0;
        }
    }

    if i > 0 {
        #[allow(clippy::needless_range_loop)] // byte-exact port of upstream base64.cpp
        for j in i..3 {
            char_array_3[j] = 0;
        }

        char_array_4[0] = (char_array_3[0] & 0xfc) >> 2;
        char_array_4[1] = ((char_array_3[0] & 0x03) << 4) + ((char_array_3[1] & 0xf0) >> 4);
        char_array_4[2] = ((char_array_3[1] & 0x0f) << 2) + ((char_array_3[2] & 0xc0) >> 6);
        char_array_4[3] = char_array_3[2] & 0x3f;

        for j in 0..i + 1 {
            ret.push(BASE64_CHARS[char_array_4[j] as usize] as char);
        }
        // Don't pad it with =
    }

    ret
}

pub fn base64_decode(encoded_string: &str) -> Vec<u8> {
    let bytes = encoded_string.as_bytes();
    let mut ret: Vec<u8> = Vec::with_capacity(bytes.len() / 4 * 3);
    let mut char_array_4 = [0u8; 4];
    let mut char_array_3 = [0u8; 3];
    let mut i = 0usize;
    let mut in_ = 0usize;

    while in_ < bytes.len() && bytes[in_] != b'=' && is_base64(bytes[in_]) {
        char_array_4[i] = bytes[in_];
        i += 1;
        in_ += 1;
        if i == 4 {
            for c in char_array_4.iter_mut() {
                *c = BASE64_CHARS.iter().position(|&x| x == *c).unwrap_or(0) as u8;
            }

            char_array_3[0] = (char_array_4[0] << 2) + ((char_array_4[1] & 0x30) >> 4);
            char_array_3[1] = ((char_array_4[1] & 0xf) << 4) + ((char_array_4[2] & 0x3c) >> 2);
            char_array_3[2] = ((char_array_4[2] & 0x3) << 6) + char_array_4[3];

            ret.extend_from_slice(&char_array_3);
            i = 0;
        }
    }

    if i > 0 {
        #[allow(clippy::needless_range_loop)] // byte-exact port of upstream base64.cpp
        for j in i..4 {
            char_array_4[j] = 0;
        }

        for c in char_array_4.iter_mut() {
            *c = BASE64_CHARS.iter().position(|&x| x == *c).unwrap_or(0) as u8;
        }

        char_array_3[0] = (char_array_4[0] << 2) + ((char_array_4[1] & 0x30) >> 4);
        char_array_3[1] = ((char_array_4[1] & 0xf) << 4) + ((char_array_4[2] & 0x3c) >> 2);
        char_array_3[2] = ((char_array_4[2] & 0x3) << 6) + char_array_4[3];

        #[allow(clippy::needless_range_loop)] // byte-exact port of upstream base64.cpp
        for j in 0..i.saturating_sub(1) {
            ret.push(char_array_3[j]);
        }
    }

    ret
}
