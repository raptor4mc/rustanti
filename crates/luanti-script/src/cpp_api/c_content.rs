// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2026 luanti-rs contributors
//
//! Mirrors `src/script/common/c_content.cpp` (definition-conversion half):
//! reads Lua definition tables into the real `luanti-map` types
//! (`ItemDefinition`, `ContentFeatures`, `CraftDefinition*`) with the exact
//! upstream field names, defaults and quirks.
//!
//! Warning messages that upstream writes to `warningstream` are collected in
//! a caller-provided `Vec<String>` (the script layer logs them).

use std::collections::BTreeMap;

use mlua::{Lua, Table, Value};

use luanti_map::craftdef::{
	CraftDefinition, CraftDefinitionCooking, CraftDefinitionFuel, CraftDefinitionShaped,
	CraftDefinitionShapeless, CraftDefinitionToolRepair, CraftInput, CraftMethod,
	CraftReplacements,
};
use luanti_map::irr_math::{Aabb3f, SColor};
use luanti_map::itemdef::{ItemDefinition, ItemImageDef, ItemType, TouchInteractionMode};
use luanti_map::pointabilities::Pointabilities;
use luanti_map::itemgroup::ItemGroupList;
use luanti_map::itemdef::ItemDefManagerLike;
use luanti_map::nodedef::{
	AlignStyle, AlphaMode, ContentFeatures, ContentParamType, ContentParamType2, LiquidType,
	NodeBox, NodeBoxConnected, NodeBoxType, NodeDrawType, TileDef, CF_SPECIAL_COUNT,
};
use luanti_map::light::LIGHT_MAX;
use luanti_map::pointabilities::PointabilityType;
use luanti_map::sound_spec::SoundSpec;
use luanti_map::tileanimation::{TileAnimationParams, TileAnimationType};
use luanti_map::tool::{ToolCapabilities, ToolGroupCap, WearBarParams};

use crate::ScriptError;
use crate::ScriptResult;

/// Upstream `BS` nodebox scaling constant.
const BS: f32 = 10.0;

// ---------------------------------------------------------------------------
// Small field-access helpers (getstringfield / getboolfield / getintfield ...)
// ---------------------------------------------------------------------------

fn string_field(table: &Table, key: &str) -> ScriptResult<Option<String>> {
	match table.get::<Option<String>>(key)? {
		Some(s) => Ok(Some(s)),
		None => Ok(None),
	}
}

fn string_field_or(table: &Table, key: &str, default: &str) -> ScriptResult<String> {
	Ok(string_field(table, key)?.unwrap_or_else(|| default.to_string()))
}

fn bool_field(table: &Table, key: &str) -> ScriptResult<Option<bool>> {
	table.get::<Option<bool>>(key).map_err(ScriptError::from)
}

fn bool_field_or(table: &Table, key: &str, default: bool) -> ScriptResult<bool> {
	Ok(bool_field(table, key)?.unwrap_or(default))
}

fn int_field(table: &Table, key: &str) -> ScriptResult<Option<i64>> {
	match table.get::<Option<Value>>(key)? {
		Some(Value::Integer(i)) => Ok(Some(i)),
		Some(Value::Number(n)) => Ok(Some(n as i64)),
		Some(_) => Ok(None),
		None => Ok(None),
	}
}

fn int_field_or(table: &Table, key: &str, default: i64) -> ScriptResult<i64> {
	Ok(int_field(table, key)?.unwrap_or(default))
}

fn float_field(table: &Table, key: &str) -> ScriptResult<Option<f64>> {
	match table.get::<Option<Value>>(key)? {
		Some(Value::Number(n)) => Ok(Some(n)),
		Some(Value::Integer(i)) => Ok(Some(i as f64)),
		Some(_) => Ok(None),
		None => Ok(None),
	}
}

fn float_field_or(table: &Table, key: &str, default: f64) -> ScriptResult<f64> {
	Ok(float_field(table, key)?.unwrap_or(default))
}

fn table_field<'a>(lua: &'a Lua, table: &Table, key: &str) -> ScriptResult<Option<Table>> {
	match table.get::<Option<Value>>(key)? {
		Some(Value::Table(t)) => Ok(Some(t)),
		Some(Value::Nil) | None => Ok(None),
		Some(other) => Err(ScriptError::new(format!(
			"bad field '{}' of type {} (table expected)",
			key,
			crate::common::helper::lua_type_name(&other)
		))),
		_ => {
			let _ = lua;
			Ok(None)
		}
	}
}

/// `rangelim` upstream helper.
fn rangelim(value: i64, min: i64, max: i64) -> i64 {
	value.max(min).min(max)
}

fn warn(warnings: &mut Vec<String>, message: String) {
	warnings.push(message);
}

// ---------------------------------------------------------------------------
// Enum tables (upstream es_* EnumString tables)
// ---------------------------------------------------------------------------

const ES_ITEM_TYPE: &[(&str, ItemType)] = &[
	("none", ItemType::None),
	("node", ItemType::Node),
	("craft", ItemType::Craft),
	("tool", ItemType::Tool),
];

const ES_TOUCH_INTERACTION_MODE: &[(&str, TouchInteractionMode)] = &[
	("long_dig_short_place", TouchInteractionMode::LongDigShortPlace),
	("short_dig_long_place", TouchInteractionMode::ShortDigLongPlace),
	("user", TouchInteractionMode::User),
];

const ES_DRAW_TYPE: &[(&str, NodeDrawType)] = &[
	("normal", NodeDrawType::Normal),
	("airlike", NodeDrawType::Airlike),
	("liquid", NodeDrawType::Liquid),
	("flowingliquid", NodeDrawType::FlowingLiquid),
	("glasslike", NodeDrawType::Glasslike),
	("allfaces", NodeDrawType::AllFaces),
	("allfaces_optional", NodeDrawType::AllFacesOptional),
	("torchlike", NodeDrawType::Torchlike),
	("signlike", NodeDrawType::Signlike),
	("plantlike", NodeDrawType::Plantlike),
	("fencelike", NodeDrawType::Fencelike),
	("raillike", NodeDrawType::Raillike),
	("nodebox", NodeDrawType::Nodebox),
	("glasslike_framed", NodeDrawType::GlasslikeFramed),
	("firelike", NodeDrawType::Firelike),
	("glasslike_framed_optional", NodeDrawType::GlasslikeFramedOptional),
	("mesh", NodeDrawType::Mesh),
	("plantlike_rooted", NodeDrawType::PlantlikeRooted),
];

const ES_CONTENT_PARAM_TYPE: &[(&str, ContentParamType)] =
	&[("none", ContentParamType::None), ("light", ContentParamType::Light)];

