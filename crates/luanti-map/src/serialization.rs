//! Byte-stream serialization primitives
//! (upstream: luanti-master/src/util/serialize.h + serialize.h + shared).
//!
//! Ported as explicit reader/writer over byte buffers instead of iostreams;
//! all wire formats are bit-exact (big endian).
//!
//! All big-endian primitive encoding/decoding is delegated to
//! crates/luanti-util (`util/serialize.h` port) via `luanti_util::serialize`;
//! this module only provides the crate's cursor/stream stand-ins
//! (`Reader`/`Writer`) and the upstream exception mapping.

use crate::irr_math::{V2u32, V3f};
use luanti_irr::SColor;
use luanti_util::serialize as be;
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
        Ok(be::read_u8(self.take(1)?))
    }
    pub fn read_u16(&mut self) -> Result<u16, SerializationError> {
        Ok(be::read_u16(self.take(2)?))
    }
    pub fn read_u32(&mut self) -> Result<u32, SerializationError> {
        Ok(be::read_u32(self.take(4)?))
    }
    pub fn read_s16(&mut self) -> Result<i16, SerializationError> {
        Ok(be::read_s16(self.take(2)?))
    }
    pub fn read_s32(&mut self) -> Result<i32, SerializationError> {
        Ok(be::read_s32(self.take(4)?))
    }
    /// `readS8`
    pub fn read_s8(&mut self) -> Result<i8, SerializationError> {
        Ok(be::read_u8(self.take(1)?) as i8)
    }
    /// `readV2S16`
    pub fn read_v2s16(&mut self) -> Result<crate::irr_math::V2<i16>, SerializationError> {
        let x = self.read_s16()?;
        let y = self.read_s16()?;
        Ok(crate::irr_math::V2::new(x, y))
    }
    pub fn read_f32(&mut self) -> Result<f32, SerializationError> {
        Ok(be::read_f32(self.take(4)?))
    }
    /// `readF1000`
    pub fn read_f1000(&mut self) -> Result<f32, SerializationError> {
        Ok(be::read_f1000(self.take(4)?))
    }
    /// `readV3F1000`
    pub fn read_v3f1000(&mut self) -> Result<V3f, SerializationError> {
        let v = be::read_v3f1000(self.take(12)?);
        Ok(V3f::new(v.x, v.y, v.z))
    }
    /// `readV3F32`
    pub fn read_v3f32(&mut self) -> Result<V3f, SerializationError> {
        let v = be::read_v3f32(self.take(12)?);
        Ok(V3f::new(v.x, v.y, v.z))
    }
    /// `readV2U32`
    pub fn read_v2u32(&mut self) -> Result<V2u32, SerializationError> {
        let b = self.take(8)?;
        Ok(V2u32::new(be::read_u32(&b[..4]), be::read_u32(&b[4..])))
    }
    /// `readARGB8`
    pub fn read_argb8(&mut self) -> Result<SColor, SerializationError> {
        Ok(SColor::from_u32(be::read_argb8(self.take(4)?)))
    }
    /// `deSerializeString16`
    pub fn read_string16(&mut self) -> Result<String, SerializationError> {
        let len = be::read_u16(self.take(2)?) as usize;
        let b = self.take(len)?;
        Ok(String::from_utf8_lossy(b).into_owned())
    }
    /// `deSerializeString32`
    pub fn read_string32(&mut self) -> Result<String, SerializationError> {
        let len = be::read_u32(self.take(4)?) as usize;
        let b = self.take(len)?;
        Ok(String::from_utf8_lossy(b).into_owned())
    }
    /// `deSerializeString16` over raw bytes (binary payloads).
    pub fn read_string16_bytes(&mut self) -> Result<Vec<u8>, SerializationError> {
        let len = be::read_u16(self.take(2)?) as usize;
        Ok(self.take(len)?.to_vec())
    }
    /// `deSerializeString32` over raw bytes (binary payloads).
    pub fn read_string32_bytes(&mut self) -> Result<Vec<u8>, SerializationError> {
        let len = be::read_u32(self.take(4)?) as usize;
        Ok(self.take(len)?.to_vec())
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
        let mut b = [0u8; 2];
        be::write_u16(&mut b, v);
        self.buf.extend_from_slice(&b);
    }
    pub fn write_u32(&mut self, v: u32) {
        let mut b = [0u8; 4];
        be::write_u32(&mut b, v);
        self.buf.extend_from_slice(&b);
    }
    pub fn write_s16(&mut self, v: i16) {
        let mut b = [0u8; 2];
        be::write_s16(&mut b, v);
        self.buf.extend_from_slice(&b);
    }
    /// `writeS8`
    pub fn write_s8(&mut self, v: i8) {
        self.buf.push(v as u8);
    }
    /// `writeV2S16`
    pub fn write_v2s16(&mut self, v: crate::irr_math::V2<i16>) {
        self.write_s16(v.x);
        self.write_s16(v.y);
    }
    pub fn write_s32(&mut self, v: i32) {
        let mut b = [0u8; 4];
        be::write_s32(&mut b, v);
        self.buf.extend_from_slice(&b);
    }
    pub fn write_f32(&mut self, v: f32) {
        let mut b = [0u8; 4];
        be::write_f32(&mut b, v);
        self.buf.extend_from_slice(&b);
    }
    /// `writeF1000`
    pub fn write_f1000(&mut self, v: f32) {
        let mut b = [0u8; 4];
        be::write_f1000(&mut b, v);
        self.buf.extend_from_slice(&b);
    }
    /// `writeV3F1000` — with `clampToF1000` applied (upstream clamp to
    /// [-2147483.648, +2147483.647] then scaled).
    pub fn write_v3f1000(&mut self, v: V3f) {
        for c in [v.x, v.y, v.z] {
            self.write_f1000(c);
        }
    }
    /// `writeV3F32`
    pub fn write_v3f32(&mut self, v: V3f) {
        for c in [v.x, v.y, v.z] {
            self.write_f32(c);
        }
    }
    /// `writeV2U32`
    pub fn write_v2u32(&mut self, v: V2u32) {
        self.write_u32(v.x);
        self.write_u32(v.y);
    }
    /// `writeARGB8`
    pub fn write_argb8(&mut self, c: SColor) {
        self.write_u32(c.color);
    }
    /// `serializeString16`
    pub fn write_string16(&mut self, s: &str) {
        self.write_u16(s.len() as u16);
        self.buf.extend_from_slice(s.as_bytes());
    }
    /// `serializeString16` over raw bytes (binary payloads).
    pub fn write_string16_bytes(&mut self, b: &[u8]) {
        self.write_u16(b.len() as u16);
        self.buf.extend_from_slice(b);
    }
    /// `serializeString32`
    pub fn write_string32(&mut self, s: &str) {
        self.write_u32(s.len() as u32);
        self.buf.extend_from_slice(s.as_bytes());
    }
    /// `serializeString32` over raw bytes (binary payloads).
    pub fn write_string32_bytes(&mut self, b: &[u8]) {
        self.write_u32(b.len() as u32);
        self.buf.extend_from_slice(b);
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
    (SER_FMT_VER_LOWEST_READ..=SER_FMT_VER_HIGHEST_READ).contains(&v)
}

