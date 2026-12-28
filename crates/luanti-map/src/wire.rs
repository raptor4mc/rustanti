// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2010-2013 celeron55, Perttu Ahola <celeron55@gmail.com>
//
//! Low-level serialization primitives, mirroring src/util/serialize.{h,cpp}.

use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SerializationError(pub String);

impl fmt::Display for SerializationError {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		write!(f, "{}", self.0)
	}
}

impl std::error::Error for SerializationError {}

pub type Result<T> = std::result::Result<T, SerializationError>;

pub(crate) fn err<T>(msg: &str) -> Result<T> {
	Err(SerializationError(msg.to_string()))
}

/// Growable output buffer with the primitive writers of util/serialize.h.
#[derive(Default, Clone)]
pub struct Writer(pub Vec<u8>);

impl Writer {
	pub fn new() -> Self {
		Writer(Vec::new())
	}

	pub fn into_inner(self) -> Vec<u8> {
		self.0
	}

	pub fn as_slice(&self) -> &[u8] {
		&self.0
	}

	pub fn len(&self) -> usize {
		self.0.len()
	}

	pub fn is_empty(&self) -> bool {
		self.0.is_empty()
	}

	pub fn raw(&mut self, bytes: &[u8]) {
		self.0.extend_from_slice(bytes);
	}

	pub fn u8(&mut self, v: u8) {
		self.0.push(v);
	}

	pub fn u16(&mut self, v: u16) {
		self.0.extend_from_slice(&v.to_be_bytes());
	}

	pub fn u32(&mut self, v: u32) {
		self.0.extend_from_slice(&v.to_be_bytes());
	}

	pub fn s16(&mut self, v: i16) {
		self.u16(v as u16);
	}

	pub fn f32(&mut self, v: f32) {
		self.0.extend_from_slice(&v.to_be_bytes());
	}

    /// serializeString16 over raw bytes.
	pub fn string16_bytes(&mut self, bytes: &[u8]) {
		self.u16(bytes.len() as u16);
		self.raw(bytes);
	}

    /// serializeString32 over raw bytes.
	pub fn string32_bytes(&mut self, bytes: &[u8]) {
		self.u32(bytes.len() as u32);
		self.raw(bytes);
	}

    /// serializeString16: u16 length + raw bytes.
	pub fn string16(&mut self, s: &str) {
		let bytes = s.as_bytes();
		self.u16(bytes.len() as u16);
		self.raw(bytes);
	}

    /// writeARGB8: SColor packed ARGB value as u32 (big-endian, writeU32).
	pub fn argb8(&mut self, color: luanti_irr::SColor) {
		self.u32(color.color);
	}
}

/// Input cursor with istream-like semantics (EOF handling for the optional
/// trailing fields of ItemDefinition::deSerialize).
#[derive(Clone)]
pub struct Reader<'a> {
	data: &'a [u8],
	pos: usize,
}

impl<'a> Reader<'a> {
	pub fn new(data: &'a [u8]) -> Self {
		Reader { data, pos: 0 }
	}

	pub fn can_read(&self) -> bool {
		self.pos < self.data.len()
	}

	pub fn is_eof(&self) -> bool {
		self.pos >= self.data.len()
	}

	pub fn remaining(&self) -> usize {
		self.data.len() - self.pos
	}

	pub fn take(&mut self, n: usize) -> Result<&'a [u8]> {
		if self.remaining() < n {
			return err("read past end of buffer");
		}
		let s = &self.data[self.pos..self.pos + n];
		self.pos += n;
		Ok(s)
	}

	pub fn peek(&mut self) -> Option<u8> {
		self.data.get(self.pos).copied()
	}

	pub fn u8(&mut self) -> Result<u8> {
		Ok(self.take(1)?[0])
	}

	pub fn u16(&mut self) -> Result<u16> {
		let b = self.take(2)?;
		Ok(u16::from_be_bytes([b[0], b[1]]))
	}

	pub fn u32(&mut self) -> Result<u32> {
		let b = self.take(4)?;
		Ok(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
	}

	pub fn s16(&mut self) -> Result<i16> {
		Ok(self.u16()? as i16)
	}

	pub fn f32(&mut self) -> Result<f32> {
		let b = self.take(4)?;
		Ok(f32::from_be_bytes([b[0], b[1], b[2], b[3]]))
	}

	pub fn string16(&mut self) -> Result<String> {
		let b = self.string16_bytes()?;
		Ok(String::from_utf8_lossy(&b).into_owned())
	}

	pub fn string16_bytes(&mut self) -> Result<Vec<u8>> {
		let len = self.u16()? as usize;
		Ok(self.take(len)?.to_vec())
	}

	pub fn string32_bytes(&mut self) -> Result<Vec<u8>> {
		let len = self.u32()? as usize;
		Ok(self.take(len)?.to_vec())
	}

	pub fn argb8(&mut self) -> Result<luanti_irr::SColor> {
		Ok(luanti_irr::SColor::from_u32(self.u32()?))
	}
}

