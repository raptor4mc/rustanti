// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2010-2013 celeron55, Perttu Ahola <celeron55@gmail.com>
// Copyright (C) 2013 celeron55, Perttu Ahola <celeron55@gmail.com>
//
//! Rust port of src/tool.{h,cpp}.

use std::collections::BTreeMap;

use crate::itemgroup::{itemgroup_get, ItemGroupList};
use luanti_irr::SColor;
use luanti_util::numeric::rangelim;
use crate::inventory::ItemStack;
use crate::itemdef::ItemDefManager;
use crate::wire::{err, Reader, Result, Writer};

/*
 * NOTE: these structs intentionally use sorted maps over hash maps to avoid
 * blowing up the structure sizes and to preserve the C++ std::map iteration
 * order (which is observable through getDigParams tie-breaking).
 */

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ToolGroupCap {
	pub times: Vec<(i32, f32)>,
	pub maxlevel: i32,
	pub uses: i32,
}

impl ToolGroupCap {
	pub fn get_time(&self, rating: i32) -> Option<f32> {
		self.times.iter().find(|it| it.0 == rating).map(|it| it.1)
	}

	fn to_json(&self, object: &mut serde_json::Map<String, serde_json::Value>) {
		object.insert("maxlevel".into(), self.maxlevel.into());
		object.insert("uses".into(), self.uses.into());

		// Json::Value times_object; times_object[time.first] = time.second
		// indexes an empty value with an integer, making it an array.
		let mut times_object: Vec<serde_json::Value> = Vec::new();
		for time in &self.times {
			let idx = time.0.max(0) as usize;
			if times_object.len() <= idx {
				times_object.resize(idx + 1, serde_json::Value::Null);
			}
			times_object[idx] = serde_json::Value::from(time.1);
		}
		object.insert("times".into(), serde_json::Value::Array(times_object));
	}

	fn from_json(&mut self, json: &serde_json::Value) {
		if !json.is_object() {
			return;
		}

		if let Some(v) = json.get("maxlevel") {
			if let Some(i) = v.as_i64() {
				self.maxlevel = i as i32;
			}
		}

		if let Some(v) = json.get("uses") {
			if let Some(i) = v.as_i64() {
				self.uses = i as i32;
			}
		}

		let times_object = match json.get("times") {
			Some(v) if v.is_array() => v,
			_ => return,
		};

		for (i, entry) in times_object.as_array().unwrap_or(&Vec::new()).iter().enumerate() {
			// upstream checks isDouble(); integers also report as double
			if let Some(f) = entry.as_f64() {
				self.times.push((i as i32, f as f32));
			}
		}
	}
}

pub type ToolGCMap = BTreeMap<String, ToolGroupCap>;
pub type DamageGroup = BTreeMap<String, i16>;

#[derive(Debug, Clone, PartialEq)]
pub struct ToolCapabilities {
	pub full_punch_interval: f32,
	pub max_drop_level: i32,
	pub punch_attack_uses: i32,
	pub groupcaps: ToolGCMap,
	pub damage_groups: DamageGroup,
}

impl Default for ToolCapabilities {
	fn default() -> Self {
		ToolCapabilities {
			full_punch_interval: 1.4,
			max_drop_level: 1,
			punch_attack_uses: 0,
			groupcaps: ToolGCMap::new(),
			damage_groups: DamageGroup::new(),
		}
	}
}

impl ToolCapabilities {
	pub fn serialize(&self, os: &mut Writer, protocol_version: u16) {
		if protocol_version >= 38 {
			os.u8(5);
		} else {
			os.u8(4); // proto == 37
		}

		os.f32(self.full_punch_interval);
		os.s16(self.max_drop_level as i16);
		os.u32(self.groupcaps.len() as u32);

		for (name, cap) in &self.groupcaps {
			os.string16(name);
			os.s16(cap.uses as i16);
			os.s16(cap.maxlevel as i16);
			os.u32(cap.times.len() as u32);
			for time in &cap.times {
				os.s16(time.0 as i16);
				os.f32(time.1);
			}
		}

		os.u32(self.damage_groups.len() as u32);

		for (name, rating) in &self.damage_groups {
			os.string16(name);
			os.s16(*rating);
		}

		if protocol_version >= 38 {
			os.u16(rangelim(self.punch_attack_uses as f32, 0.0, u16::MAX as f32) as u16);
		}
	}