pub fn ser_ver_supported_write(v: i32) -> bool {
    (SER_FMT_VER_LOWEST_WRITE..=SER_FMT_VER_HIGHEST_WRITE).contains(&v)
}

/// `clampToF1000` (upstream: util/serialize.h / numeric.h) — clamp position
/// values so that scaling by 1000 does not overflow s32.
pub fn clamp_to_f1000(v: f32) -> f32 {
    luanti_util::serialize::clamp_to_f1000(v)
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

/*
 * Compression (upstream: src/serialization.cpp `compress` / `decompress`,
 * `compressZlib` / `decompressZlib`, `compressZstd` / `decompressZstd` and the
 * legacy RLE scheme used by versions < 11).
 */

/// `compressZlib` — zlib format, mem level 8 (upstream quirk: window bits
/// default with memLevel 8, not the usual 9-byte-window optimization).
pub fn compress_zlib(data: &[u8], level: i32) -> Result<Vec<u8>, SerializationError> {
    use flate2::{Compress, Compression, FlushCompress, Status};

    let mut compressor = Compress::new(Compression::new(level.clamp(0, 9) as u32), true);
    let mut out = Vec::new();
    let mut buf = [0u8; 16 * 1024];
    loop {
        let before_in = compressor.total_in();
        let before_out = compressor.total_out();
        let status = compressor
            .compress(&data[before_in as usize..], &mut buf, FlushCompress::Finish)
            .map_err(|e| SerializationError::Serialization(format!("compressZlib: {e}")))?;
        out.extend_from_slice(&buf[..(compressor.total_out() - before_out) as usize]);
        if let Status::StreamEnd = status {
            break;
        }
        // No progress possible (e.g. truncated stream): fail instead of spinning.
        if compressor.total_in() == before_in && compressor.total_out() == before_out {
            return Err(SerializationError::Serialization(
                "compressZlib: stream did not finish".into(),
            ));
        }
    }
    Ok(out)
}

/// `decompressZlib` — returns the decompressed data and the number of input
/// bytes consumed (upstream ungets whatever inflate did not take).
pub fn decompress_zlib(data: &[u8]) -> Result<(Vec<u8>, usize), SerializationError> {
    use flate2::{Decompress, FlushDecompress, Status};

    let mut decompressor = Decompress::new(true);
    let mut out = Vec::new();
    loop {
        out.reserve(16 * 1024);
        let before_in = decompressor.total_in();
        let before_out = out.len();
        let status = decompressor
            .decompress_vec(
                &data[before_in.min(data.len() as u64) as usize..],
                &mut out,
                FlushDecompress::None,
            )
            .map_err(|e| SerializationError::Serialization(format!("decompressZlib: {e}")))?;
        if out.len() > MAX_DECOMPRESS {
            return Err(SerializationError::Serialization(
                "decompressZlib: too much output".into(),
            ));
        }
        if let Status::StreamEnd = status {
            break;
        }
        // No progress possible and the stream has not ended: truncated input.
        if decompressor.total_in() == before_in && out.len() == before_out {
            return Err(SerializationError::Serialization(
                "decompressZlib: stream ended halfway".into(),
            ));
        }
    }
    Ok((out, decompressor.total_in() as usize))
}

/// `compressZstd` — upstream maps zlib levels [0, 9] onto zstd [1, 10].
pub fn compress_zstd(data: &[u8], level: i32) -> Result<Vec<u8>, SerializationError> {
    let level = (level + 1).clamp(1, 22);
    zstd::encode_all(std::io::Cursor::new(data), level)
        .map_err(|e| SerializationError::Serialization(format!("compressZstd: {e}")))
}

/// `decompressZstd`
pub fn decompress_zstd(data: &[u8]) -> Result<Vec<u8>, SerializationError> {
    zstd::decode_all(std::io::Cursor::new(data))
        .map_err(|e| SerializationError::Serialization(format!("decompressZstd: {e}")))
}

/// Upstream has no hard limit; this mirrors the practical cap on block sizes.
const MAX_DECOMPRESS: usize = 64 * 1024 * 1024;

/// `compress` (upstream: serialization.cpp) — dispatch by map format version.
/// `level` follows the upstream zlib convention (-1 = default).
pub fn compress(data: &[u8], version: u8, level: i32) -> Result<Vec<u8>, SerializationError> {
    if version >= 29 {
        return compress_zstd(data, level);
    }
    if version >= 11 {
        let level = if level < 0 { 6 } else { level };
        return compress_zlib(data, level);
    }
    if data.is_empty() {
        return Ok(Vec::new());
    }
    // Write length (u32)
    let mut out = Vec::new();
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    // 8-bit pairs of (more_count, byte)
    let mut more_count: u8 = 0;
    let mut current_byte: u8 = data[0];
    for &b in &data[1..] {
        if b != current_byte || more_count == 255 {
            out.push(more_count);
            out.push(current_byte);
            more_count = 0;
            current_byte = b;
        } else {
            more_count += 1;
        }
    }
    out.push(more_count);
    out.push(current_byte);
    Ok(out)
}

/// `decompress` (upstream: serialization.cpp) — returns decompressed data and
/// the number of input bytes consumed.
pub fn decompress(data: &[u8], version: u8) -> Result<(Vec<u8>, usize), SerializationError> {
    if version >= 29 {
        let out = decompress_zstd(data)?;
        let _ = MAX_DECOMPRESS;
        return Ok((out, data.len()));
    }
    if version >= 11 {
        return decompress_zlib(data);
    }
    // Read length (u32)
    if data.len() < 4 {
        return Err(SerializationError::Serialization(
            "decompress: stream ended halfway".into(),
        ));
    }
    let len = u32::from_be_bytes([data[0], data[1], data[2], data[3]]) as usize;
    let mut out = Vec::new();
    let mut count: usize = 0;
    let mut i = 4;
    while count < len {
        if i + 2 > data.len() {
            return Err(SerializationError::Serialization(
                "decompress: stream ended halfway".into(),
            ));
        }
        let more_count = data[i];
        let byte = data[i + 1];
        i += 2;
        for _ in 0..more_count as u16 + 1 {
            out.push(byte);
        }
        count += more_count as usize + 1;
        if count > len {
            return Err(SerializationError::Serialization(
                "decompress: stream ended halfway".into(),
            ));
        }
    }
    Ok((out, i))
}