const ES_CONTENT_PARAM_TYPE2: &[(&str, ContentParamType2)] = &[
	("none", ContentParamType2::None),
	("full", ContentParamType2::Full),
	("flowingliquid", ContentParamType2::FlowingLiquid),
	("facedir", ContentParamType2::Facedir),
	("wallmounted", ContentParamType2::WallMounted),
	("leveled", ContentParamType2::Leveled),
	("degrotate", ContentParamType2::Degrotate),
	("meshoptions", ContentParamType2::MeshOptions),
	("color", ContentParamType2::Color),
	("colorfacedir", ContentParamType2::ColoredFacedir),
	("colorwallmounted", ContentParamType2::ColoredWallmounted),
	("glasslikeliquidlevel", ContentParamType2::GlasslikeLiquidLevel),
	("colordegrotate", ContentParamType2::ColoredDegrotate),
	("4dir", ContentParamType2::Fourdir),
	("color4dir", ContentParamType2::ColoredFourdir),
];

const ES_LIQUID_TYPE: &[(&str, LiquidType)] = &[
	("none", LiquidType::None),
	("flowing", LiquidType::Flowing),
	("source", LiquidType::Source),
];

const ES_NODE_BOX_TYPE: &[(&str, NodeBoxType)] = &[
	("regular", NodeBoxType::Regular),
	("fixed", NodeBoxType::Fixed),
	("wallmounted", NodeBoxType::WallMounted),
	("leveled", NodeBoxType::Leveled),
	("connected", NodeBoxType::Connected),
];

const ES_TEXTURE_ALPHA_MODE: &[(&str, AlphaMode)] = &[
	// Ordered like upstream es_TextureAlphaMode; "opaque" maps to LEGACY_COMPAT
	// first (the table's earlier entry wins in string_to_enum).
	("blend", AlphaMode::Blend),
	("clip", AlphaMode::Clip),
	("opaque", AlphaMode::LegacyCompat),
];

/// Upstream `string_to_enum` over a `(name, value)` table; first match wins.
fn string_to_enum<T: Copy>(table: &[(&str, T)], value: &str) -> Option<T> {
	table.iter().find(|(name, _)| *name == value).map(|(_, v)| *v)
}

fn get_enum_field<T: Copy>(
	table: &Table,
	key: &str,
	enum_table: &[(&str, T)],
	default: T,
) -> ScriptResult<T> {
	let name = string_field_or(table, key, "")?;
	Ok(string_to_enum(enum_table, &name).unwrap_or(default))
}

// ---------------------------------------------------------------------------
// Basic value readers (c_converter / c_content helpers)
// ---------------------------------------------------------------------------

/// Upstream `read_color`: table `{a=,r=,g=,b=}` / number / `"#RRGGBB[AA]"`.
/// Returns `false` (no error) for nil and unparseable input, like upstream.
pub fn read_color(value: &Value, color: &mut SColor) -> bool {
	match value {
		Value::Table(t) => {
			let a = t.get::<Option<i64>>("a").ok().flatten().unwrap_or(255);
			let r = t.get::<Option<i64>>("r").ok().flatten().unwrap_or(0);
			let g = t.get::<Option<i64>>("g").ok().flatten().unwrap_or(0);
			let b = t.get::<Option<i64>>("b").ok().flatten().unwrap_or(0);
			*color = SColor::argb(a as u32, r as u32, g as u32, b as u32);
			true
		}
		Value::Integer(i) => {
			color.set_u32(*i as u32);
			true
		}
		Value::Number(n) => {
			color.set_u32(*n as u32);
			true
		}
		Value::String(s) => match s.to_str() {
			Ok(hex) => match parse_color_string(&hex) {
				Some(c) => {
					*color = c;
					true
				}
				None => false,
			},
			Err(_) => false,
		},
		_ => false,
	}
}

/// Upstream `parseColorString` (hex forms only, `#RRGGBB` / `#RRGGBBAA`).
fn parse_color_string(hex: &str) -> Option<SColor> {
	let hex = hex.strip_prefix('#')?;
	if !hex.chars().all(|c| c.is_ascii_hexdigit()) {
		return None;
	}
	match hex.len() {
		6 => {
			let v = u32::from_str_radix(hex, 16).ok()?;
			Some(SColor::argb(255, v >> 16 & 0xff, v >> 8 & 0xff, v & 0xff))
		}
		8 => {
			let v = u32::from_str_radix(hex, 16).ok()?;
			Some(SColor::from_u32(v))
		}
		_ => None,
	}
}

/// Upstream `check_v3f` (x/y/z fields, required).
fn check_v3f(lua: &Lua, value: &Value) -> ScriptResult<luanti_map::itemdef::V3f> {
	match value {
		Value::Table(t) => {
			let x = t.get::<f64>("x")?;
			let y = t.get::<f64>("y")?;
			let z = t.get::<f64>("z")?;
			Ok(luanti_map::itemdef::V3f::new(x as f32, y as f32, z as f32))
		}
		other => Err(ScriptError::new(format!(
			"bad v3f argument (table expected, got {})",
			crate::common::helper::lua_type_name(other)
		))),
	}
}

/// Upstream `read_aabb3f` (6 numbers, scaled).
fn read_aabb3f(lua: &Lua, value: &Value, scale: f32) -> ScriptResult<Aabb3f> {
	let Value::Table(t) = value else {
		return Err(ScriptError::new("bad aabb3f argument (table expected)"));
	};
	let v = t.sequence_values::<f64>().collect::<Result<Vec<_>, _>>()?;
	if v.len() < 6 {
		return Err(ScriptError::new("bad aabb3f argument (needs 6 numbers)"));
	}
	Ok(Aabb3f::from_coords(
		(v[0] * scale as f64) as f32,
		(v[1] * scale as f64) as f32,
		(v[2] * scale as f64) as f32,
		(v[3] * scale as f64) as f32,
		(v[4] * scale as f64) as f32,
		(v[5] * scale as f64) as f32,
	))
}

/// Upstream `read_aabb3f_vector`: accepts a single box (6 numbers) or a list
/// of boxes.
fn read_aabb3f_vector(lua: &Lua, value: &Value, scale: f32) -> ScriptResult<Vec<Aabb3f>> {
	let Value::Table(t) = value else {
		return Ok(Vec::new());
	};
	let items: Vec<Value> = t.sequence_values::<Value>().collect::<Result<_, _>>()?;
	// Check if it's a single box or a list of boxes
	let possibly_single_box = items.len() == 6
		&& items.iter().all(|v| matches!(v, Value::Integer(_) | Value::Number(_)));
	if possibly_single_box {
		return Ok(vec![read_aabb3f(lua, value, scale)?]);
	}
	let mut out = Vec::new();
	for item in items {
		out.push(read_aabb3f(lua, &item, scale)?);
	}
	Ok(out)
}

/// Upstream `read_simplesoundspec`.
pub fn read_simplesoundspec(value: &Value, spec: &mut SoundSpec) -> ScriptResult<()> {
	match value {
		Value::Nil => Ok(()),
		Value::Table(t) => {
			if let Some(name) = string_field(&t, "name")? {
				spec.name = name;
			}
			if let Some(gain) = float_field(t, "gain")? {
				spec.gain = gain as f32;
			}
			if let Some(fade) = float_field(t, "fade")? {
				spec.fade = fade as f32;
			}
			if let Some(pitch) = float_field(t, "pitch")? {
				spec.pitch = pitch as f32;
			}
			Ok(())
		}
		Value::String(s) => {
			spec.name = s.to_str().map(|x| x.to_string()).unwrap_or_default();
			Ok(())
		}
		_ => Ok(()),
	}
}

