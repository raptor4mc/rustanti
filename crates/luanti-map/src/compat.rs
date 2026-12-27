// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2010-2013 celeron55, Perttu Ahola <celeron55@gmail.com>
//
//! Shared support types for the item slice.
//!
//! NOTE: `ItemGroupList`, `SoundSpec`, `TileAnimationParams`,
//! `Pointabilities`, `SColor` and `V3f` are also owned by the map-core port
//! (itemgroup.rs, sound_spec.rs, tileanimation.rs, pointabilities.rs, ...).
//! Until those modules land in this crate, faithful copies of exactly the
//! parts the item slice needs live here. When the real modules exist, re-point
//! the `use` lines in itemdef.rs and delete this file's duplicates.

use crate::wire::{Reader, Result, SerializationError, Writer};

// ---------------------------------------------------------------------------
// itemgroup.h
// ---------------------------------------------------------------------------

pub type ItemGroupList = std::collections::HashMap<String, i32>;

pub fn itemgroup_get(groups: &ItemGroupList, name: &str) -> i32 {
	groups.get(name).copied().unwrap_or(0)
}

// ---------------------------------------------------------------------------
// irrlicht SColor
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SColor {
	/// Packed ARGB (alpha in the high byte), identical to video::SColor.color.
	pub color: u32,
}

impl SColor {
	pub const fn from_u32(color: u32) -> Self {
		SColor { color }
	}

	pub const fn new(a: u8, r: u8, g: u8, b: u8) -> Self {
		SColor {
			color: ((a as u32) << 24) | ((r as u32) << 16) | ((g as u32) << 8) | b as u32,
		}
	}

	pub fn alpha(&self) -> u8 {
		(self.color >> 24) as u8
	}
	pub fn red(&self) -> u8 {
		(self.color >> 16) as u8
	}
	pub fn green(&self) -> u8 {
		(self.color >> 8) as u8
	}
	pub fn blue(&self) -> u8 {
		self.color as u8
	}

	pub fn set_alpha(&mut self, v: u8) {
		self.color = (self.color & 0x00ff_ffff) | ((v as u32) << 24);
	}
	pub fn set_red(&mut self, v: u8) {
		self.color = (self.color & 0xff00_ffff) | ((v as u32) << 16);
	}
	pub fn set_green(&mut self, v: u8) {
		self.color = (self.color & 0xffff_00ff) | ((v as u32) << 8);
	}
	pub fn set_blue(&mut self, v: u8) {
		self.color = (self.color & 0xffff_ff00) | v as u32;
	}

	/// video::SColor::getInterpolated(other, d): each channel becomes
	/// `self * (1-d) + other * d`, truncated to integers.
	pub fn get_interpolated(&self, other: SColor, d: f32) -> SColor {
		let inv = 1.0f32 - d;
		let a = (self.alpha() as f32) * inv + (other.alpha() as f32) * d;
		let r = (self.red() as f32) * inv + (other.red() as f32) * d;
		let g = (self.green() as f32) * inv + (other.green() as f32) * d;
		let b = (self.blue() as f32) * inv + (other.blue() as f32) * d;
		SColor::new(a as u8, r as u8, g as u8, b as u8)
	}
}

// ---------------------------------------------------------------------------
// irrlicht v3f
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct V3f {
	pub x: f32,
	pub y: f32,
	pub z: f32,
}

impl V3f {
	pub const fn new(x: f32, y: f32, z: f32) -> Self {
		V3f { x, y, z }
	}

	pub const fn splat(v: f32) -> Self {
		V3f { x: v, y: v, z: v }
	}
}

/// util/numeric.h rangelim: clamps, keeping NaN as-is like the C++ macro
/// (comparisons with NaN are false, so the original value is kept).
pub fn rangelim(v: f32, lo: f32, hi: f32) -> f32 {
	if v < lo {
		lo
	} else if v > hi {
		hi
	} else {
		v
	}
}

pub fn rangelim_i32(v: i32, lo: i32, hi: i32) -> i32 {
	if v < lo {
		lo
	} else if v > hi {
		hi
	} else {
		v
	}
}

// ---------------------------------------------------------------------------
// sound_spec.h (only what the item slice needs)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct SoundSpec {
	pub name: String,
	pub gain: f32,
	pub fade: f32,
	pub pitch: f32,
	pub start_time: f32,
	pub loop_: bool,
	/// If true, a local fallback (ie. from the user's sound pack) is used if
	/// the sound-group does not exist.
	pub use_local_fallback: bool,
}

