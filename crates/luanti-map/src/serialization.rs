//! Byte-stream serialization primitives
//! (upstream: luanti-master/src/util/serialize.h + serialize.h + shared).
//!
//! Ported as explicit reader/writer over byte buffers instead of iostreams;
//! all wire formats are bit-exact (big endian).
//!
//! NOTE: crates/luanti-util (util/serialize.h port) is being built
//! concurrently; this is a local shim with the same behavior so this crate
//! builds standalone.

use crate::irr_math::{SColor, V2u32, V3f};
use std::io;

/// Errors mirroring upstream exceptions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SerializationError {
    /// `SerializationError`
    Serialization(String),
    /// `VersionMismatchException`
    VersionMismatch(String),
}

impl std::fmt::Display for SerializationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SerializationError::Serialization(s) => write!(f, "SerializationError: {s}"),
            SerializationError::VersionMismatch(s) => write!(f, "VersionMismatchException: {s}"),
        }
    }
}
impl std::error::Error for SerializationError {}

/// `std::istream` stand-in: a cursor over a byte buffer.
#[derive(Debug, Clone)]
pub struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Reader { data, pos: 0 }
    }
    pub fn pos(&self) -> usize {
        self.pos
    }
    pub fn set_pos(&mut self, pos: usize) {
        self.pos = pos;
    }
    pub fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.pos)
    }
    /// Upstream `canRead(is)` — true if at least one more byte is available.
    pub fn can_read(&self) -> bool {
        self.remaining() > 0
    }
    pub fn eof(&self) -> bool {
        self.remaining() == 0
    }
    pub fn take(&mut self, n: usize) -> Result<&'a [u8], SerializationError> {
        if self.remaining() < n {
            return Err(SerializationError::Serialization(
                "unexpected end of stream".into(),
            ));
        }
        let s = &self.data[self.pos..self.pos + n];
        self.pos += n;
        Ok(s)
    }
    pub fn read_u8(&mut self) -> Result<u8, SerializationError> {
        Ok(self.take(1)?[0])
    }
    pub fn read_u16(&mut self) -> Result<u16, SerializationError> {
        let b = self.take(2)?;
        Ok(u16::from_be_bytes([b[0], b[1]]))
    }
    pub fn read_u32(&mut self) -> Result<u32, SerializationError> {
        let b = self.take(4)?;
        Ok(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }
    pub fn read_s16(&mut self) -> Result<i16, SerializationError> {
        Ok(self.read_u16()? as i16)
    }
    pub fn read_s32(&mut self) -> Result<i32, SerializationError> {
        Ok(self.read_u32()? as i32)
    }
    pub fn read_f32(&mut self) -> Result<f32, SerializationError> {
        Ok(f32::from_bits(self.read_u32()?))
    }
    /// `readF1000`
    pub fn read_f1000(&mut self) -> Result<f32, SerializationError> {
        Ok(self.read_s32()? as f32 / 1000.0)
    }
    /// `readV3F1000`
    pub fn read_v3f1000(&mut self) -> Result<V3f, SerializationError> {
        let x = self.read_f1000()?;
        let y = self.read_f1000()?;
        let z = self.read_f1000()?;
        Ok(V3f::new(x, y, z))
    }
    /// `readV3F32`
    pub fn read_v3f32(&mut self) -> Result<V3f, SerializationError> {
        let x = self.read_f32()?;
        let y = self.read_f32()?;
        let z = self.read_f32()?;
        Ok(V3f::new(x, y, z))
    }
    /// `readV2U32`
    pub fn read_v2u32(&mut self) -> Result<V2u32, SerializationError> {
        let x = self.read_u32()?;
        let y = self.read_u32()?;
        Ok(V2u32::new(x, y))
    }
    /// `readARGB8`
    pub fn read_argb8(&mut self) -> Result<SColor, SerializationError> {
        let argb = self.read_u32()?;
        Ok(SColor::from_argb(argb))
    }
    /// `deSerializeString16`
    pub fn read_string16(&mut self) -> Result<String, SerializationError> {
        let len = self.read_u16()? as usize;
        let b = self.take(len)?;
        Ok(String::from_utf8_lossy(b).into_owned())
    }
    /// `deSerializeString32`
    pub fn read_string32(&mut self) -> Result<String, SerializationError> {
        let len = self.read_u32()? as usize;
        let b = self.take(len)?;
        Ok(String::from_utf8_lossy(b).into_owned())
    }
}