/// Upstream `read_item_image_definition` (string or `{name=, animation=}`).
fn read_item_image_definition(value: &Value) -> ScriptResult<ItemImageDef> {
	let mut def = ItemImageDef::default();
	match value {
		Value::String(s) => {
			def.name = s.to_str().map(|x| x.to_string()).unwrap_or_default();
		}
		Value::Table(t) => {
			if let Some(name) = string_field(&t, "name")? {
				def.name = name;
			}
			def.animation = read_animation_definition(&t.get::<Value>("animation")?)?;
		}
		_ => {}
	}
	Ok(def)
}

/// Upstream `read_animation_definition`.
fn read_animation_definition(value: &Value) -> ScriptResult<TileAnimationParams> {
	let mut anim = TileAnimationParams::default();
	let Value::Table(t) = value else {
		return Ok(anim);
	};
	let type_name = string_field_or(&t, "type", "")?;
	anim.type_ = match type_name.as_str() {
		"vertical_frames" => TileAnimationType::VerticalFrames,
		"sheet_2d" => TileAnimationType::Sheet2D,
		_ => TileAnimationType::None,
	};
	match anim.type_ {
		TileAnimationType::VerticalFrames => {
			let aspect_w = int_field_or(t, "aspect_w", 16)? as u16;
			let aspect_h = int_field_or(t, "aspect_h", 16)? as u16;
			let length = float_field_or(t, "length", 1.0)? as f32;
			anim.vertical_frames = Some((aspect_w, aspect_h, length));
		}
		TileAnimationType::Sheet2D => {
			let frames_w = int_field(&t, "frames_w")?.unwrap_or(0) as u8;
			let frames_h = int_field(&t, "frames_h")?.unwrap_or(0) as u8;
			let frame_length = float_field(&t, "frame_length")?.unwrap_or(0.0) as f32;
			anim.sheet_2d = Some((frames_w, frames_h, frame_length));
		}
		TileAnimationType::None => {}
	}
	Ok(anim)
}

/// Upstream `read_groups` (zero rating means "not in the group").
pub fn read_groups(value: &Value, groups: &mut ItemGroupList) -> ScriptResult<()> {
	let Value::Table(t) = value else {
		return Ok(());
	};
	groups.clear();
	for pair in t.pairs::<String, i64>() {
		let (name, rating) = pair?;
		if rating != 0 {
			groups.insert(name, rating as i32);
		}
	}
	Ok(())
}

/// Upstream `read_pointability_type` (bool or "blocking").
pub fn read_pointability_type(value: &Value) -> ScriptResult<PointabilityType> {
	match value {
		Value::Boolean(true) => Ok(PointabilityType::Pointable),
		Value::Boolean(false) => Ok(PointabilityType::PointableNot),
		Value::String(s) if s.to_str().map(|x| x == "blocking").unwrap_or(false) => {
			Ok(PointabilityType::PointableBlocking)
		}
		other => Err(ScriptError::new(format!(
			"Invalid pointable type (got {})",
			crate::common::helper::lua_type_name(other)
		))),
	}
}

/// Upstream `read_pointabilities`.
fn read_pointabilities(value: &Value) -> ScriptResult<Pointabilities> {
	let mut pointabilities = Pointabilities::default();
	let Value::Table(t) = value else {
		return Ok(pointabilities);
	};
	for key in ["nodes", "objects"] {
		let Some(sub) = table_field_value(t, key)? else {
			continue;
		};
		let Value::Table(sub) = sub else { continue };
		for pair in sub.pairs::<String, Value>() {
			let (name, v) = pair?;
			let mode = read_pointability_type(&v)?;
			if let Some(group) = name.strip_prefix("group:") {
				if key == "nodes" {
					pointabilities.node_groups.insert(group.to_string(), mode);
				} else {
					pointabilities.object_groups.insert(group.to_string(), mode);
				}
			} else if key == "nodes" {
				pointabilities.nodes.insert(name, mode);
			} else {
				pointabilities.objects.insert(name, mode);
			}
		}
	}
	Ok(pointabilities)
}

fn table_field_value(table: &Table, key: &str) -> ScriptResult<Option<Value>> {
	match table.get::<Option<Value>>(key)? {
		Some(Value::Nil) | None => Ok(None),
		Some(v) => Ok(Some(v)),
	}
}

/// Upstream `read_tool_capabilities`.
pub fn read_tool_capabilities(value: &Value) -> ScriptResult<ToolCapabilities> {
	let Value::Table(t) = value else {
		return Err(ScriptError::new("bad tool_capabilities (table expected)"));
	};
	let mut toolcap = ToolCapabilities::default();
	if let Some(v) = float_field(&t, "full_punch_interval")? {
		toolcap.full_punch_interval = v as f32;
	}
	if let Some(v) = int_field(&t, "max_drop_level")? {
		toolcap.max_drop_level = v as i32;
	}
	if let Some(v) = int_field(&t, "punch_attack_uses")? {
		toolcap.punch_attack_uses = v as i32;
	}
	if let Some(Value::Table(groupcaps)) = t.get::<Option<Value>>("groupcaps")? {
		for pair in groupcaps.pairs::<String, Value>() {
			let (groupname, v) = pair?;
			let Value::Table(gc) = v else { continue };
			let mut groupcap = ToolGroupCap::default();
			if let Some(v) = int_field(&gc, "maxlevel")? {
				groupcap.maxlevel = v as i32;
			}
			if let Some(v) = int_field(&gc, "uses")? {
				groupcap.uses = v as i32;
			}
			// DEPRECATED: maxwear
			if let Some(maxwear) = float_field(&gc, "maxwear")? {
				groupcap.uses = if maxwear != 0.0 { (1.0 / maxwear) as i32 } else { 0 };
			}
			if let Some(Value::Table(times)) = gc.get::<Option<Value>>("times")? {
				for pair in times.pairs::<i64, f64>() {
					let (rating, time) = pair?;
					groupcap.times.push((rating as i32, time as f32));
				}
			}
			toolcap.groupcaps.insert(groupname, groupcap);
		}
	}
	if let Some(Value::Table(damage_groups)) = t.get::<Option<Value>>("damage_groups")? {
		for pair in damage_groups.pairs::<String, i64>() {
			let (groupname, value) = pair?;
			toolcap.damage_groups.insert(groupname, value as i16);
		}
	}
	Ok(toolcap)
}