	pub fn de_serialize(&mut self, is: &mut Reader<'_>) -> Result<()> {
		let version = is.u8()?;
		if version < 4 {
			return err("unsupported ToolCapabilities version");
		}

		self.full_punch_interval = is.f32()?;
		self.max_drop_level = is.s16()? as i32;
		self.groupcaps.clear();
		let groupcaps_size = is.u32()?;

		for _ in 0..groupcaps_size {
			let name = is.string16()?;
			let mut cap = ToolGroupCap::default();
			cap.uses = is.s16()? as i32;
			cap.maxlevel = is.s16()? as i32;
			let times_size = is.u32()?;
			for _ in 0..times_size {
				let level = is.s16()? as i32;
				let time = is.f32()?;
				cap.times.push((level, time));
			}
			self.groupcaps.insert(name, cap);
		}

		let damage_groups_size = is.u32()?;
		for _ in 0..damage_groups_size {
			let name = is.string16()?;
			let rating = is.s16()?;
			self.damage_groups.insert(name, rating);
		}

		if version >= 5 {
			self.punch_attack_uses = is.u16()? as i32;
		}

		Ok(())
	}

	pub fn serialize_json(&self, os: &mut Writer) {
		let mut root = serde_json::Map::new();
		root.insert("full_punch_interval".into(), self.full_punch_interval.into());
		root.insert("max_drop_level".into(), self.max_drop_level.into());
		root.insert("punch_attack_uses".into(), self.punch_attack_uses.into());

		let mut groupcaps_object = serde_json::Map::new();
		for (name, cap) in &self.groupcaps {
			let mut obj = serde_json::Map::new();
			cap.to_json(&mut obj);
			groupcaps_object.insert(name.clone(), serde_json::Value::Object(obj));
		}
		root.insert("groupcaps".into(), serde_json::Value::Object(groupcaps_object));

		let mut damage_groups_object = serde_json::Map::new();
		for (name, rating) in &self.damage_groups {
			damage_groups_object.insert(name.clone(), (*rating).into());
		}
		root.insert(
			"damage_groups".into(),
			serde_json::Value::Object(damage_groups_object),
		);

		// fastWriteJson: compact, sorted keys
		let s = serde_json::to_string(&serde_json::Value::Object(root))
			.unwrap_or_else(|_| "{}".to_string());
		os.raw(s.as_bytes());
	}

	pub fn deserialize_json(&mut self, is: &str) {
		let root: serde_json::Value = match serde_json::from_str(is) {
			Ok(v) => v,
			Err(_) => return,
		};

		if !root.is_object() {
			return;
		}

		if let Some(v) = root.get("full_punch_interval") {
			if let Some(f) = v.as_f64() {
				self.full_punch_interval = f as f32;
			}
		}

		if let Some(v) = root.get("max_drop_level") {
			if let Some(i) = v.as_i64() {
				self.max_drop_level = i as i32;
			}
		}

		if let Some(v) = root.get("punch_attack_uses") {
			if let Some(i) = v.as_i64() {
				self.punch_attack_uses = i as i32;
			}
		}

		self.deserialize_json_groupcaps(root.get("groupcaps"));
		self.deserialize_json_damage_groups(root.get("damage_groups"));
	}

	fn deserialize_json_groupcaps(&mut self, json: Option<&serde_json::Value>) {
		let json = match json {
			Some(v) if v.is_object() => v,
			_ => return,
		};

		for (key, value) in json.as_object().unwrap_or(&serde_json::Map::new()) {
			let mut cap = ToolGroupCap::default();
			cap.from_json(value);
			self.groupcaps.insert(key.clone(), cap);
		}
	}