impl Default for SoundSpec {
	// Upstream SoundSpec() defaults: gain 1.0, pitch 1.0
	fn default() -> Self {
		SoundSpec {
			name: String::new(),
			gain: 1.0,
			fade: 0.0,
			pitch: 1.0,
			start_time: 0.0,
			loop_: false,
			use_local_fallback: true,
		}
	}
}

impl SoundSpec {
	pub fn new(name: &str, gain: f32) -> Self {
		SoundSpec {
			name: name.to_string(),
			gain,
			fade: 0.0,
			pitch: 1.0,
			start_time: 0.0,
			loop_: false,
			use_local_fallback: true,
		}
	}

	pub fn exists(&self) -> bool {
		!self.name.is_empty()
	}

	/// SoundSpec::serializeSimple
	pub fn serialize_simple(&self, os: &mut Writer, _protocol_version: u16) {
		os.string16(&self.name);
		os.f32(self.gain);
		os.f32(self.pitch);
		os.f32(self.fade);
	}

	/// SoundSpec::deSerializeSimple
	pub fn de_serialize_simple(&mut self, is: &mut Reader<'_>, _protocol_version: u16) -> Result<()> {
		self.name = is.string16()?;
		self.gain = is.f32()?;
		self.pitch = is.f32()?;
		self.fade = is.f32()?;
		Ok(())
	}
}

// ---------------------------------------------------------------------------
// tileanimation.{h,cpp} (only what the item slice needs)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TileAnimationType {
	#[default]
	None = 0,
	VerticalFrames = 1,
	Sheet2D = 2,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TileAnimationParams {
	pub type_: TileAnimationType,
	// union in C++; interpretation depends on `type_`
	pub aspect_w: i32,
	pub aspect_h: i32,
	pub length: f32, // seconds (vertical_frames.length / sheet_2d.frame_length)
	pub frames_w: i32,
	pub frames_h: i32,
}

impl Default for TileAnimationParams {
	fn default() -> Self {
		TileAnimationParams {
			type_: TileAnimationType::None,
			aspect_w: 0,
			aspect_h: 0,
			length: 0.0,
			frames_w: 0,
			frames_h: 0,
		}
	}
}

impl TileAnimationParams {
	pub fn serialize(&self, os: &mut Writer, protocol_ver: u16) {
		// The particle code overloads the length parameter so that negative
		// numbers indicate an extra feature which old clients don't
		// understand. In hindsight it would have been better to use an extra
		// parameter for this but we're stuck with this now.
		let need_abs = protocol_ver < 40;

		os.u8(self.type_ as u8);
		match self.type_ {
			TileAnimationType::VerticalFrames => {
				os.u16(self.aspect_w as u16);
				os.u16(self.aspect_h as u16);
				let len = if need_abs { self.length.abs() } else { self.length };
				os.f32(len);
			}
			TileAnimationType::Sheet2D => {
				os.u8(self.frames_w as u8);
				os.u8(self.frames_h as u8);
				let len = if need_abs { self.length.abs() } else { self.length };
				os.f32(len);
			}
			TileAnimationType::None => {}
		}
	}

	pub fn de_serialize(&mut self, is: &mut Reader<'_>, protocol_ver: u16) -> Result<()> {
		let _ = protocol_ver;
		self.type_ = match is.u8()? {
			1 => TileAnimationType::VerticalFrames,
			2 => TileAnimationType::Sheet2D,
			// default: type = TAT_NONE
			_ => TileAnimationType::None,
		};
		match self.type_ {
			TileAnimationType::VerticalFrames => {
				self.aspect_w = is.u16()? as i32;
				self.aspect_h = is.u16()? as i32;
				self.length = is.f32()?;
			}
			TileAnimationType::Sheet2D => {
				self.frames_w = is.u8()? as i32;
				self.frames_h = is.u8()? as i32;
				self.length = is.f32()?;
			}
			TileAnimationType::None => {}
		}
		Ok(())
	}

	/// Modifies the texture name such that it only contains the first frame.
	/// Only exists for compatibility with old clients.
	pub fn extract_first_frame(&self, name: &mut String) {
		if name.is_empty() {
			return;
		}
		match self.type_ {
			TileAnimationType::VerticalFrames => {
				// Can't use "[verticalframe", since the server doesn't know
				// the texture size.
				str_texture_modifiers_escape(name);
				let escaped = name.clone();
				*name = format!(
					"[combine:{}x{}:0,0={}",
					self.aspect_w, self.aspect_h, escaped
				);
			}
			TileAnimationType::Sheet2D => {
				*name = format!(
					"{}^[sheet:{}x{}:0,0",
					name, self.frames_w, self.frames_h
				);
			}
			TileAnimationType::None => {}
		}
	}
}