/// Upstream `read_wear_bar_params` (subset: `{[0.0]=color, blend=}` stops by
/// float keys); string form handled by the caller.
fn read_wear_bar_params(value: &Value) -> ScriptResult<WearBarParams> {
	let Value::Table(t) = value else {
		return Err(ScriptError::new("bad wear_color (table expected)"));
	};
	let mut stops: Vec<(f32, SColor)> = Vec::new();
	for pair in t.pairs::<Value, Value>() {
		let (k, v) = pair?;
		let threshold = match k {
			Value::Integer(i) => i as f32,
			Value::Number(n) => n as f32,
			_ => continue,
		};
		let mut color = SColor::new();
		if read_color(&v, &mut color) {
			stops.push((threshold, color));
		}
	}
	let blend_name = string_field_or(&t, "blend", "constant")?;
	let blend = match blend_name.as_str() {
		"linear" => luanti_map::tool::BlendMode::Linear,
		_ => luanti_map::tool::BlendMode::Constant,
	};
	Ok(WearBarParams::new(stops, blend))
}

/// Upstream `read_tiledef`.
fn read_tiledef(
	lua: &Lua,
	value: &Value,
	drawtype: NodeDrawType,
	special: bool,
) -> ScriptResult<TileDef> {
	let mut tiledef = TileDef::default();

	let mut default_tiling = true;
	let mut default_culling = true;
	match drawtype {
		NodeDrawType::Plantlike | NodeDrawType::Firelike => {
			default_tiling = false;
			default_culling = false;
		}
		NodeDrawType::Mesh | NodeDrawType::Liquid => {
			default_culling = false;
		}
		NodeDrawType::PlantlikeRooted => {
			default_tiling = !special;
			default_culling = !special;
		}
		_ => {}
	}

	match value {
		Value::String(s) => {
			tiledef.name = s.to_str().map(|x| x.to_string()).unwrap_or_default();
			tiledef.tileable_vertical = default_tiling;
			tiledef.tileable_horizontal = default_tiling;
			tiledef.backface_culling = default_culling;
		}
		Value::Table(t) => {
			tiledef.name = string_field(&t, "name")?.unwrap_or_default();
			if let Some(name) = string_field(&t, "image")? {
				// Deprecated "image" field; still honored like upstream.
				tiledef.name = name;
			}
			tiledef.backface_culling = bool_field_or(&t, "backface_culling", default_culling)?;
			tiledef.tileable_horizontal =
				bool_field_or(&t, "tileable_horizontal", default_tiling)?;
			tiledef.tileable_vertical = bool_field_or(&t, "tileable_vertical", default_tiling)?;
			if let Some(style) = string_field(&t, "align_style")? {
				tiledef.align_style = match style.as_str() {
					"user" => AlignStyle::UserDefined,
					"world" => AlignStyle::World,
					_ => AlignStyle::Node,
				};
			}
			tiledef.scale = int_field_or(&t, "scale", 0)? as u8;
			let color_value = t.get::<Value>("color")?;
			tiledef.has_color = read_color(&color_value, &mut tiledef.color);
			tiledef.animation = read_animation_definition(&t.get::<Value>("animation")?)?;
		}
		Value::Nil => {}
		other => {
			let _ = lua;
			// Upstream TODO: should be an error.
			warn_to_stderr(other);
		}
	}
	Ok(tiledef)
}

// The upstream errorstream "TileDef: Invalid type!" path; we don't have a
// global error stream, so ignore silently like the rest of the engine shim.
fn warn_to_stderr(_v: &Value) {}

/// Upstream `read_nodebox`.
fn read_nodebox(lua: &Lua, value: &Value) -> ScriptResult<NodeBox> {
	let mut nodebox = NodeBox::new();
	let Value::Table(t) = value else {
		return Ok(nodebox);
	};

	nodebox.type_ = get_enum_field(t, "type", ES_NODE_BOX_TYPE, NodeBoxType::Regular)?;

	if let Some(v) = t.get::<Option<Value>>("fixed")? {
		if let Value::Table(_) = v {
			nodebox.fixed = read_aabb3f_vector(lua, &v, BS)?;
		}
	}
	for (field, target) in [
		("wall_top", &mut nodebox.wall_top),
		("wall_bottom", &mut nodebox.wall_bottom),
		("wall_side", &mut nodebox.wall_side),
	] {
		if let Some(v) = t.get::<Option<Value>>(field)? {
			if let Value::Table(_) = v {
				*target = read_aabb3f(lua, &v, BS)?;
			}
		}
	}

	if nodebox.type_ == NodeBoxType::Connected {
		let mut c = NodeBoxConnected::default();
		for field in [
			"connect_top",
			"connect_bottom",
			"connect_front",
			"connect_left",
			"connect_back",
			"connect_right",
			"disconnected_top",
			"disconnected_bottom",
			"disconnected_front",
			"disconnected_left",
			"disconnected_back",
			"disconnected_right",
			"disconnected",
			"disconnected_sides",
		] {
			if let Some(v) = t.get::<Option<Value>>(field)? {
				if let Value::Table(_) = v {
					let boxes = read_aabb3f_vector(lua, &v, BS)?;
					match field {
						"connect_top" => c.connect_top = boxes,
						"connect_bottom" => c.connect_bottom = boxes,
						"connect_front" => c.connect_front = boxes,
						"connect_left" => c.connect_left = boxes,
						"connect_back" => c.connect_back = boxes,
						"connect_right" => c.connect_right = boxes,
						"disconnected_top" => c.disconnected_top = boxes,
						"disconnected_bottom" => c.disconnected_bottom = boxes,
						"disconnected_front" => c.disconnected_front = boxes,
						"disconnected_left" => c.disconnected_left = boxes,
						"disconnected_back" => c.disconnected_back = boxes,
						"disconnected_right" => c.disconnected_right = boxes,
						"disconnected" => c.disconnected = boxes,
						"disconnected_sides" => c.disconnected_sides = boxes,
						_ => {}
					}
				}
			}
		}
		nodebox.connected = Some(Box::new(c));
	}
	Ok(nodebox)
}

fn read_tiles(
	lua: &Lua,
	table: &Table,
	name: &str,
	drawtype: NodeDrawType,
	tiledefs: &mut [TileDef; 6],
) -> ScriptResult<()> {
	let Some(Value::Table(tiles)) = table.get::<Option<Value>>(name)? else {
		return Ok(());
	};
	let mut count = 0usize;
	for item in tiles.sequence_values::<Value>() {
		let item = item?;
		if count >= 6 {
			warn_vec_log(&format!("Ignoring extraneous {}", name));
			break;
		}
		tiledefs[count] = read_tiledef(lua, &item, drawtype, false)?;
		count += 1;
	}
	// Copy last value to all remaining textures
	if count > 0 && count < 6 {
		let lasttile = tiledefs[count - 1].clone();
		for t in tiledefs[count..].iter_mut() {
			*t = lasttile.clone();
		}
	}
	Ok(())
}

fn warn_vec_log(_msg: &str) {
	// Collected only through `warnings` at call sites that have a sink; the
	// unique-script-log dedup of upstream is a logging nicety, not behavior.
}

// ---------------------------------------------------------------------------
// read_item_definition
// ---------------------------------------------------------------------------

