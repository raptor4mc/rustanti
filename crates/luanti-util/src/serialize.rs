// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2010-2013 celeron55, Perttu Ahola <celeron55@gmail.com>
//
// Port of util/serialize.h (big-endian serialization helpers).

use crate::ieee_float::{read_f32_bits, write_f32_bits};
use crate::vector::{V2f, V2s16, V2s32, V3f, V3s16, V3s32};

pub const FIXEDPOINT_FACTOR: f32 = 1000.0_f32;

// 0x7FFFFFFF / 1000.0f is not serializable.
pub const F1000_MIN: f32 = (i32::MIN as f32 / FIXEDPOINT_FACTOR) as i32 as f32;
pub const F1000_MAX: f32 = (i32::MAX as f32 / FIXEDPOINT_FACTOR) as i32 as f32;

pub const STRING_MAX_LEN: u32 = 0xFFFF;
pub const WIDE_STRING_MAX_LEN: u32 = 0xFFFF;
// 64 MB ought to be enough for anybody - Billy G.
pub const LONG_STRING_MAX_LEN: u32 = 64 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub struct SerializationError(pub String);

impl std::fmt::Display for SerializationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "SerializationError: {}", self.0)
    }
}

impl std::error::Error for SerializationError {}

pub fn read_u8(data: &[u8]) -> u8 {
    data[0]
}

pub fn read_s8(data: &[u8]) -> i8 {
    read_u8(data) as i8
}

pub fn read_u16(data: &[u8]) -> u16 {
    ((data[0] as u16) << 8) | (data[1] as u16)
}

pub fn read_u32(data: &[u8]) -> u32 {
    ((data[0] as u32) << 24)
        | ((data[1] as u32) << 16)
        | ((data[2] as u32) << 8)
        | (data[3] as u32)
}

pub fn read_u64(data: &[u8]) -> u64 {
    ((data[0] as u64) << 56)
        | ((data[1] as u64) << 48)
        | ((data[2] as u64) << 40)
        | ((data[3] as u64) << 32)
        | ((data[4] as u64) << 24)
        | ((data[5] as u64) << 16)
        | ((data[6] as u64) << 8)
        | (data[7] as u64)
}

pub fn read_s16(data: &[u8]) -> i16 {
    read_u16(data) as i16
}

pub fn read_s32(data: &[u8]) -> i32 {
    read_u32(data) as i32
}

pub fn read_s64(data: &[u8]) -> i64 {
    read_u64(data) as i64
}

pub fn read_f1000(data: &[u8]) -> f32 {
    read_s32(data) as f32 / FIXEDPOINT_FACTOR
}

pub fn read_f32(data: &[u8]) -> f32 {
    read_f32_bits(data)
}

pub fn read_argb8(data: &[u8]) -> u32 {
    read_u32(data)
}

pub fn read_v2s16(data: &[u8]) -> V2s16 {
    V2s16::new(read_s16(&data[0..]), read_s16(&data[2..]))
}

pub fn read_v3s16(data: &[u8]) -> V3s16 {
    V3s16::new(read_s16(&data[0..]), read_s16(&data[2..]), read_s16(&data[4..]))
}

pub fn read_v2s32(data: &[u8]) -> V2s32 {
    V2s32::new(read_s32(&data[0..]), read_s32(&data[4..]))
}

pub fn read_v3s32(data: &[u8]) -> V3s32 {
    V3s32::new(read_s32(&data[0..]), read_s32(&data[4..]), read_s32(&data[8..]))
}

pub fn read_v3f1000(data: &[u8]) -> V3f {
    V3f::new(read_f1000(&data[0..]), read_f1000(&data[4..]), read_f1000(&data[8..]))
}

pub fn read_v2f32(data: &[u8]) -> V2f {
    V2f::new(read_f32(&data[0..]), read_f32(&data[4..]))
}

pub fn read_v3f32(data: &[u8]) -> V3f {
    V3f::new(read_f32(&data[0..]), read_f32(&data[4..]), read_f32(&data[8..]))
}

pub fn write_u8(data: &mut [u8], i: u8) {
    data[0] = i;
}

pub fn write_s8(data: &mut [u8], i: i8) {
    write_u8(data, i as u8);
}

pub fn write_u16(data: &mut [u8], i: u16) {
    data[0] = (i >> 8) as u8;
    data[1] = i as u8;
}

pub fn write_u32(data: &mut [u8], i: u32) {
    data[0] = (i >> 24) as u8;
    data[1] = (i >> 16) as u8;
    data[2] = (i >> 8) as u8;
    data[3] = i as u8;
}