/// util/string.h str_texture_modifiers_escape
pub fn str_texture_modifiers_escape(s: &mut String) {
	*s = s.replace('\\', "\\\\").replace('^', "\\^").replace(':', "\\:");
}

// ---------------------------------------------------------------------------
// util/pointabilities.{h,cpp}
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PointabilityType {
	#[default]
	// Can be pointed through.
	// Note: This MUST be the 0-th item in the enum for backwards compat.
	// Older Luanti versions send "pointable=false" as "0".
	PointableNot = 0,
	// Is pointable.
	// Note: This MUST be the 1-th item in the enum for backwards compat:
	// Older Luanti versions send "pointable=true" as "1".
	Pointable = 1,
	// Note: Since (u8) 2 is truthy, older clients will understand this as
	// "pointable=true", which is a reasonable fallback.
	PointableBlocking = 2,
}

/// An object to store overridden pointable properties
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Pointabilities {
	pub nodes: std::collections::HashMap<String, PointabilityType>,
	pub node_groups: std::collections::HashMap<String, PointabilityType>,
	pub objects: std::collections::HashMap<String, PointabilityType>,
	pub object_groups: std::collections::HashMap<String, PointabilityType>,
}

impl Pointabilities {
	pub fn de_serialize_pointability_type(is: &mut Reader<'_>) -> Result<PointabilityType> {
		let t = is.u8()?;
		Ok(match t {
			0 => PointabilityType::PointableNot,
			1 => PointabilityType::Pointable,
			2 => PointabilityType::PointableBlocking,
			// Default to POINTABLE in case of unknown PointabilityType type.
			_ => PointabilityType::Pointable,
		})
	}

	pub fn serialize_pointability_type(os: &mut Writer, t: PointabilityType) {
		os.u8(t as u8);
	}

	fn serialize_type_map(
		os: &mut Writer,
		map: &std::collections::HashMap<String, PointabilityType>,
	) {
		os.u32(map.len() as u32);
		// C++ iterates an unordered_map (unspecified order); sort for
		// deterministic output.
		let mut keys: Vec<&String> = map.keys().collect();
		keys.sort();
		for name in keys {
			os.string16(name);
			os.u8(map[name] as u8);
		}
	}

	fn de_serialize_type_map(
		is: &mut Reader<'_>,
		map: &mut std::collections::HashMap<String, PointabilityType>,
	) -> Result<()> {
		map.clear();
		let size = is.u32()?;
		for _ in 0..size {
			let name = is.string16()?;
			let t = Self::de_serialize_pointability_type(is)?;
			map.insert(name, t);
		}
		Ok(())
	}

	pub fn serialize(&self, os: &mut Writer) {
		os.u8(0); // version
		Self::serialize_type_map(os, &self.nodes);
		Self::serialize_type_map(os, &self.node_groups);
		Self::serialize_type_map(os, &self.objects);
		Self::serialize_type_map(os, &self.object_groups);
	}

	pub fn de_serialize(&mut self, is: &mut Reader<'_>) -> Result<()> {
		let version = is.u8()?;
		if version != 0 {
			return Err(SerializationError("unsupported Pointabilities version".into()));
		}
		Self::de_serialize_type_map(is, &mut self.nodes)?;
		Self::de_serialize_type_map(is, &mut self.node_groups)?;
		Self::de_serialize_type_map(is, &mut self.objects)?;
		Self::de_serialize_type_map(is, &mut self.object_groups)?;
		Ok(())
	}
}

// ---------------------------------------------------------------------------
// util/string.cpp color helpers
// ---------------------------------------------------------------------------

pub fn hex_digit_decode(c: u8) -> Option<u8> {
	match c {
		b'0'..=b'9' => Some(c - b'0'),
		b'a'..=b'f' => Some(c - b'a' + 0xa),
		b'A'..=b'F' => Some(c - b'A' + 0xa),
		_ => None,
	}
}