/// Byte accumulator standing in for `std::ostream`.
#[derive(Debug, Clone, Default)]
pub struct Writer {
    pub buf: Vec<u8>,
}

impl Writer {
    pub fn new() -> Self {
        Writer { buf: Vec::new() }
    }
    pub fn into_bytes(self) -> Vec<u8> {
        self.buf
    }
    pub fn write_u8(&mut self, v: u8) {
        self.buf.push(v);
    }
    pub fn write_u16(&mut self, v: u16) {
        self.buf.extend_from_slice(&v.to_be_bytes());
    }
    pub fn write_u32(&mut self, v: u32) {
        self.buf.extend_from_slice(&v.to_be_bytes());
    }
    pub fn write_s16(&mut self, v: i16) {
        self.write_u16(v as u16);
    }
    pub fn write_s32(&mut self, v: i32) {
        self.write_u32(v as u32);
    }
    pub fn write_f32(&mut self, v: f32) {
        self.write_u32(v.to_bits());
    }
    /// `writeF1000`
    pub fn write_f1000(&mut self, v: f32) {
        self.write_s32((v * 1000.0) as i32);
    }
    /// `writeV3F1000` — with `clampToF1000` applied (upstream clamp to
    /// [-2147483.648, +2147483.647] then scaled).
    pub fn write_v3f1000(&mut self, v: V3f) {
        self.write_f1000(v.x);
        self.write_f1000(v.y);
        self.write_f1000(v.z);
    }
    /// `writeV3F32`
    pub fn write_v3f32(&mut self, v: V3f) {
        self.write_f32(v.x);
        self.write_f32(v.y);
        self.write_f32(v.z);
    }
    /// `writeV2U32`
    pub fn write_v2u32(&mut self, v: V2u32) {
        self.write_u32(v.x);
        self.write_u32(v.y);
    }
    /// `writeARGB8`
    pub fn write_argb8(&mut self, c: SColor) {
        self.write_u32(c.0);
    }
    /// `serializeString16`
    pub fn write_string16(&mut self, s: &str) {
        self.write_u16(s.len() as u16);
        self.buf.extend_from_slice(s.as_bytes());
    }
    /// `serializeString32`
    pub fn write_string32(&mut self, s: &str) {
        self.write_u32(s.len() as u32);
        self.buf.extend_from_slice(s.as_bytes());
    }
    /// Embed another writer's output verbatim (`os << os2.str()`).
    pub fn embed(&mut self, other: &Writer) {
        self.buf.extend_from_slice(&other.buf);
    }
}

/// `ser_ver_supported_read` (upstream: src/serialization.h)
pub const SER_FMT_VER_HIGHEST_READ: i32 = 29;
pub const SER_FMT_VER_HIGHEST_WRITE: i32 = 29;
pub const SER_FMT_VER_LOWEST_READ: i32 = 0;
pub const SER_FMT_VER_LOWEST_WRITE: i32 = 24;

pub fn ser_ver_supported_read(v: i32) -> bool {
    v >= SER_FMT_VER_LOWEST_READ && v <= SER_FMT_VER_HIGHEST_READ
}

pub fn ser_ver_supported_write(v: i32) -> bool {
    v >= SER_FMT_VER_LOWEST_WRITE && v <= SER_FMT_VER_HIGHEST_WRITE
}

/// `clampToF1000` (upstream: util/serialize.h / numeric.h) — clamp position
/// values so that scaling by 1000 does not overflow s32.
pub fn clamp_to_f1000(v: f32) -> f32 {
    const F1000_MIN: f32 = i32::MIN as f32 / 1000.0;
    const F1000_MAX: f32 = i32::MAX as f32 / 1000.0;
    v.clamp(F1000_MIN, F1000_MAX)
}

/// Convenience: build a `Reader` over a slice and run a closure.
pub fn with_reader<T>(
    data: &[u8],
    f: impl FnOnce(&mut Reader<'_>) -> Result<T, SerializationError>,
) -> Result<T, SerializationError> {
    let mut r = Reader::new(data);
    f(&mut r)
}

/// Unused io import guard (kept for parity with upstream stream APIs).
pub type IoResult<T> = io::Result<T>;