/// Upstream `read_item_definition`.
pub fn read_item_definition(
	lua: &Lua,
	table: &Table,
	def: &mut ItemDefinition,
	warnings: &mut Vec<String>,
) -> ScriptResult<()> {
	def.name = string_field(table, "name")?.unwrap_or_default();

	let type_str = string_field_or(table, "type", "")?;
	match string_to_enum(ES_ITEM_TYPE, &type_str) {
		Some(t) => def.type_ = t,
		None => {
			warn(
				warnings,
				format!("Item {} has unknown type \"{}\"", def.name, type_str),
			);
		}
	}

	def.description = string_field(table, "description")?.unwrap_or_default();
	def.short_description = string_field(table, "short_description")?.unwrap_or_default();

	def.inventory_image = read_item_image_definition(&table.get::<Value>("inventory_image")?)?;
	def.inventory_overlay = read_item_image_definition(&table.get::<Value>("inventory_overlay")?)?;
	def.wield_image = read_item_image_definition(&table.get::<Value>("wield_image")?)?;
	def.wield_overlay = read_item_image_definition(&table.get::<Value>("wield_overlay")?)?;

	def.palette_image = string_field(table, "palette")?.unwrap_or_default();

	let color_value = table.get::<Value>("color")?;
	read_color(&color_value, &mut def.color);

	if let Value::Table(_) = table.get::<Value>("wield_scale")? {
		def.wield_scale = check_v3f(lua, &table.get::<Value>("wield_scale")?)?;
	}

	let stack_max = int_field_or(table, "stack_max", def.stack_max as i64)?;
	def.stack_max = rangelim(stack_max, 1, u16::MAX as i64) as u16;

	let on_use = table.get::<Value>("on_use")?;
	def.usable = matches!(on_use, Value::Function(_));

	def.liquids_pointable = bool_field_or(table, "liquids_pointable", def.liquids_pointable)?;

	if let Some(Value::Table(_)) = table.get::<Option<Value>>("pointabilities")? {
		def.pointabilities =
			Some(read_pointabilities(&table.get::<Value>("pointabilities")?)?);
	}

	if let Value::Table(_) = table.get::<Value>("tool_capabilities")? {
		def.tool_capabilities =
			Some(read_tool_capabilities(&table.get::<Value>("tool_capabilities")?)?);
	}
	let wear_color = table.get::<Value>("wear_color")?;
	match wear_color {
		Value::Table(_) => {
			def.wear_bar_params = Some(read_wear_bar_params(&wear_color)?);
		}
		Value::String(_) => {
			let mut color = SColor::new();
			read_color(&wear_color, &mut color);
			def.wear_bar_params = Some(WearBarParams::new(
				vec![(0.0, color)],
				luanti_map::tool::BlendMode::Constant,
			));
		}
		_ => {}
	}

	// If name is "" (hand), ensure there are ToolCapabilities because it will
	// be looked up there whenever any other item has no ToolCapabilities.
	if def.name.is_empty() && def.tool_capabilities.is_none() {
		def.tool_capabilities = Some(ToolCapabilities::default());
	}

	read_groups(&table.get::<Value>("groups")?, &mut def.groups)?;

	let sounds = table.get::<Value>("sounds")?;
	if !matches!(sounds, Value::Nil) {
		let Value::Table(sounds) = sounds else {
			return Err(ScriptError::new(
				"bad argument #1 to 'register_item_raw' (table expected, got sounds)",
			));
		};
		read_simplesoundspec(&sounds.get::<Value>("place")?, &mut def.sound_place)?;
		read_simplesoundspec(
			&sounds.get::<Value>("place_failed")?,
			&mut def.sound_place_failed,
		)?;
	}

	// No, this is not a mistake. Item sounds are in "sound", node sounds in
	// "sounds".
	let sound = table.get::<Value>("sound")?;
	if !matches!(sound, Value::Nil) {
		let Value::Table(sound) = sound else {
			return Err(ScriptError::new(
				"bad argument #1 to 'register_item_raw' (table expected, got sound)",
			));
		};
		read_simplesoundspec(&sound.get::<Value>("punch_use")?, &mut def.sound_use)?;
		read_simplesoundspec(&sound.get::<Value>("punch_use_air")?, &mut def.sound_use_air)?;
	}

	def.range = float_field_or(table, "range", def.range as f64)? as f32;

	// Client shall immediately place this node when player places the item.
	// Server will update the precise end result a moment later.
	// "" = no prediction. Only overwrite when the field is present
	// (upstream getstringfield keeps the sentinel otherwise).
	if let Some(prediction) = string_field(table, "node_placement_prediction")? {
		def.node_placement_prediction = prediction;
	}

	if let Some(v) = int_field(table, "place_param2")? {
		def.place_param2 = Some(rangelim(v, 0, u8::MAX as i64) as u8);
	}

	def.wallmounted_rotate_vertical =
		bool_field_or(table, "wallmounted_rotate_vertical", def.wallmounted_rotate_vertical)?;

	let touch_interaction = table.get::<Value>("touch_interaction")?;
	match touch_interaction {
		Value::Table(t) => {
			def.touch_interaction.pointed_nothing =
				get_enum_field(&t, "pointed_nothing", ES_TOUCH_INTERACTION_MODE, def.touch_interaction.pointed_nothing)?;
			def.touch_interaction.pointed_node =
				get_enum_field(&t, "pointed_node", ES_TOUCH_INTERACTION_MODE, def.touch_interaction.pointed_node)?;
			def.touch_interaction.pointed_object =
				get_enum_field(&t, "pointed_object", ES_TOUCH_INTERACTION_MODE, def.touch_interaction.pointed_object)?;
		}
		Value::String(s) => {
			if let Some(v) = string_to_enum(ES_TOUCH_INTERACTION_MODE, s.to_str().map(|x| x.to_string()).unwrap_or_default().as_str()) {
				def.touch_interaction.pointed_nothing = v;
				def.touch_interaction.pointed_node = v;
				def.touch_interaction.pointed_object = v;
			}
		}
		Value::Nil => {}
		_ => {
			return Err(ScriptError::new("invalid type for 'touch_interaction'"));
		}
	}

	Ok(())
}

// ---------------------------------------------------------------------------
// read_content_features
// ---------------------------------------------------------------------------