pub fn write_u64(data: &mut [u8], i: u64) {
    data[0] = (i >> 56) as u8;
    data[1] = (i >> 48) as u8;
    data[2] = (i >> 40) as u8;
    data[3] = (i >> 32) as u8;
    data[4] = (i >> 24) as u8;
    data[5] = (i >> 16) as u8;
    data[6] = (i >> 8) as u8;
    data[7] = i as u8;
}

pub fn write_s16(data: &mut [u8], i: i16) {
    write_u16(data, i as u16);
}

pub fn write_s32(data: &mut [u8], i: i32) {
    write_u32(data, i as u32);
}

pub fn write_s64(data: &mut [u8], i: i64) {
    write_u64(data, i as u64);
}

pub fn write_f1000(data: &mut [u8], i: f32) {
    debug_assert!((F1000_MIN..=F1000_MAX).contains(&i));
    write_s32(data, (i * FIXEDPOINT_FACTOR) as i32);
}

pub fn write_f32(data: &mut [u8], i: f32) {
    let bytes = write_f32_bits(i);
    data[0..4].copy_from_slice(&bytes);
}

pub fn write_argb8(data: &mut [u8], p: u32) {
    write_u32(data, p);
}

pub fn write_v2s16(data: &mut [u8], p: V2s16) {
    write_s16(&mut data[0..], p.x);
    write_s16(&mut data[2..], p.y);
}

pub fn write_v3s16(data: &mut [u8], p: V3s16) {
    write_s16(&mut data[0..], p.x);
    write_s16(&mut data[2..], p.y);
    write_s16(&mut data[4..], p.z);
}

pub fn write_v2s32(data: &mut [u8], p: V2s32) {
    write_s32(&mut data[0..], p.x);
    write_s32(&mut data[4..], p.y);
}

pub fn write_v3s32(data: &mut [u8], p: V3s32) {
    write_s32(&mut data[0..], p.x);
    write_s32(&mut data[4..], p.y);
    write_s32(&mut data[8..], p.z);
}

pub fn write_v3f1000(data: &mut [u8], p: V3f) {
    write_f1000(&mut data[0..], p.x);
    write_f1000(&mut data[4..], p.y);
    write_f1000(&mut data[8..], p.z);
}

pub fn write_v2f32(data: &mut [u8], p: V2f) {
    write_f32(&mut data[0..], p.x);
    write_f32(&mut data[4..], p.y);
}

pub fn write_v3f32(data: &mut [u8], p: V3f) {
    write_f32(&mut data[0..], p.x);
    write_f32(&mut data[4..], p.y);
    write_f32(&mut data[8..], p.z);
}

pub fn clamp_to_f1000(v: f32) -> f32 {
    v.clamp(F1000_MIN, F1000_MAX)
}

pub fn clamp_to_f1000_v3f(v: V3f) -> V3f {
    V3f::new(clamp_to_f1000(v.x), clamp_to_f1000(v.y), clamp_to_f1000(v.z))
}

/// More serialization stuff
///
/// Creates a string with the length as the first two bytes
pub fn serialize_string16(plain: &[u8]) -> Result<Vec<u8>, SerializationError> {
    let len = plain.len();
    if len > STRING_MAX_LEN as usize {
        return Err(SerializationError("String too long".to_string()));
    }
    let mut out = Vec::with_capacity(2 + len);
    out.push((len >> 8) as u8);
    out.push((len & 0xFF) as u8);
    out.extend_from_slice(plain);
    Ok(out)
}

/// Reads a string with the length as the first two bytes
pub fn deserialize_string16(data: &[u8]) -> Result<&[u8], SerializationError> {
    if data.len() < 2 {
        return Err(SerializationError("Can't read String16: EOF".to_string()));
    }
    let len = read_u16(data) as usize;
    if data.len() < 2 + len {
        return Err(SerializationError("Can't read String16: not enough data".to_string()));
    }
    Ok(&data[2..2 + len])
}

/// Creates a string with the length as the first four bytes
pub fn serialize_string32(plain: &[u8]) -> Result<Vec<u8>, SerializationError> {
    let len = plain.len();
    if len > LONG_STRING_MAX_LEN as usize {
        return Err(SerializationError("String too long".to_string()));
    }
    let mut out = Vec::with_capacity(4 + len);
    let b = (len as u32).to_be_bytes();
    out.extend_from_slice(&b);
    out.extend_from_slice(plain);
    Ok(out)
}

/// Reads a string with the length as the first four bytes
pub fn deserialize_string32(data: &[u8]) -> Result<&[u8], SerializationError> {
    if data.len() < 4 {
        return Err(SerializationError("Can't read String32: EOF".to_string()));
    }
    let len = read_u32(data) as usize;
    if data.len() < 4 + len {
        return Err(SerializationError("Can't read String32: not enough data".to_string()));
    }
    Ok(&data[4..4 + len])
}