/// serializeJsonString: quotes and escapes control characters.
pub fn serialize_json_string(plain: &str) -> String {
	let mut tmp = String::with_capacity(plain.len() + 2);
	tmp.push('"');
	for c in plain.chars() {
		match c {
			'"' => tmp.push_str("\\\""),
			'\\' => tmp.push_str("\\\\"),
			'\u{8}' => tmp.push_str("\\b"),
			'\u{c}' => tmp.push_str("\\f"),
			'\n' => tmp.push_str("\\n"),
			'\r' => tmp.push_str("\\r"),
			'\t' => tmp.push_str("\\t"),
			_ => {
				let cnum = c as u32;
				if cnum < 32 || cnum == 127 {
					tmp.push_str("\\u00");
					tmp.push(char::from_digit((cnum >> 4) & 0xf, 16).unwrap_or('0'));
					tmp.push(char::from_digit(cnum & 0xf, 16).unwrap_or('0'));
				} else {
					tmp.push(c);
				}
			}
		}
	}
	tmp.push('"');
	tmp
}

/// serializeJsonStringIfNeeded
pub fn serialize_json_string_if_needed(s: &str) -> String {
	let needs = s
		.bytes()
		.any(|b| b <= 0x1f || b >= 0x7f || b == b' ' || b == b'"');
	if needs {
		serialize_json_string(s)
	} else {
		s.to_string()
	}
}

/// Reads a whole JSON string (including the quotes) from a text cursor and
/// returns the unescaped content, mirroring deSerializeJsonString(std::istream&).
pub fn de_serialize_json_string(cursor: &mut TextCursor) -> Result<String> {
	if cursor.peek() != Some(b'"') {
		return err("JSON string must start with doublequote");
	}
	cursor.bump();
	let mut raw: Vec<u8> = Vec::new();
	raw.push(b'"');
	let mut was_backslash = false;
	loop {
		let c = match cursor.peek() {
			Some(c) => c,
			None => return err("JSON string ended prematurely"),
		};
		cursor.bump();
		raw.push(c);
		if was_backslash {
			was_backslash = false;
		} else if c == b'\\' {
			was_backslash = true;
		} else if c == b'"' {
			break;
		}
	}
	unescape_json_string(&raw)
}

/// static void deSerializeJsonString(std::string &s): strips quotes/escapes.
fn unescape_json_string(raw: &[u8]) -> Result<String> {
	// raw starts and ends with '"'
	let len = raw.len() - 1; // trailing quote removed
	let mut out: Vec<u8> = Vec::with_capacity(len);
	let mut i = 1;
	while i < len {
		let c = raw[i];
		i += 1;
		if c != b'\\' {
			out.push(c);
			continue;
		}
		if i >= len {
			return err("JSON string ended prematurely");
		}
		let c2 = raw[i];
		i += 1;
		match c2 {
			b'b' => out.push(0x08),
			b'f' => out.push(0x0c),
			b'n' => out.push(b'\n'),
			b'r' => out.push(b'\r'),
			b't' => out.push(b'\t'),
			b'u' => {
				if i + 3 >= len {
					return err("JSON string ended prematurely");
				}
				let mut v = [0u8; 4];
				for slot in v.iter_mut() {
                    *slot = luanti_util::hex::hex_digit_decode(raw[i] as char)
						.ok_or_else(|| SerializationError("invalid hex digit".into()))?;
					i += 1;
				}
				let hexnumber =
					((v[0] as u32) << 12) | ((v[1] as u32) << 8) | ((v[2] as u32) << 4) | v[3] as u32;
				// Note: this does not work for anything other than ASCII,
				// mirroring upstream (char truncation).
				out.push(hexnumber as u8);
			}
			_ => out.push(c2),
		}
	}
	Ok(String::from_utf8_lossy(&out).into_owned())
}

/// Text cursor over a byte slice with getline()-like helpers, used for the
/// textual ItemStack itemstring format.
#[derive(Clone)]
pub struct TextCursor<'a> {
	data: &'a [u8],
	pos: usize,
}

impl<'a> TextCursor<'a> {
	pub fn new(data: &'a [u8]) -> Self {
		TextCursor { data, pos: 0 }
	}

	pub fn is_eof(&self) -> bool {
		self.pos >= self.data.len()
	}