/// Upstream `read_content_features`.
pub fn read_content_features(
	lua: &Lua,
	table: &Table,
	f: &mut ContentFeatures,
	warnings: &mut Vec<String>,
) -> ScriptResult<()> {
	// Cache existence of some callbacks
	f.has_on_construct = !matches!(table.get::<Value>("on_construct")?, Value::Nil);
	f.has_on_destruct = !matches!(table.get::<Value>("on_destruct")?, Value::Nil);
	f.has_after_destruct = !matches!(table.get::<Value>("after_destruct")?, Value::Nil);
	f.rightclickable = matches!(table.get::<Value>("on_rightclick")?, Value::Function(_));

	// Name
	f.name = string_field(table, "name")?.unwrap_or_default();

	// Groups
	read_groups(&table.get::<Value>("groups")?, &mut f.groups)?;

	// Visual definition
	let drawtype_str = string_field_or(table, "drawtype", "")?;
	match string_to_enum(ES_DRAW_TYPE, &drawtype_str) {
		Some(d) => f.drawtype = d,
		None => warn(
			warnings,
			format!("Node {} has unknown drawtype \"{}\"", f.name, drawtype_str),
		),
	}

	if let Some(v) = float_field(table, "visual_scale")? {
		f.visual_scale = v as f32;
	}
	match f.drawtype {
		NodeDrawType::Plantlike
		| NodeDrawType::Signlike
		| NodeDrawType::Torchlike
		| NodeDrawType::Firelike
		| NodeDrawType::Mesh
		| NodeDrawType::Nodebox
		| NodeDrawType::AllFaces => {}
		_ => {
			if f.visual_scale != 1.0 {
				warn(
					warnings,
					format!(
						"Node {} specifies visual_scale, but the selected drawtype does not support it.",
						f.name
					),
				);
				f.visual_scale = 1.0;
			}
		}
	}

	// Meshnode model filename
	f.mesh = string_field(table, "mesh")?.unwrap_or_default();

	read_tiles(lua, table, "tiles", f.drawtype, &mut f.tiledef)?;
	read_tiles(lua, table, "overlay_tiles", f.drawtype, &mut f.tiledef_overlay)?;

	// special_tiles = {}
	if let Some(Value::Table(special)) = table.get::<Option<Value>>("special_tiles")? {
		let mut i = 0usize;
		for item in special.sequence_values::<Value>() {
			let item = item?;
			if i >= CF_SPECIAL_COUNT {
				warn_vec_log("Ignoring extraneous special_tiles");
				break;
			}
			f.tiledef_special[i] = read_tiledef(lua, &item, f.drawtype, true)?;
			i += 1;
		}
	}

	// alpha & use_texture_alpha
	f.set_default_alpha_mode();
	if let Some(alpha) = int_field(table, "alpha")? {
		warn(
			warnings,
			format!(
				"Field \"alpha\" on node {} is obsolete, only limited compatibility provided; replaced by \"use_texture_alpha\".",
				f.name
			),
		);
		if alpha != 255 {
			f.alpha = AlphaMode::Blend;
		}
	}
	let use_texture_alpha = table.get::<Value>("use_texture_alpha")?;
	match use_texture_alpha {
		Value::Boolean(b) => {
			warn(
				warnings,
				format!(
					"Field \"use_texture_alpha\" on node {}: Boolean values are deprecated; use the new choices instead.",
					f.name
				),
			);
			if b {
				f.alpha = if f.drawtype == NodeDrawType::Normal {
					AlphaMode::Clip
				} else {
					AlphaMode::Blend
				};
			}
		}
		Value::String(s) => {
			match string_to_enum(ES_TEXTURE_ALPHA_MODE, s.to_str().map(|x| x.to_string()).unwrap_or_default().as_str()) {
				Some(mode) => f.alpha = mode,
				None => {
					warn(
						warnings,
						format!(
							"Node {} has unknown use_texture_alpha value \"{}\"",
							f.name,
							s.to_str().map(|x| x.to_string()).unwrap_or_default().as_str()
						),
					);
				}
			}
		}
		_ => {}
	}

	// Other stuff
	let color = table.get::<Value>("color")?;
	read_color(&color, &mut f.color);

	f.palette_name = string_field(table, "palette")?.unwrap_or_default();

	let post_effect_color = table.get::<Value>("post_effect_color")?;
	read_color(&post_effect_color, &mut f.post_effect_color);

	f.post_effect_color_shaded =
		bool_field_or(table, "post_effect_color_shaded", f.post_effect_color_shaded)?;

	let paramtype_str = string_field_or(table, "paramtype", "")?;
	match string_to_enum(ES_CONTENT_PARAM_TYPE, &paramtype_str) {
		Some(t) => f.param_type = t,
		None => warn(
			warnings,
			format!("Node {} has unknown paramtype \"{}\"", f.name, paramtype_str),
		),
	}
	let paramtype2_str = string_field_or(table, "paramtype2", "")?;
	match string_to_enum(ES_CONTENT_PARAM_TYPE2, &paramtype2_str) {
		Some(t) => f.param_type_2 = t,
		None => warn(
			warnings,
			format!("Node {} has unknown paramtype2 \"{}\"", f.name, paramtype2_str),
		),
	}

	if !f.palette_name.is_empty()
		&& !matches!(
			f.param_type_2,
			ContentParamType2::Color
				| ContentParamType2::ColoredFacedir
				| ContentParamType2::ColoredWallmounted
				| ContentParamType2::ColoredDegrotate
				| ContentParamType2::ColoredFourdir
		)
	{
		warn(
			warnings,
			format!("Node {} has a palette, but not a suitable paramtype2.", f.name),
		);
	}

	// True for all ground-like things like stone and mud, false for eg. trees
	f.is_ground_content = bool_field_or(table, "is_ground_content", f.is_ground_content)?;
	f.light_propagates = f.param_type == ContentParamType::Light;
	f.sunlight_propagates = bool_field_or(table, "sunlight_propagates", f.sunlight_propagates)?;
	// This is used for collision detection. Also for general solidness queries.
	f.walkable = bool_field_or(table, "walkable", f.walkable)?;

	// Player can point to these, point through or it is blocking
	let pointable = table.get::<Value>("pointable")?;
	if !matches!(pointable, Value::Nil) {
		f.pointable = read_pointability_type(&pointable)?;
	}

	// Player can dig these
	f.diggable = bool_field_or(table, "diggable", f.diggable)?;
	// Player can climb these
	f.climbable = bool_field_or(table, "climbable", f.climbable)?;
	// Player can build on these
	f.buildable_to = bool_field_or(table, "buildable_to", f.buildable_to)?;
	// Liquids flow into and replace node
	f.floodable = bool_field_or(table, "floodable", f.floodable)?;
	// Whether the node is non-liquid, source liquid or flowing liquid
	let liquidtype_str = string_field_or(table, "liquidtype", "")?;
	match string_to_enum(ES_LIQUID_TYPE, &liquidtype_str) {
		Some(t) => f.liquid_type = t,
		None => warn(
			warnings,
			format!("Node {} has unknown liquidtype \"{}\"", f.name, liquidtype_str),
		),
	}
	// If the content is liquid, this is the flowing version of the liquid.
	f.liquid_alternative_flowing =
		string_field(table, "liquid_alternative_flowing")?.unwrap_or_default();
	// If the content is liquid, this is the source version of the liquid.
	f.liquid_alternative_source =
		string_field(table, "liquid_alternative_source")?.unwrap_or_default();
	// Viscosity for fluid flow, ranging from 1 to 7
	f.liquid_viscosity =
		int_field_or(table, "liquid_viscosity", f.liquid_viscosity as i64)? as u8;
	// If move_resistance is not set explicitly, it equals liquid_viscosity
	f.move_resistance = f.liquid_viscosity;
	f.liquid_range = int_field_or(table, "liquid_range", f.liquid_range as i64)? as u8;
	f.leveled = int_field_or(table, "leveled", f.leveled as i64)? as u8;
	f.leveled_max = int_field_or(table, "leveled_max", f.leveled_max as i64)? as u8;

	f.liquid_renewable = bool_field_or(table, "liquid_renewable", f.liquid_renewable)?;
	f.drowning = int_field_or(table, "drowning", f.drowning as i64)? as u8;
	// Amount of light the node emits
	f.light_source = int_field_or(table, "light_source", f.light_source as i64)? as u8;
	if f.light_source > LIGHT_MAX {
		warn(
			warnings,
			format!(
				"Node {} had greater light_source than {}, it was reduced.",
				f.name, LIGHT_MAX
			),
		);
		f.light_source = LIGHT_MAX;
	}
	f.damage_per_second =
		int_field_or(table, "damage_per_second", f.damage_per_second as i64)? as u32;

	if let Value::Table(_) = table.get::<Value>("node_box")? {
		f.node_box = read_nodebox(lua, &table.get::<Value>("node_box")?)?;
	}

	if let Some(Value::Table(connects_to)) = table.get::<Option<Value>>("connects_to")? {
		for item in connects_to.sequence_values::<String>() {
			f.connects_to.push(item?);
		}
	}

	if let Some(Value::Table(connect_sides)) = table.get::<Option<Value>>("connect_sides")? {
		for item in connect_sides.sequence_values::<String>() {
			// Note faces are flipped to make checking easier
			let item = item?;
			let flag = match item.as_str() {
				"top" => 2,
				"bottom" => 1,
				"front" => 16,
				"left" => 32,
				"back" => 4,
				"right" => 8,
				_ => {
					warn(
						warnings,
						format!("Unknown value for \"connect_sides\": {}", item),
					);
					0
				}
			};
			f.connect_sides |= flag;
		}
	}

	if let Value::Table(_) = table.get::<Value>("selection_box")? {
		f.selection_box = read_nodebox(lua, &table.get::<Value>("selection_box")?)?;
	}
	if let Value::Table(_) = table.get::<Value>("collision_box")? {
		f.collision_box = read_nodebox(lua, &table.get::<Value>("collision_box")?)?;
	}

	f.waving = int_field_or(table, "waving", f.waving as i64)? as u8;

	// Set to true if paramtype2 used to be 'facedir_simple'
	f.legacy_facedir_simple =
		bool_field_or(table, "legacy_facedir_simple", f.legacy_facedir_simple)?;
	// Set to true if wall_mounted used to be set to true
	f.legacy_wallmounted =
		bool_field_or(table, "legacy_wallmounted", f.legacy_wallmounted)?;

	// Sound table
	if let Some(Value::Table(sounds)) = table.get::<Option<Value>>("sounds")? {
		read_simplesoundspec(&sounds.get::<Value>("footstep")?, &mut f.sound_footstep)?;
		read_simplesoundspec(&sounds.get::<Value>("dig")?, &mut f.sound_dig)?;
		read_simplesoundspec(&sounds.get::<Value>("dug")?, &mut f.sound_dug)?;
	}

	// Node immediately placed by client when node is dug
	f.node_dig_prediction =
		string_field(table, "node_dig_prediction")?.unwrap_or_default();

	// How much the node slows down players, ranging from 1 to 7
	f.move_resistance =
		int_field_or(table, "move_resistance", f.move_resistance as i64)? as u8;

	// Whether e.g. players in this node will have liquid movement physics
	match table.get::<Value>("liquid_move_physics")? {
		Value::Boolean(b) => f.liquid_move_physics = b,
		Value::Nil => f.liquid_move_physics = f.liquid_type != LiquidType::None,
		_ => {
			// Upstream TODO: should be an error
			warn(warnings, "Field \"liquid_move_physics\": Invalid type!".to_string());
		}
	}

	Ok(())
}

