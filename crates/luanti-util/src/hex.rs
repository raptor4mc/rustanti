// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2013 Jonathan Neuschäfer <j.neuschaefer@gmx.net>
//
// Port of util/hex.h.

const HEX_CHARS: &[u8; 16] = b"0123456789abcdef";

#[must_use]
pub fn hex_encode(data: &[u8]) -> String {
    let mut ret = String::with_capacity(data.len() * 2);
    for &c in data {
        ret.push(HEX_CHARS[((c & 0xf0) >> 4) as usize] as char);
        ret.push(HEX_CHARS[(c & 0x0f) as usize] as char);
    }
    ret
}

pub fn hex_digit_decode(hexdigit: char) -> Option<u8> {
    match hexdigit {
        '0'..='9' => Some(hexdigit as u8 - b'0'),
        'A'..='F' => Some(hexdigit as u8 - b'A' + 10),
        'a'..='f' => Some(hexdigit as u8 - b'a' + 10),
        _ => None,
    }
}