	pub fn peek(&self) -> Option<u8> {
		self.data.get(self.pos).copied()
	}

	pub fn bump(&mut self) {
		self.pos += 1;
	}

	pub fn pos(&self) -> usize {
		self.pos
	}

    /// Remaining bytes from `pos` onward.
	pub fn data_at(&self, pos: usize) -> &'a [u8] {
		if pos > self.data.len() {
			&self.data[self.data.len()..]
		} else {
			&self.data[pos..]
		}
	}

    /// std::getline(is, tok, delim): reads up to and consuming the delimiter
    /// (or EOF). Returns the token without the delimiter.
	pub fn getline(&mut self, delim: u8) -> Vec<u8> {
		let start = self.pos;
		let mut end = self.data.len();
		let mut next = self.pos;
		while next < self.data.len() {
			if self.data[next] == delim {
				end = next;
				next += 1;
				break;
			}
			next += 1;
		}
		self.pos = next;
		self.data[start..end].to_vec()
	}

    /// deSerializeJsonStringIfNeeded
	pub fn json_string_if_needed(&mut self) -> Result<String> {
		match self.peek() {
			None => Ok(String::new()),
			Some(b'"') => de_serialize_json_string(self),
			Some(_) => {
				// getline(is, tmp, ' '); if (!is.eof()) is.unget();
				// => read up to a space but leave the space unconsumed.
				let start = self.pos;
				let mut i = self.pos;
				let mut hit_space = false;
				while i < self.data.len() {
					if self.data[i] == b' ' {
						hit_space = true;
						break;
					}
					i += 1;
				}
				self.pos = i;
				let _ = hit_space;
				Ok(String::from_utf8_lossy(&self.data[start..i]).into_owned())
			}
		}
	}

    /// istream >> u16 (skips whitespace, parses digits, stops before the
    /// first non-digit).
	pub fn read_u16_ws(&mut self) -> Result<u16> {
		while matches!(self.peek(), Some(b' ') | Some(b'\t') | Some(b'\n') | Some(b'\r')) {
			self.bump();
		}
		let start = self.pos;
		while matches!(self.peek(), Some(c) if c.is_ascii_digit()) {
			self.bump();
		}
		let s = std::str::from_utf8(&self.data[start..self.pos]).unwrap_or("");
		if s.is_empty() {
			return err("expected number");
		}
		// Like C++ extraction into u16: out-of-range fails the stream; the
		// callers in legacy paths never rely on that failure.
		s.parse::<u16>()
			.map_err(|_| SerializationError("invalid number".into()))
	}

    /// istream >> float
	pub fn read_f32_ws(&mut self) -> Result<f32> {
		while matches!(self.peek(), Some(b' ') | Some(b'\t') | Some(b'\n') | Some(b'\r')) {
			self.bump();
		}
		let start = self.pos;
		while matches!(self.peek(), Some(c) if c.is_ascii_digit() || matches!(c, b'-' | b'+' | b'.' | b'e' | b'E')) {
			self.bump();
		}
		let s = std::str::from_utf8(&self.data[start..self.pos]).unwrap_or("");
		if s.is_empty() {
			return err("expected number");
		}
		s.parse::<f32>()
			.map_err(|_| SerializationError("invalid float".into()))
	}
}

// ---------------------------------------------------------------------------
// strtol / stoi emulations
// ---------------------------------------------------------------------------

/// strtol(str, &endp, 10): skips leading whitespace, parses an optionally
/// signed decimal number; returns Some((value, fully_consumed)).
pub fn strtol(s: &str) -> Option<(i64, bool)> {
	let bytes = s.as_bytes();
	let mut i = 0;
	while matches!(bytes.get(i), Some(b' ') | Some(b'\t') | Some(b'\n') | Some(b'\r')) {
		i += 1;
	}
	let mut neg = false;
	match bytes.get(i) {
		Some(b'-') => {
			neg = true;
			i += 1;
		}
		Some(b'+') => {
			i += 1;
		}
		_ => {}
	}
	let digits_start = i;
	let mut val: i64 = 0;
	while matches!(bytes.get(i), Some(c) if c.is_ascii_digit()) {
		val = val.wrapping_mul(10).wrapping_add((bytes[i] - b'0') as i64);
		i += 1;
	}
	if i == digits_start {
		return None;
	}
	if neg {
		val = -val;
	}
	Some((val, i == bytes.len()))
}

/// C++ stoi(): throws when there are no digits at all, otherwise parses the
/// leading integer.
pub fn stoi(s: &str) -> Result<i32> {
	let s = s.trim();
	match strtol(s) {
		Some((v, _)) => Ok(v as i32),
		None => err("stoi: invalid argument"),
	}
}