// ---------------------------------------------------------------------------
// Craft definitions (l_craft.cpp reading helpers + l_register_craft)
// ---------------------------------------------------------------------------

/// Upstream `ModApiCraft::readCraftRecipeShaped`:
/// returns `(width, recipe)` on success.
pub fn read_craft_recipe_shaped(
	lua: &Lua,
	value: &Value,
) -> ScriptResult<Option<(u32, Vec<String>)>> {
	let Value::Table(table) = value else {
		return Ok(None);
	};
	let mut width: u32 = 0;
	let mut recipe: Vec<String> = Vec::new();
	for (row_index, row) in table.sequence_values::<Value>().enumerate() {
		let Value::Table(row_table) = row? else {
			return Ok(None);
		};
		let mut col: u32 = 0;
		for item in row_table.sequence_values::<Value>() {
			let Value::String(s) = item? else {
				return Ok(None);
			};
			recipe.push(s.to_str().map(|x| x.to_string()).unwrap_or_default());
			col += 1;
		}
		if row_index == 0 {
			width = col;
		} else if col != width {
			return Ok(None);
		}
	}
	if width == 0 {
		return Ok(None);
	}
	Ok(Some((width, recipe)))
}

/// Upstream `ModApiCraft::readCraftRecipeShapeless`.
pub fn read_craft_recipe_shapeless(value: &Value) -> ScriptResult<Option<Vec<String>>> {
	let Value::Table(table) = value else {
		return Ok(None);
	};
	let mut recipe: Vec<String> = Vec::new();
	for item in table.sequence_values::<Value>() {
		let Value::String(s) = item? else {
			return Ok(None);
		};
		recipe.push(s.to_str().map(|x| x.to_string()).unwrap_or_default());
	}
	Ok(Some(recipe))
}

/// Upstream `ModApiCraft::readCraftReplacements`.
pub fn read_craft_replacements(lua: &Lua, value: &Value) -> ScriptResult<Option<CraftReplacements>> {
	let Value::Table(table) = value else {
		return Ok(None);
	};
	let mut replacements = CraftReplacements::default();
	for pair in table.pairs::<Value, Value>() {
		let (_key, v) = pair?;
		let Value::Table(pair_table) = v else {
			return Ok(None);
		};
		let Some(replace_from) = pair_table.get::<Option<String>>(1)? else {
			return Ok(None);
		};
		let Some(replace_to) = pair_table.get::<Option<String>>(2)? else {
			return Ok(None);
		};
		replacements.pairs.push((replace_from, replace_to));
	}
	Ok(Some(replacements))
}

fn craft_error(message: impl Into<String>) -> ScriptError {
	ScriptError::new(message.into())
}