	fn deserialize_json_damage_groups(&mut self, json: Option<&serde_json::Value>) {
		let json = match json {
			Some(v) if v.is_object() => v,
			_ => return,
		};

		for (key, value) in json.as_object().unwrap_or(&serde_json::Map::new()) {
			if let Some(i) = value.as_i64() {
				self.damage_groups.insert(key.clone(), i as i16);
			}
		}
	}
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BlendMode {
	#[default]
	Constant = 0,
	Linear = 1,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct WearBarParams {
    /// Sorted by key, emulating std::map<f32, SColor>
	pub color_stops: Vec<(f32, SColor)>,
	pub blend: BlendMode,
}

impl WearBarParams {
	pub fn new(color_stops: Vec<(f32, SColor)>, blend: BlendMode) -> Self {
		let mut stops = color_stops;
		stops.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
		WearBarParams { color_stops: stops, blend }
	}

	pub fn from_color(color: SColor) -> Self {
		WearBarParams::new(vec![(0.0, color)], BlendMode::Constant)
	}

	fn blend_from_str(s: &str) -> Option<BlendMode> {
		match s {
			"constant" => Some(BlendMode::Constant),
			"linear" => Some(BlendMode::Linear),
			_ => None,
		}
	}

	fn blend_to_str(blend: BlendMode) -> &'static str {
		match blend {
			BlendMode::Constant => "constant",
			BlendMode::Linear => "linear",
		}
	}

	pub fn serialize(&self, os: &mut Writer) {
		os.u8(1); // Version for future-proofing
		os.u8(self.blend as u8);
		os.u16(self.color_stops.len() as u16);
		for item in &self.color_stops {
			os.f32(item.0);
			os.argb8(item.1);
		}
	}

	pub fn de_serialize(is: &mut Reader<'_>) -> Result<WearBarParams> {
		let version = is.u8()?;
		if version > 1 {
			return err("unsupported WearBarParams version");
		}

		let blend = match is.u8()? {
			0 => BlendMode::Constant,
			1 => BlendMode::Linear,
			_ => return err("invalid blend mode"),
		};
		let count = is.u16()?;
		if count == 0 {
			return err("no stops");
		}
		let mut color_stops: Vec<(f32, SColor)> = Vec::new();
		for _ in 0..count {
			let key = is.f32()?;
			if !(0.0..=1.0).contains(&key) {
				return err("key out of range");
			}
			let color = is.argb8()?;
			// std::map::emplace keeps the first inserted value for
			// duplicate keys.
			if !color_stops.iter().any(|(k, _)| *k == key) {
				color_stops.push((key, color));
			}
		}
		Ok(WearBarParams::new(color_stops, blend))
	}

	pub fn serialize_json(&self, os: &mut Writer) {
		let mut color_stops = serde_json::Map::new();
		for item in &self.color_stops {
			// ftos: C++ float-to-string via %g-like formatting
			color_stops.insert(
				crate::craftdef::format_f32_cpp(item.0),
				luanti_util::string::encode_hex_color_string(item.1.color).into(),
			);
		}
		let mut root = serde_json::Map::new();
		root.insert(
			"color_stops".into(),
			serde_json::Value::Object(color_stops),
		);
		root.insert(
			"blend".into(),
			Self::blend_to_str(self.blend).into(),
		);
		let s = serde_json::to_string(&serde_json::Value::Object(root))
			.unwrap_or_else(|_| "{}".to_string());
		os.raw(s.as_bytes());
	}

	pub fn deserialize_json(is: &str) -> Option<WearBarParams> {
		let root: serde_json::Value = serde_json::from_str(is).ok()?;
		let stops_obj = root.get("color_stops")?.as_object()?;
		let blend_str = root.get("blend")?.as_str()?;
		let blend = Self::blend_from_str(blend_str)?;

		let mut color_stops: Vec<(f32, SColor)> = Vec::new();
		for (key, value) in stops_obj {
			let stop: f32 = key.parse().ok()?;
			if !(0.0..=1.0).contains(&stop) {
				return None;
			}
			if let Some(s) = value.as_str() {
				// compat shim was hex-only (upstream WearBarParams JSON uses
				// parseColorString on hex strings; named colors rejected here).
				if let Some(color) = parse_hex_color_string(s, 255) {
					if !color_stops.iter().any(|(k, _)| *k == stop) {
						color_stops.push((stop, color));
					}
				}
			}
		}
		if color_stops.is_empty() {
			return None;
		}
		Some(WearBarParams::new(color_stops, blend))
	}

	pub fn get_wear_bar_color(&mut self, durability_percent: f32) -> SColor {
		if self.color_stops.is_empty() {
			return SColor::default();
		}

		// upper_bound: first entry with key > durability_percent
		let upper = self
			.color_stops
			.partition_point(|(k, _)| *k <= durability_percent);

		if upper == self.color_stops.len() {
			// durability is >= the highest defined color stop
			return self.color_stops[self.color_stops.len() - 1].1;
		}
		if upper == 0 {
			// durability is <= the lowest defined color stop
			return self.color_stops[0].1;
		}

		// between two values, interpolate
		let (lower_bound, lower_color) = self.color_stops[upper - 1];
		let (upper_bound, upper_color) = self.color_stops[upper];
		let progress = (durability_percent - lower_bound) / (upper_bound - lower_bound);

		match self.blend {
			BlendMode::Constant => lower_color,
			// Locked behavior: the compat shim interpolated with truncation
			// (`self*(1-d) + other*d`, `as u8`), which luanti-irr's
			// get_interpolated (round32, other/self order) does not reproduce.
			BlendMode::Linear => s_color_get_interpolated_trunc(upper_color, lower_color, progress),
		}
	}
}

/// compat-shim `SColor::get_interpolated`: each channel becomes
/// `self * (1-d) + other * d`, truncated to integers (kept for locked
/// WearBarParams behavior; luanti-irr's version rounds via round32).
fn s_color_get_interpolated_trunc(self_color: SColor, other: SColor, d: f32) -> SColor {
	let inv = 1.0f32 - d;
	let a = (self_color.get_alpha() as f32) * inv + (other.get_alpha() as f32) * d;
	let r = (self_color.get_red() as f32) * inv + (other.get_red() as f32) * d;
	let g = (self_color.get_green() as f32) * inv + (other.get_green() as f32) * d;
	let b = (self_color.get_blue() as f32) * inv + (other.get_blue() as f32) * d;
	SColor::argb(a as u32, r as u32, g as u32, b as u32)
}

/// compat-shim `parse_color_string`: hex-only (`#RRGGBBAA` / `#RRGGBB` and
/// the short `#RGBA` / `#RGB` forms), delegating to luanti-util.
pub(crate) fn parse_hex_color_string(value: &str, default_alpha: u8) -> Option<SColor> {
	if !value.starts_with('#') {
		return None;
	}
	luanti_util::string::parse_color_string(value, default_alpha)
		.map(SColor::from_u32)
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct DigParams {
	pub diggable: bool,
	// Digging time in seconds
	pub time: f32,
	// Caused wear
	pub wear: u32, // u32 because wear could be 65536 (single-use tool)
	pub main_group: String,
}

impl DigParams {
	pub fn new(diggable: bool, time: f32, wear: u32, main_group: &str) -> Self {
		DigParams {
			diggable,
			time,
			wear,
			main_group: main_group.to_string(),
		}
	}
}

pub fn calculate_result_wear(uses: u32, initial_wear: u16) -> u32 {
	if uses == 0 {
		// Trivial case: Infinite uses
		return 0;
	}
	/* Finite uses. The "wear range" is partitioned into blocks:
	a normal block is floor(65536 / uses), an oversized block is
	a normal block plus 1. See the C++ source for the full rationale. */
	let wear_normal: u32 = 65536 / uses;
	// Will be non-zero if its not evenly divisible
	let blocks_oversize: u16 = (65536 % uses) as u16;
	// Whether to add one extra wear point in case of oversized wear.
	let mut wear_extra: u16 = 0;
	if blocks_oversize > 0 {
		let blocks_normal = uses - blocks_oversize as u32;
		let wear_extra_at: u16 = (blocks_normal * wear_normal) as u16;
		if initial_wear >= wear_extra_at {
			wear_extra = 1;
		}
	}
	wear_normal + wear_extra as u32
}

pub fn get_dig_params(groups: &ItemGroupList, tp: &ToolCapabilities, initial_wear: u16) -> DigParams {
	// Group dig_immediate defaults to fixed time and no wear
	if !tp.groupcaps.contains_key("dig_immediate") {
		match itemgroup_get(groups, "dig_immediate") {
			2 => return DigParams::new(true, 0.5, 0, "dig_immediate"),
			3 => return DigParams::new(true, 0.0, 0, "dig_immediate"),
			_ => {}
		}
	}

	// Values to be returned (with a bit of conversion)
	let mut result_diggable = false;
	let mut result_time = 0.0f32;
	let mut result_wear = 0u32;
	let mut result_main_group = String::new();

	let level = itemgroup_get(groups, "level");
	for (groupname, cap) in &tp.groupcaps {
		let leveldiff = cap.maxlevel - level;
		if leveldiff < 0 {
			continue;
		}

		let rating = itemgroup_get(groups, groupname);
		let time_o = cap.get_time(rating);
		let mut time = match time_o {
			Some(t) => t,
			None => continue,
		};

		if leveldiff > 1 {
			time /= leveldiff as f32;
		}

		if !result_diggable || time < result_time {
			result_time = time;
			result_diggable = true;
			// The actual number of uses increases exponentially with
			// leveldiff. If the levels are equal, real_uses equals cap.uses.
			let real_uses = ((cap.uses as f64) * (3.0f64).powi(leveldiff)).min(u16::MAX as f64) as u32;
			result_wear = calculate_result_wear(real_uses, initial_wear);
			result_main_group = groupname.clone();
		}
	}

	DigParams::new(result_diggable, result_time, result_wear, &result_main_group)
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct HitParams {
	pub hp: i32,
	// Caused wear
	pub wear: u32, // u32 because wear could be 65536 (single-use weapon)
}

impl HitParams {
	pub fn new(hp: i32, wear: u32) -> Self {
		HitParams { hp, wear }
	}
}

pub fn get_hit_params(
	armor_groups: &ItemGroupList,
	tp: &ToolCapabilities,
	time_from_last_punch: f32,
	initial_wear: u16,
) -> HitParams {
	let mut damage: i32 = 0;
	let mut result_wear = 0.0f32;
	let punch_interval_multiplier =
		rangelim(time_from_last_punch / tp.full_punch_interval, 0.0, 1.0);

	for damage_group in &tp.damage_groups {
		let armor = itemgroup_get(armor_groups, damage_group.0);
		// C++: damage += <double expression>; truncates toward zero on each
		// addition.
		let addend = *damage_group.1 as f32 * punch_interval_multiplier * armor as f32 / 100.0;
		damage += addend as i32;
	}

	if tp.punch_attack_uses > 0 {
		result_wear = calculate_result_wear(tp.punch_attack_uses as u32, initial_wear) as f32;
		result_wear *= punch_interval_multiplier;
	}
	// Keep damage in sane bounds for simplicity
	damage = rangelim(damage, -65535, 65535);

	let wear_i = result_wear as u32;
	HitParams::new(damage, wear_i)
}

pub fn get_hit_params_full(armor_groups: &ItemGroupList, tp: &ToolCapabilities) -> HitParams {
	get_hit_params(armor_groups, tp, 1000000.0, 0)
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct PunchDamageResult {
	pub did_punch: bool,
	pub damage: i32,
	pub wear: i32,
}

pub fn get_punch_damage(
	armor_groups: &ItemGroupList,
	toolcap: &ToolCapabilities,
	punchitem: Option<&ItemStack>,
	time_from_last_punch: f32,
	// upstream declares this parameter but never uses it (it forwards
	// punchitem->wear instead)
	_initial_wear: u16,
) -> PunchDamageResult {
	let mut do_hit = true;
	if do_hit {
		if let Some(punchitem) = punchitem {
			// FIXME: punch_operable is supposed to apply to "non-tool" items
			// too. We don't have the itemdef available here to check.
			if itemgroup_get(armor_groups, "punch_operable") != 0 && punchitem.name.is_empty() {
				do_hit = false;
			}
		}
	}

	if do_hit && itemgroup_get(armor_groups, "immortal") != 0 {
		do_hit = false;
	}

	let mut result = PunchDamageResult::default();
	if do_hit {
		let hitparams = get_hit_params(
			armor_groups,
			toolcap,
			time_from_last_punch,
			punchitem.map(|i| i.wear).unwrap_or(0),
		);
		result.did_punch = true;
		result.wear = hitparams.wear as i32;
		result.damage = hitparams.hp;
	}

	result
}

pub fn get_tool_range(
	wielded_item: &ItemStack,
	hand_item: &ItemStack,
	itemdef_manager: &ItemDefManager,
) -> f32 {
	let wielded_meta_range = wielded_item.metadata.get_string("range");
	let hand_meta_range = hand_item.metadata.get_string("range");

	let mut max_d = if wielded_meta_range.is_empty() {
		wielded_item.get_definition(itemdef_manager).range
	} else {
		wielded_meta_range.parse::<f32>().unwrap_or(0.0)
	};
	let max_d_hand = if hand_meta_range.is_empty() {
		hand_item.get_definition(itemdef_manager).range
	} else {
		hand_meta_range.parse::<f32>().unwrap_or(0.0)
	};

	if max_d < 0.0 && max_d_hand >= 0.0 {
		max_d = max_d_hand;
	} else if max_d < 0.0 {
		max_d = 4.0;
	}

	max_d
}