/// parseHexColorString: accepts #RRGGBBAA / #RRGGBB (and short #RGBA / #RGB
/// forms). Note: unlike upstream parseColorString, no named colors are
/// supported here; JSON wear bar params use hex color strings.
pub fn parse_hex_color_string(value: &str, default_alpha: u8) -> Option<SColor> {
	let bytes = value.as_bytes();
	if bytes.first() != Some(&b'#') {
		return None;
	}
	let len = bytes.len();
	let short_form = match len {
		9 | 7 => false, // #RRGGBBAA or #RRGGBB
		5 | 4 => true,  // #RGBA or #RGB
		_ => return None,
	};

	let mut components = [0u8, 0, 0, default_alpha]; // R,G,B,A
	let mut pos = 1;
	for cc in 0..4usize {
		if pos >= len {
			break;
		}
		if short_form {
			let d = hex_digit_decode(bytes[pos])?;
			components[cc] = (d & 0xf) << 4 | (d & 0xf);
			pos += 1;
		} else {
			let d1 = hex_digit_decode(bytes[pos])?;
			let d2 = hex_digit_decode(bytes.get(pos + 1).copied().unwrap_or(0))?;
			components[cc] = (d1 & 0xf) << 4 | (d2 & 0xf);
			pos += 2;
		}
	}
	Some(SColor::new(
		components[3],
		components[0],
		components[1],
		components[2],
	))
}

/// parseColorString(value, color, quiet=false): hex form only in this port.
pub fn parse_color_string(value: &str, default_alpha: u8) -> Option<SColor> {
	parse_hex_color_string(value, default_alpha)
}

/// encodeHexColorString: "#RRGGBBAA"
pub fn encode_hex_color_string(color: SColor) -> String {
	format!(
		"#{:02x}{:02x}{:02x}{:02x}",
		color.red(),
		color.green(),
		color.blue(),
		color.alpha()
	)
}

// ---------------------------------------------------------------------------
// util/numeric.cpp murmur hash
// ---------------------------------------------------------------------------

/// murmur_hash_64_ua (unaligned little-endian loads, 64-bit)
pub fn murmur_hash_64_ua(key: &[u8], seed: u32) -> u64 {
	let m: u64 = 0xc6a4a7935bd1e995;
	let r = 47;
	let mut h: u64 = (seed as u64) ^ ((key.len() as u64).wrapping_mul(m));

	let mut i = 0;
	let whole = (key.len() / 8) * 8;
	while i < whole {
		let mut k = u64::from_le_bytes(key[i..i + 8].try_into().unwrap_or([0; 8]));
		k = k.wrapping_mul(m);
		k ^= k >> r;
		k = k.wrapping_mul(m);
		h ^= k;
		h = h.wrapping_mul(m);
		i += 8;
	}

	// switch (len & 7) with fallthrough
	let rem = key.len() & 7;
	if rem >= 7 {
		h ^= (key[i + 6] as u64) << 48;
	}
	if rem >= 6 {
		h ^= (key[i + 5] as u64) << 40;
	}
	if rem >= 5 {
		h ^= (key[i + 4] as u64) << 32;
	}
	if rem >= 4 {
		h ^= (key[i + 3] as u64) << 24;
	}
	if rem >= 3 {
		h ^= (key[i + 2] as u64) << 16;
	}
	if rem >= 2 {
		h ^= (key[i + 1] as u64) << 8;
	}
	if rem >= 1 {
		h ^= key[i] as u64;
		h = h.wrapping_mul(m);
	}

	h ^= h >> r;
	h = h.wrapping_mul(m);
	h ^= h >> r;

	h
}

/// C++ ostream << f32 default formatting (6 significant digits, trailing
/// zeros removed): used only in dump() strings.
pub fn format_f32_cpp(v: f32) -> String {
	if !v.is_finite() {
		return if v.is_nan() {
			"nan".into()
		} else if v > 0.0 {
			"inf".into()
		} else {
			"-inf".into()
		};
	}
	// Choose precision so that round-tripping through 6 significant digits
	// gives the same value, matching %g with precision 6.
	for prec in 1..=6 {
		let s = format!("{:.*}", prec - 1, v);
		if s.parse::<f32>() == Ok(v) {
			return format_cpp_trim(s);
		}
	}
	format_cpp_trim(format!("{}", v))
}

fn format_cpp_trim(s: String) -> String {
	// %g drops trailing zeros; Rust's {:.p} keeps them.
	if s.contains('.') {
		let t = s.trim_end_matches('0').trim_end_matches('.');
		return t.to_string();
	}
	s
}