/// Upstream `ModApiCraft::l_register_craft`: converts the Lua table into the
/// matching `CraftDefinition` variant, with the exact upstream error strings.
pub fn read_craft(lua: &Lua, table: &Table) -> ScriptResult<CraftDefinition> {
	let type_ = string_field_or(table, "type", "shaped")?;

	match type_.as_str() {
		"shaped" => {
			let output = string_field_or(table, "output", "")?;
			if output.is_empty() {
				return Err(craft_error("Crafting definition is missing an output"));
			}
			let recipe_value = table.get::<Value>("recipe")?;
			if matches!(recipe_value, Value::Nil) {
				return Err(craft_error(format!(
					"Crafting definition is missing a recipe (output=\"{}\")",
					output
				)));
			}
			let Some((width, recipe)) = read_craft_recipe_shaped(lua, &recipe_value)? else {
				return Err(craft_error(format!(
					"Invalid crafting recipe (output=\"{}\")",
					output
				)));
			};
			let mut replacements = CraftReplacements::default();
			let replacements_value = table.get::<Value>("replacements")?;
			if !matches!(replacements_value, Value::Nil)
				&& read_craft_replacements(lua, &replacements_value)?.is_none()
			{
				return Err(craft_error(format!(
					"Invalid replacements (output=\"{}\")",
					output
				)));
			}
			Ok(CraftDefinition::Shaped(CraftDefinitionShaped::new(
				&output,
				width,
				recipe,
				replacements,
			)))
		}
		"shapeless" => {
			let output = string_field_or(table, "output", "")?;
			if output.is_empty() {
				return Err(craft_error("Crafting definition (shapeless) is missing an output"));
			}
			let recipe_value = table.get::<Value>("recipe")?;
			if matches!(recipe_value, Value::Nil) {
				return Err(craft_error(format!(
					"Crafting definition (shapeless) is missing a recipe (output=\"{}\")",
					output
				)));
			}
			let Some(recipe) = read_craft_recipe_shapeless(&recipe_value)? else {
				return Err(craft_error(format!(
					"Invalid crafting recipe (output=\"{}\")",
					output
				)));
			};
			let mut replacements = CraftReplacements::default();
			let replacements_value = table.get::<Value>("replacements")?;
			if !matches!(replacements_value, Value::Nil)
				&& read_craft_replacements(lua, &replacements_value)?.is_none()
			{
				return Err(craft_error(format!(
					"Invalid replacements (output=\"{}\")",
					output
				)));
			}
			Ok(CraftDefinition::Shapeless(CraftDefinitionShapeless::new(
				&output,
				recipe,
				replacements,
			)))
		}
		"toolrepair" => {
			let additional_wear = float_field_or(table, "additional_wear", 0.0)? as f32;
			Ok(CraftDefinition::ToolRepair(CraftDefinitionToolRepair::new(
				additional_wear,
			)))
		}
		"cooking" => {
			let output = string_field_or(table, "output", "")?;
			if output.is_empty() {
				return Err(craft_error("Crafting definition (cooking) is missing an output"));
			}
			let recipe = string_field_or(table, "recipe", "")?;
			if recipe.is_empty() {
				return Err(craft_error(format!(
					"Crafting definition (cooking) is missing a recipe (output=\"{}\")",
					output
				)));
			}
			let cooktime = float_field_or(table, "cooktime", 3.0)? as f32;
			let mut replacements = CraftReplacements::default();
			let replacements_value = table.get::<Value>("replacements")?;
			if !matches!(replacements_value, Value::Nil)
				&& read_craft_replacements(lua, &replacements_value)?.is_none()
			{
				return Err(craft_error(format!(
					"Invalid replacements (cooking output=\"{}\")",
					output
				)));
			}
			Ok(CraftDefinition::Cooking(CraftDefinitionCooking::new(
				&output,
				&recipe,
				cooktime,
				replacements,
			)))
		}
		"fuel" => {
			let recipe = string_field_or(table, "recipe", "")?;
			if recipe.is_empty() {
				return Err(craft_error("Crafting definition (fuel) is missing a recipe"));
			}
			let burntime = float_field_or(table, "burntime", 1.0)? as f32;
			let mut replacements = CraftReplacements::default();
			let replacements_value = table.get::<Value>("replacements")?;
			if !matches!(replacements_value, Value::Nil)
				&& read_craft_replacements(lua, &replacements_value)?.is_none()
			{
				return Err(craft_error(format!(
					"Invalid replacements (fuel recipe=\"{}\")",
					recipe
				)));
			}
			Ok(CraftDefinition::Fuel(CraftDefinitionFuel::new(
				&recipe,
				burntime,
				replacements,
			)))
		}
		_ => Err(craft_error(format!(
			"Unknown crafting definition type: \"{}\"",
			type_
		))),
	}
}

/// Upstream `ModApiCraft::l_clear_craft`: reads the specifier and returns the
/// method/input to clear, or the output to clear by.
pub enum ClearCraftSpec {
	ByOutput(String),
	ByInput { method: CraftMethod, width: u32, items: Vec<String> },
}

pub fn read_clear_craft(lua: &Lua, table: &Table) -> ScriptResult<ClearCraftSpec> {
	let output = string_field_or(table, "output", "")?;
	let type_ = string_field_or(table, "type", "shaped")?;

	if !output.is_empty() {
		return Ok(ClearCraftSpec::ByOutput(output));
	}

	let mut width: u32 = 0;
	let mut recipe: Vec<String> = Vec::new();
	let method;
	match type_.as_str() {
		"shaped" => {
			let recipe_value = table.get::<Value>("recipe")?;
			if matches!(recipe_value, Value::Nil) {
				return Err(craft_error("Either output or recipe has to be defined"));
			}
			let Some((w, r)) = read_craft_recipe_shaped(lua, &recipe_value)? else {
				return Err(craft_error("Invalid crafting recipe"));
			};
			width = w;
			recipe = r;
			method = CraftMethod::Normal;
		}
		"shapeless" => {
			let recipe_value = table.get::<Value>("recipe")?;
			if matches!(recipe_value, Value::Nil) {
				return Err(craft_error("Either output or recipe has to be defined"));
			}
			let Some(r) = read_craft_recipe_shapeless(&recipe_value)? else {
				return Err(craft_error("Invalid crafting recipe"));
			};
			recipe = r;
			method = CraftMethod::Normal;
		}
		"cooking" => {
			let rec = string_field_or(table, "recipe", "")?;
			if rec.is_empty() {
				return Err(craft_error("Crafting definition (cooking) is missing a recipe"));
			}
			recipe.push(rec);
			method = CraftMethod::Cooking;
		}
		"fuel" => {
			let rec = string_field_or(table, "recipe", "")?;
			if rec.is_empty() {
				return Err(craft_error("Crafting definition (fuel) is missing a recipe"));
			}
			recipe.push(rec);
			method = CraftMethod::Fuel;
		}
		_ => {
			return Err(craft_error(format!(
				"Unknown crafting definition type: \"{}\"",
				type_
			)));
		}
	}
	Ok(ClearCraftSpec::ByInput { method, width, items: recipe })
}

/// Helper shared with the script layer: build the `CraftInput` for a list of
/// itemstrings (upstream: `ItemStack(item, 1, 0, idef)` per item).
pub fn craft_input_for(method: CraftMethod, width: u32, items: &[String], idef: &luanti_map::itemdef::ItemDefManager) -> CraftInput {
	let stacks = items
		.iter()
		.map(|item| {
			let mut stack = luanti_map::inventory::ItemStack::default();
			stack.de_serialize_str(item, Some(idef)).ok();
			stack
		})
		.collect();
	CraftInput::new(method, width, stacks)
}

// Silence unused warnings for helpers kept for parity.
#[allow(dead_code)]
fn unused_parity(_: BTreeMap<String, i32>) {}
