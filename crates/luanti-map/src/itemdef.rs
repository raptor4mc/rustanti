// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2010-2013 celeron55, Perttu Ahola <celeron55@gmail.com>
// Copyright (C) 2013 Kahrl <kahrl@gmx.net>
//
//! Rust port of src/itemdef.{h,cpp}.

use std::collections::HashMap;

use crate::itemgroup::{itemgroup_get, ItemGroupList};
use crate::pointabilities::Pointabilities;
use crate::sound_spec::SoundSpec;
use crate::tileanimation::{TileAnimationParams, TileAnimationType};
use crate::tool::ToolCapabilities;
use crate::wire::{err, Reader, Result, SerializationError, Writer};
use luanti_irr::SColor;

/// The item slice's `v3f` — the luanti-irr Irrlicht vector.
pub type V3f = luanti_irr::Vector3d<f32>;

// ---------------------------------------------------------------------------
// Item-slice wire encoders (locked LE byte format)
//
// The item-slice wire format (wire.rs) uses little-endian primitives, while
// the real map-core modules (sound_spec/tileanimation/pointabilities) encode
// big-endian via serialization.rs. The byte formats are locked by the 1:1
// ported upstream tests, so these types' wire encodings for the item slice
// live here instead of calling the map-core modules' ser/de methods.
// ---------------------------------------------------------------------------

/// SoundSpec::serializeSimple (item-slice LE wire)
fn sound_spec_serialize_simple(spec: &SoundSpec, os: &mut Writer, _protocol_version: u16) {
	os.string16(&spec.name);
	os.f32(spec.gain);
	os.f32(spec.pitch);
	os.f32(spec.fade);
}

/// SoundSpec::deSerializeSimple (item-slice LE wire)
fn sound_spec_de_serialize_simple(
	spec: &mut SoundSpec,
	is: &mut Reader<'_>,
	_protocol_version: u16,
) -> Result<()> {
	spec.name = is.string16()?;
	spec.gain = is.f32()?;
	spec.pitch = is.f32()?;
	spec.fade = is.f32()?;
	Ok(())
}

/// TileAnimationParams::serialize (item-slice LE wire)
fn tile_animation_serialize(
	tap: &TileAnimationParams,
	os: &mut Writer,
	protocol_ver: u16,
) {
	// The particle code overloads the length parameter so that negative
	// numbers indicate an extra feature which old clients don't understand.
	let need_abs = protocol_ver < 40;
	os.u8(tap.type_ as u8);
	match tap.type_ {
		TileAnimationType::VerticalFrames => {
			let (aspect_w, aspect_h, length) = tap.vertical_frames.unwrap_or((0, 0, 0.0));
			os.u16(aspect_w);
			os.u16(aspect_h);
			os.f32(if need_abs { length.abs() } else { length });
		}
		TileAnimationType::Sheet2D => {
			let (frames_w, frames_h, length) = tap.sheet_2d.unwrap_or((0, 0, 0.0));
			os.u8(frames_w);
			os.u8(frames_h);
			os.f32(if need_abs { length.abs() } else { length });
		}
		TileAnimationType::None => {}
	}
}

/// TileAnimationParams::deSerialize (item-slice LE wire)
fn tile_animation_de_serialize(
	tap: &mut TileAnimationParams,
	is: &mut Reader<'_>,
	_protocol_ver: u16,
) -> Result<()> {
	tap.type_ = match is.u8()? {
		1 => TileAnimationType::VerticalFrames,
		2 => TileAnimationType::Sheet2D,
		// default: type = TAT_NONE
		_ => TileAnimationType::None,
	};
	match tap.type_ {
		TileAnimationType::VerticalFrames => {
			let aspect_w = is.u16()?;
			let aspect_h = is.u16()?;
			let length = is.f32()?;
			tap.vertical_frames = Some((aspect_w, aspect_h, length));
		}
		TileAnimationType::Sheet2D => {
			let frames_w = is.u8()?;
			let frames_h = is.u8()?;
			let length = is.f32()?;
			tap.sheet_2d = Some((frames_w, frames_h, length));
		}
		TileAnimationType::None => {}
	}
	Ok(())
}

/// Pointabilities::serialize (item-slice LE wire)
fn pointabilities_serialize(p: &Pointabilities, os: &mut Writer) {
	os.u8(0); // version
	for map in [&p.nodes, &p.node_groups, &p.objects, &p.object_groups] {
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
}

/// Pointabilities::deSerialize (item-slice LE wire)
fn pointabilities_de_serialize(p: &mut Pointabilities, is: &mut Reader<'_>) -> Result<()> {
	let version = is.u8()?;
	if version != 0 {
		return err("unsupported Pointabilities version");
	}
	for map in [&mut p.nodes, &mut p.node_groups, &mut p.objects, &mut p.object_groups] {
		map.clear();
		let size = is.u32()?;
		for _ in 0..size {
			let name = is.string16()?;
			let t = pointability_type_from_byte(is.u8()?);
			map.insert(name, t);
		}
	}
	Ok(())
}

/// Pointabilities::deSerializePointabilityType (unknown values default to
/// POINTABLE for backwards compatibility).
fn pointability_type_from_byte(t: u8) -> crate::pointabilities::PointabilityType {
	use crate::pointabilities::PointabilityType as T;
	match t {
		0 => T::PointableNot,
		1 => T::Pointable,
		2 => T::PointableBlocking,
		_ => T::Pointable,
	}
}

// ---------------------------------------------------------------------------
// Base item definition
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ItemType {
	#[default]
	None,
	Node,
	Craft,
	Tool,
}

// Dummy for validity check
pub const ITEM_TYPE_END: u8 = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TouchInteractionMode {
	#[default]
	LongDigShortPlace = 0,
	ShortDigLongPlace = 1,
    /// Meaning depends on client-side settings
	User = 2,
}

// Dummy for validity check
pub const TOUCH_INTERACTION_MODE_END: u8 = 3;

/// util/pointedthing.h PointedThingType (only what getMode needs)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PointedThingType {
	Nothing,
	Node,
	Object,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TouchInteraction {
	pub pointed_nothing: TouchInteractionMode,
	pub pointed_node: TouchInteractionMode,
	pub pointed_object: TouchInteractionMode,
}

impl TouchInteraction {
	pub fn new() -> Self {
		TouchInteraction {
			pointed_nothing: TouchInteractionMode::User,
			pointed_node: TouchInteractionMode::User,
			pointed_object: TouchInteractionMode::User,
		}
	}

    /// Returns the right mode for the pointed thing and resolves any occurrence
    /// of TouchInteractionMode::User into an actual mode.
    ///
    /// `touch_punch_gesture_long_tap` stands in for the client-side
    /// "touch_punch_gesture" setting being "long_tap" (settings are not
    /// available in this library).
	pub fn get_mode(
		&self,
		selected_def: &ItemDefinition,
		pointed_type: PointedThingType,
		touch_punch_gesture_long_tap: bool,
	) -> TouchInteractionMode {
		let mut result = match pointed_type {
			PointedThingType::Nothing => self.pointed_nothing,
			PointedThingType::Node => self.pointed_node,
			PointedThingType::Object => self.pointed_object,
		};

		if result == TouchInteractionMode::User {
			if pointed_type == PointedThingType::Object && !selected_def.usable {
				// Only apply when we're actually able to punch the object, i.e.
				// when the selected item has no on_use callback defined.
				result = if touch_punch_gesture_long_tap {
					TouchInteractionMode::LongDigShortPlace
				} else {
					TouchInteractionMode::ShortDigLongPlace
				};
			} else {
				result = TouchInteractionMode::LongDigShortPlace;
			}
		}

		result
	}

	pub fn serialize(&self, os: &mut Writer) {
		os.u8(self.pointed_nothing as u8);
		os.u8(self.pointed_node as u8);
		os.u8(self.pointed_object as u8);
	}

	pub fn de_serialize(&mut self, is: &mut Reader<'_>) -> Result<()> {
		let tmp = is.u8()?;
		if tmp < TOUCH_INTERACTION_MODE_END {
			self.pointed_nothing = decode_mode(tmp);
		}

		let tmp = is.u8()?;
		if tmp < TOUCH_INTERACTION_MODE_END {
			self.pointed_node = decode_mode(tmp);
		}

		let tmp = is.u8()?;
		if tmp < TOUCH_INTERACTION_MODE_END {
			self.pointed_object = decode_mode(tmp);
		}

		Ok(())
	}
}

fn decode_mode(tmp: u8) -> TouchInteractionMode {
	match tmp {
		0 => TouchInteractionMode::LongDigShortPlace,
		1 => TouchInteractionMode::ShortDigLongPlace,
		_ => TouchInteractionMode::User,
	}
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ItemImageDef {
	// May be extended to support meshes in the future
	pub name: String,
	pub animation: TileAnimationParams,
}

impl ItemImageDef {
	pub fn from_name(other_name: &str) -> Self {
		ItemImageDef {
			name: other_name.to_string(),
			animation: TileAnimationParams::default(),
		}
	}

	pub fn reset(&mut self) {
		self.animation.type_ = TileAnimationType::None;
		self.name.clear();
	}

	pub fn serialize(&self, os: &mut Writer, protocol_version: u16) {
		if protocol_version < 51 {
			// Use first frame if animation is not supported
			let mut image_to_send = self.name.clone();
			self.animation.extract_first_frame(&mut image_to_send);
			os.string16(&image_to_send);
			return;
		}
		os.string16(&self.name);
		tile_animation_serialize(&self.animation, os, protocol_version);
	}

	pub fn de_serialize(&mut self, is: &mut Reader<'_>, protocol_version: u16) -> Result<()> {
		self.name = is.string16()?;
		if protocol_version < 51 {
			return Ok(());
		}
		tile_animation_de_serialize(&mut self.animation, is, protocol_version)
	}
}

#[derive(Debug, Clone, PartialEq)]
pub struct ItemDefinition {
	/*
		Basic item properties
    */
	pub type_: ItemType,
	pub name: String, // "" = hand
	pub description: String, // Shown in tooltip.
	pub short_description: String,

	/*
		Visual properties
    */
	pub inventory_image: ItemImageDef, // Optional for nodes, mandatory for tools/craftitems
	pub inventory_overlay: ItemImageDef, // Overlay of inventory_image.
	pub wield_image: ItemImageDef, // If empty, inventory_image or mesh (only nodes) is used
	pub wield_overlay: ItemImageDef, // Overlay of wield_image.
	pub palette_image: String, // If specified, the item will be colorized based on this
	pub color: SColor, // The fallback color of the node.
	pub wield_scale: V3f,

	/*
		Item stack and interaction properties
    */
	pub stack_max: u16,
	pub usable: bool,
	pub liquids_pointable: bool,
	pub pointabilities: Option<Pointabilities>,

	pub tool_capabilities: Option<ToolCapabilities>,

	pub wear_bar_params: Option<crate::tool::WearBarParams>,

	pub groups: ItemGroupList,
	pub sound_place: SoundSpec,
	pub sound_place_failed: SoundSpec,
	pub sound_use: SoundSpec,
	pub sound_use_air: SoundSpec,
	pub range: f32,

	// Client shall immediately place this node when player places the item.
	// Server will update the precise end result a moment later.
	// "" = no prediction
	pub node_placement_prediction: String,
	pub place_param2: Option<u8>,
	pub wallmounted_rotate_vertical: bool,

	pub touch_interaction: TouchInteraction,
}

impl Default for ItemDefinition {
	fn default() -> Self {
		ItemDefinition::new()
	}
}

impl ItemDefinition {
	pub fn new() -> Self {
		Self::reset_initial()
	}

	fn reset_initial() -> Self {
		// Initialize pointers to NULL so reset() does not delete undefined
		// pointers
		Self::empty()
	}

	fn empty() -> Self {
		ItemDefinition {
			type_: ItemType::None,
			name: String::new(),
			description: String::new(),
			short_description: String::new(),
			inventory_image: ItemImageDef::default(),
			inventory_overlay: ItemImageDef::default(),
			wield_image: ItemImageDef::default(),
			wield_overlay: ItemImageDef::default(),
			palette_image: String::new(),
			color: SColor::from_u32(0xFFFF_FFFF),
			wield_scale: V3f::splat(1.0),
			stack_max: 99,
			usable: false,
			liquids_pointable: false,
			pointabilities: None,
			tool_capabilities: None,
			wear_bar_params: None,
			groups: ItemGroupList::new(),
			sound_place: SoundSpec::default(),
			sound_place_failed: SoundSpec::default(),
			sound_use: SoundSpec::default(),
			sound_use_air: SoundSpec::default(),
			range: -1.0,
			node_placement_prediction: String::new(),
			place_param2: None,
			wallmounted_rotate_vertical: false,
			touch_interaction: TouchInteraction::new(),
		}
	}

	pub fn reset(&mut self) {
        *self = Self::empty();
	}

	pub fn serialize(&self, os: &mut Writer, protocol_version: u16) {
		// protocol_version >= 37
		let version: u8 = 6;
		os.u8(version);
		os.u8(self.type_ as u8);
		os.string16(&self.name);
		os.string16(&self.description);
		self.inventory_image.serialize(os, protocol_version);
		self.wield_image.serialize(os, protocol_version);
		os.f32(self.wield_scale.x);
		os.f32(self.wield_scale.y);
		os.f32(self.wield_scale.z);
		os.s16(self.stack_max as i16);
		os.u8(self.usable as u8);
		os.u8(self.liquids_pointable as u8);

		let mut tool_capabilities_buf = Writer::new();
		if let Some(tc) = &self.tool_capabilities {
			tc.serialize(&mut tool_capabilities_buf, protocol_version);
		}
		os.string16_bytes(tool_capabilities_buf.as_slice());

		os.u16(self.groups.len() as u16);
		for (name, value) in &self.groups {
			os.string16(name);
			os.s16(*value as i16);
		}

		os.string16(&self.node_placement_prediction);

		// Version from ContentFeatures::serialize to keep in sync
		sound_spec_serialize_simple(&self.sound_place, os, protocol_version);
		sound_spec_serialize_simple(&self.sound_place_failed, os, protocol_version);

		os.f32(self.range);
		os.string16(&self.palette_image);
		os.argb8(self.color);
		self.inventory_overlay.serialize(os, protocol_version);
		self.wield_overlay.serialize(os, protocol_version);

		os.string16(&self.short_description);

		if protocol_version <= 43 {
			// Uncertainity whether 0 is the specified prediction or means
			// disabled
			os.u8(self.place_param2.unwrap_or(0));
		}

		sound_spec_serialize_simple(&self.sound_use, os, protocol_version);
		sound_spec_serialize_simple(&self.sound_use_air, os, protocol_version);

		os.u8(self.place_param2.is_some() as u8); // protocol_version >= 43
		if let Some(p) = self.place_param2 {
			os.u8(p);
		}

		os.u8(self.wallmounted_rotate_vertical as u8);
		self.touch_interaction.serialize(os);

		let mut pointabilities_buf = Writer::new();
		if let Some(p) = &self.pointabilities {
			pointabilities_serialize(p, &mut pointabilities_buf);
		}
		os.string16_bytes(pointabilities_buf.as_slice());

		if let Some(wbp) = &self.wear_bar_params {
			os.u8(1);
			wbp.serialize(os);
		} else {
			os.u8(0);
		}
	}

	pub fn de_serialize(&mut self, is: &mut Reader<'_>, protocol_version: u16) -> Result<()> {
		// Reset everything
		self.reset();

		// Deserialize
		let version = is.u8()?;
		if version < 6 {
			return err("unsupported ItemDefinition version");
		}

		let type_byte = is.u8()?;
		self.type_ = if type_byte < ITEM_TYPE_END {
			match type_byte {
				0 => ItemType::None,
				1 => ItemType::Node,
				2 => ItemType::Craft,
				_ => ItemType::Tool,
			}
		} else {
			ItemType::None
		};

		self.name = is.string16()?;
		self.description = is.string16()?;
		self.inventory_image.de_serialize(is, protocol_version)?;
		self.wield_image.de_serialize(is, protocol_version)?;
		self.wield_scale = V3f::new(is.f32()?, is.f32()?, is.f32()?);
		self.stack_max = is.s16()? as u16;
		self.usable = is.u8()? != 0;
		self.liquids_pointable = is.u8()? != 0;

		let tool_capabilities_s = is.string16_bytes()?;
		if !tool_capabilities_s.is_empty() {
			let mut tmp = Reader::new(&tool_capabilities_s);
			let mut tc = crate::tool::ToolCapabilities::default();
			tc.de_serialize(&mut tmp)?;
			self.tool_capabilities = Some(tc);
		}

		self.groups.clear();
		let groups_size = is.u16()?;
		for _ in 0..groups_size {
			let name = is.string16()?;
			let value = is.s16()?;
			self.groups.insert(name, value as i32);
		}

		self.node_placement_prediction = is.string16()?;

		sound_spec_de_serialize_simple(&mut self.sound_place, is, protocol_version)?;
		sound_spec_de_serialize_simple(&mut self.sound_place_failed, is, protocol_version)?;

		self.range = is.f32()?;
		self.palette_image = is.string16()?;
		self.color = is.argb8()?;
		self.inventory_overlay.de_serialize(is, protocol_version)?;
		self.wield_overlay.de_serialize(is, protocol_version)?;

		// do { ... } while(0) with canRead guards: each optional field group
		// requires more data to be present.
		'fields: {
			if !is.can_read() {
				break 'fields;
			}
			// >= 5.4.0-dev

			self.short_description = is.string16()?;

			if !is.can_read() {
				break 'fields;
			}
			// >= 5.5.0-dev

			if protocol_version <= 43 {
				self.place_param2 = Some(is.u8()?);
				// assume disabled prediction
				if self.place_param2 == Some(0) {
					self.place_param2 = None;
				}
			}

			if !is.can_read() {
				break 'fields;
			}
			// >= 5.7.0-dev

			sound_spec_de_serialize_simple(&mut self.sound_use, is, protocol_version)?;
			sound_spec_de_serialize_simple(&mut self.sound_use_air, is, protocol_version)?;

			if !is.can_read() {
				break 'fields;
			}
			// >= 5.8.0-dev

			if is.u8()? != 0 {
				// "have param2"
				self.place_param2 = Some(is.u8()?);
			}

			if !is.can_read() {
				break 'fields;
			}
			// >= 5.9.0-dev

			self.wallmounted_rotate_vertical = is.u8()? != 0;
			self.touch_interaction.de_serialize(is)?;

			let pointabilities_s = is.string16()?;
			if !pointabilities_s.is_empty() {
				let mut tmp = Reader::new(pointabilities_s.as_bytes());
				let mut p = Pointabilities::default();
				pointabilities_de_serialize(&mut p, &mut tmp)?;
				self.pointabilities = Some(p);
			}

			if is.u8()? != 0 {
				// "have wear bar params"
				self.wear_bar_params = Some(crate::tool::WearBarParams::de_serialize(is)?);
			}
		}

		Ok(())
	}
}

// ---------------------------------------------------------------------------
// Item definition manager
// ---------------------------------------------------------------------------

/// IItemDefManager
pub trait ItemDefManagerLike {
	// Get item definition (with aliases resolved, "unknown" fallback)
	fn get(&self, name: &str) -> &ItemDefinition;
	// Get alias definition
	fn get_alias(&self, name: &str) -> String;
	// Get set of all defined item names and aliases
	fn get_all(&self) -> Vec<String>;
	// Get all item definitions (aliases not resolved)
	fn get_definitions(&self) -> Vec<ItemDefinition>;
	// Check if item is known
	fn is_known(&self, name: &str) -> bool;

	fn serialize(&self, os: &mut Writer, protocol_version: u16);
}

/// Minimal stand-in for TextureOverride (texture_override.h) needed by
/// applyTextureOverrides.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TextureOverride {
	pub id: String,
	pub texture: String,
    /// bit 0: inventory, bit 1: wield
	pub targets: u8,
}

pub const OVERRIDE_TARGET_INVENTORY: u8 = 1;
pub const OVERRIDE_TARGET_WIELD: u8 = 2;

/// CItemDefManager
#[derive(Debug, Clone)]
pub struct ItemDefManager {
	// Key is name. BTreeMap keeps a deterministic iteration order; the C++
	// std::unordered_map order is unspecified (never observable through the
	// API except through serialize(), which is re-parsed by version).
	item_definitions: std::collections::BTreeMap<String, ItemDefinition>,
	// Aliases
	aliases: HashMap<String, String>,
}

impl Default for ItemDefManager {
	fn default() -> Self {
		Self::new()
	}
}

impl ItemDefManager {
	pub fn new() -> Self {
		let mut mgr = ItemDefManager {
			item_definitions: std::collections::BTreeMap::new(),
			aliases: HashMap::new(),
		};
		mgr.clear();
		mgr
	}

	pub fn apply_texture_overrides(&mut self, overrides: &[TextureOverride]) {
		if overrides.is_empty() {
			return;
		}

		for texture_override in overrides {
			let Some(itemdef) = self.item_definitions.get_mut(&texture_override.id) else {
				continue; // Ignore unknown item
			};

			if texture_override.targets & OVERRIDE_TARGET_INVENTORY != 0 {
				itemdef.inventory_image = ItemImageDef::from_name(&texture_override.texture);
			}

			if texture_override.targets & OVERRIDE_TARGET_WIELD != 0 {
				itemdef.wield_image = ItemImageDef::from_name(&texture_override.texture);
			}
		}
	}

	pub fn clear(&mut self) {
		self.item_definitions.clear();
		self.aliases.clear();

		// Add the four builtin items:
		//   "" is the hand
		//   "unknown" is returned whenever an undefined item
		//     is accessed (is also the unknown node)
		//   "air" is the air node
		//   "ignore" is the ignore node

		let mut hand_def = ItemDefinition::new();
		hand_def.name.clear();
		hand_def.wield_image = ItemImageDef::from_name("wieldhand.png");
		hand_def.tool_capabilities = Some(crate::tool::ToolCapabilities::default());
		self.item_definitions.insert(String::new(), hand_def);

		let mut unknown_def = ItemDefinition::new();
		unknown_def.type_ = ItemType::Node;
		unknown_def.name = "unknown".to_string();
		self.item_definitions.insert("unknown".to_string(), unknown_def);

		let mut air_def = ItemDefinition::new();
		air_def.type_ = ItemType::Node;
		air_def.name = "air".to_string();
		self.item_definitions.insert("air".to_string(), air_def);

		let mut ignore_def = ItemDefinition::new();
		ignore_def.type_ = ItemType::Node;
		ignore_def.name = "ignore".to_string();
		self.item_definitions.insert("ignore".to_string(), ignore_def);
	}

    /// Register item definition
	pub fn register_item(&mut self, def: &ItemDefinition) {
		// Ensure that the "" item (the hand) always has ToolCapabilities
		if def.name.is_empty() && def.tool_capabilities.is_none() {
			panic!("Hand does not have ToolCapabilities");
		}

		self.item_definitions.insert(def.name.clone(), def.clone());

		// Remove conflicting alias if it exists
		let alias_removed = self.aliases.remove(&def.name).is_some();
		let _ = alias_removed;
	}

	pub fn unregister_item(&mut self, name: &str) {
		self.item_definitions.remove(name);
	}

    /// Set an alias so that items named `name` will load as `convert_to`.
    /// Alias is not set if `name` has already been defined.
	pub fn register_alias(&mut self, name: &str, convert_to: &str) {
		if !self.item_definitions.contains_key(name) {
			self.aliases.insert(name.to_string(), convert_to.to_string());
		}
	}

	pub fn de_serialize(&mut self, is: &mut Reader<'_>, protocol_version: u16) -> Result<()> {
		// Clear everything
		self.clear();

		if is.u8()? != 0 {
			return Err(SerializationError("unsupported ItemDefManager version".into()));
		}

		let count = is.u16()?;
		for _ in 0..count {
			// Deserialize a string and grab an ItemDefinition from it
			let s = is.string16_bytes()?;
			let mut tmp = Reader::new(&s);
			let mut def = ItemDefinition::new();
			def.de_serialize(&mut tmp, protocol_version)?;
			// Register
			self.register_item(&def);
		}
		let num_aliases = is.u16()?;
		for _ in 0..num_aliases {
			let name = is.string16()?;
			let convert_to = is.string16()?;
			self.register_alias(&name, &convert_to);
		}
		Ok(())
	}
}

impl ItemDefManagerLike for ItemDefManager {
	fn get(&self, name_: &str) -> &ItemDefinition {
		let name = self.get_alias(name_);
		let found = self.item_definitions.get(&name);
		match found {
			Some(def) => def,
			None => self
				.item_definitions
				.get("unknown")
				// clear() always inserts it
				.unwrap_or_else(|| unreachable_itemdef()),
		}
	}

	fn get_alias(&self, name: &str) -> String {
		self.aliases
			.get(name)
			.cloned()
			.unwrap_or_else(|| name.to_string())
	}

	fn get_all(&self) -> Vec<String> {
		let mut result: Vec<String> = self
			.item_definitions
			.keys()
			.chain(self.aliases.keys())
			.cloned()
			.collect();
		// SORT_AND_UNIQUE
		result.sort();
		result.dedup();
		result
	}

	fn get_definitions(&self) -> Vec<ItemDefinition> {
		self.item_definitions.values().cloned().collect()
	}

	fn is_known(&self, name_: &str) -> bool {
		let name = self.get_alias(name_);
		self.item_definitions.contains_key(&name)
	}

	fn serialize(&self, os: &mut Writer, protocol_version: u16) {
		os.u8(0); // version
		let count = self.item_definitions.len() as u16;
		os.u16(count);

		for (name, def) in &self.item_definitions {
			// Serialize ItemDefinition and write wrapped in a string
			let mut tmp = Writer::new();
			def.serialize(&mut tmp, protocol_version);
			os.string16_bytes(tmp.as_slice());
			let _ = name;
		}

		os.u16(self.aliases.len() as u16);

		for (name, convert_to) in &self.aliases {
			os.string16(name);
			os.string16(convert_to);
		}
	}
}

/// Fallback for the impossible case where the "unknown" builtin was removed;
/// mirrors the C++ assert(i != m_item_definitions.cend()).
#[cold]
#[inline(never)]
fn unreachable_itemdef() -> &'static ItemDefinition {
	static CELL: std::sync::OnceLock<ItemDefinition> = std::sync::OnceLock::new();
	CELL.get_or_init(|| {
		let mut def = ItemDefinition::new();
		def.type_ = ItemType::Node;
		def.name = "unknown".to_string();
		def
	})
}

/// Mirrors the behavior of itemgroup_get on the resolved definition's groups;
/// convenience used by craftdef.
pub fn item_def_groups(def: &ItemDefinition, group: &str) -> i32 {
	itemgroup_get(&def.groups, group)
}
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
	use super::*;

    /// Hand-built expected buffer for a default `ItemDefinition` (v6 wire
    /// format) at protocol 51: 116 bytes. Byte order is big-endian
    /// (util/serialize.h `htobe16`/`htobe32`), like every upstream
    /// `writeU16`/`writeU32`/`writeF32`.
	const EXPECTED_PV51: [u8; 116] = [
		0x06, // version 6
		0x00, // type ITEM_NONE
		0x00, 0x00, // name ""
		0x00, 0x00, // description ""
		// inventory_image (pv>=51: string16 + animation byte)
		0x00, 0x00, // image ""
		0x00, // animation type TAT_NONE
		// wield_image
		0x00, 0x00,
		0x00,
		// wield_scale v3f (1, 1, 1)
		0x3f, 0x80, 0x00, 0x00, 0x3f, 0x80, 0x00, 0x00, 0x3f, 0x80, 0x00, 0x00,
		0x00, 0x63, // stack_max 99
		0x00, // usable
		0x00, // liquids_pointable
		0x00, 0x00, // tool_capabilities string16 ""
		0x00, 0x00, // groups count 0
		0x00, 0x00, // node_placement_prediction ""
		// sound_place: name + gain 1.0 + pitch 1.0 + fade 0.0
		0x00, 0x00, 0x3f, 0x80, 0x00, 0x00, 0x3f, 0x80, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
		// sound_place_failed
		0x00, 0x00, 0x3f, 0x80, 0x00, 0x00, 0x3f, 0x80, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
		0xbf, 0x80, 0x00, 0x00, // range -1.0
		0x00, 0x00, // palette_image ""
		0xff, 0xff, 0xff, 0xff, // color ARGB8 white
		// inventory_overlay (pv>=51)
		0x00, 0x00, 0x00,
		// wield_overlay (pv>=51)
		0x00, 0x00, 0x00,
		0x00, 0x00, // short_description ""
		// sound_use
		0x00, 0x00, 0x3f, 0x80, 0x00, 0x00, 0x3f, 0x80, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
		// sound_use_air
		0x00, 0x00, 0x3f, 0x80, 0x00, 0x00, 0x3f, 0x80, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
		0x00, // place_param2 present flag (absent)
		0x00, // wallmounted_rotate_vertical
		0x02, 0x02, 0x02, // touch_interaction: 3× TOUCH_INTERACTION_MODE_USER
		0x00, 0x00, // pointabilities string16 ""
		0x00, // wear_bar_params absent
	];

    /// Protocol 43 variant: image defs lose the animation byte (4×) and the
    /// legacy `place_param2` u8 is appended after `short_description` — 113
    /// bytes (asserted field-wise in `item_definition_pv43_quirks`).

	#[test]
	fn item_definition_default_serializes_pv51_byte_exact() {
		let def = ItemDefinition::new();
		let mut os = Writer::new();
		def.serialize(&mut os, 51);
		assert_eq!(os.len(), 116);
		assert_eq!(os.as_slice(), EXPECTED_PV51.as_slice());
	}

	#[test]
	fn item_definition_default_roundtrips_pv51() {
		let mut def = ItemDefinition::new();
		def.name = "test:item".into();
		def.description = "A test".into();
		def.place_param2 = Some(3);
		def.wallmounted_rotate_vertical = true;
		let mut os = Writer::new();
		def.serialize(&mut os, 51);
		let mut rd = Reader::new(os.as_slice());
		let mut out = ItemDefinition::new();
		out.de_serialize(&mut rd, 51).unwrap();
		assert_eq!(def, out);
		assert!(rd.is_eof());
	}

	#[test]
	fn item_definition_pv43_quirks() {
		let def = ItemDefinition::new();
		let mut os = Writer::new();
		def.serialize(&mut os, 43);
		assert_eq!(os.len(), 113, "pv43: no 4 animation bytes, +1 legacy place_param2");
		// pv<51: image defs are a bare string16 (animation omitted):
		// inventory_image + wield_image + the two overlays, all ""
		assert_eq!(&os.as_slice()[5..9], &[0x00, 0x00, 0x00, 0x00]);
		assert_eq!(&os.as_slice()[72..76], &[0x00, 0x00, 0x00, 0x00]);
		// legacy place_param2 byte present (0) right after short_description
		assert_eq!(os.as_slice()[76], 0x00);
		// and the >=43 present-flag still follows the sounds
		assert_eq!(os.as_slice()[105], 0x00);
		// touch_interaction + pointabilities + wear-bar tail
		assert_eq!(&os.as_slice()[107..113], &[0x02, 0x02, 0x02, 0x00, 0x00, 0x00]);
	}

	#[test]
	fn item_definition_pv43_animation_omitted_and_first_frame_extracted() {
		let mut def = ItemDefinition::new();
		def.inventory_image.name = "default_stone.png".into();
		def.inventory_image.animation.type_ = TileAnimationType::Sheet2D;
		def.inventory_image.animation.sheet_2d = Some((4, 2, 0.5));
		let mut os = Writer::new();
		def.serialize(&mut os, 43);
		let mut rd = Reader::new(os.as_slice());
		let _ = rd.u8().unwrap();
		let _ = rd.u8().unwrap();
		let _ = rd.string16().unwrap(); // name
		let _ = rd.string16().unwrap(); // description
		let inv = rd.string16().unwrap();
		assert_eq!(
			inv, "default_stone.png^[sheet:4x2:0,0",
			"pv<51 sends the first frame"
		);
	}

	#[test]
	fn item_definition_pv51_sends_animation() {
		let mut def = ItemDefinition::new();
		def.inventory_image.name = "default_stone.png^[verticalframe:4:2".into();
		def.inventory_image.animation.type_ = TileAnimationType::Sheet2D;
		def.inventory_image.animation.sheet_2d = Some((4, 2, 0.5));
		let mut os = Writer::new();
		def.serialize(&mut os, 51);
		let mut rd = Reader::new(os.as_slice());
		let _ = rd.u8().unwrap();
		let _ = rd.u8().unwrap();
		let _ = rd.string16().unwrap(); // ItemDefinition::name
		let _ = rd.string16().unwrap(); // description
		let inv = rd.string16().unwrap();
		assert_eq!(inv, "default_stone.png^[verticalframe:4:2");
		assert_eq!(rd.u8().unwrap(), 2, "TAT_SHEET_2D");
		assert_eq!(rd.u8().unwrap(), 4);
		assert_eq!(rd.u8().unwrap(), 2);
		assert_eq!(rd.f32().unwrap(), 0.5);
	}

	#[test]
	fn item_def_manager_serialize_buffer_exact() {
		let mut mgr = ItemDefManager::new();
		let mut def = ItemDefinition::new();
		def.name = "default:pick_stone".into();
		mgr.register_item(&def);
		mgr.register_alias("a", "b");
		let mut os = Writer::new();
		mgr.serialize(&mut os, 51);
		let buf = os.as_slice();
		// Structural byte-exact framing: version 0, count 5 (the four builtin
		// defs registered by ItemDefManager::new + ours), each def wrapped in
		// a string16, then the alias list "a" -> "b".
		assert_eq!(buf[0], 0x00, "manager version");
		assert_eq!(&buf[1..3], &[0x00, 0x05], "count");
		let mut rd = Reader::new(&buf[3..]);
		let mut wraps: Vec<Vec<u8>> = Vec::new();
		for _ in 0..5 {
			wraps.push(rd.string16_bytes().unwrap());
		}
		assert_eq!(rd.u16().unwrap(), 1, "alias count");
		assert_eq!(
			&rd.take(rd.remaining()).unwrap(),
			&[0x00, 0x01, b'a', 0x00, 0x01, b'b'],
			"alias list bytes"
		);
		// The registered def's wrapper is byte-exact against the def's own
		// serialization (proven byte-exact above at 116 bytes pv51).
		let mut def_os = Writer::new();
		def.serialize(&mut def_os, 51);
		assert!(wraps.contains(&def_os.as_slice().to_vec()));
	}

	#[test]
	fn item_def_manager_roundtrip() {
		let mut mgr = ItemDefManager::new();
		let mut def = ItemDefinition::new();
		def.name = "default:pick_stone".into();
		def.type_ = ItemType::Tool;
		mgr.register_item(&def);
		mgr.register_alias("old:pick", "default:pick_stone");
		let mut os = Writer::new();
		mgr.serialize(&mut os, 51);
		let mut rd = Reader::new(os.as_slice());
		let mut out = ItemDefManager::new();
		out.de_serialize(&mut rd, 51).unwrap();
		assert_eq!(out.get("old:pick").name, "default:pick_stone");
		assert!(out.is_known("default:pick_stone"));
		assert_eq!(mgr.get_all(), out.get_all());
	}
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tool_tests {
	use super::*;

	#[test]
	fn item_definition_tool_caps_and_wear_bar_roundtrip() {
		let mut def = ItemDefinition::new();
		def.name = "default:pick_stone".into();
		def.type_ = ItemType::Tool;
		let mut tc = ToolCapabilities::default();
		tc.full_punch_interval = 1.2;
		tc.max_drop_level = 3;
		tc.punch_attack_uses = 17;
		def.tool_capabilities = Some(tc);
		def.wear_bar_params = Some(crate::tool::WearBarParams::from_color(
			luanti_irr::SColor::from_u32(0xFF00FF00),
		));

		let mut os = Writer::new();
		def.serialize(&mut os, 51);
		let mut rd = Reader::new(os.as_slice());
		let mut out = ItemDefinition::new();
		out.de_serialize(&mut rd, 51).unwrap();
		let out_tc = out.tool_capabilities.expect("tool caps survive");
		assert_eq!(
			out_tc.full_punch_interval, def.tool_capabilities.as_ref().unwrap().full_punch_interval
		);
		assert_eq!(out_tc.punch_attack_uses, 17);
		assert_eq!(out.wear_bar_params, def.wear_bar_params);
		assert!(rd.is_eof());

		// The embedded tool_capabilities string16 payload is byte-exact with
		// tool.rs's own serialization (v5 at proto >= 38 incl. punch uses).
		let mut direct = Writer::new();
		def.tool_capabilities.as_ref().unwrap().serialize(&mut direct, 51);
		let mut rd2 = Reader::new(os.as_slice());
		let _ = rd2.u8().unwrap(); // def version
		let _ = rd2.u8().unwrap(); // type
		let _ = rd2.string16().unwrap(); // name
		let _ = rd2.string16().unwrap(); // description
		for _ in 0..2 {
			let _ = rd2.string16().unwrap(); // inv/wield image
			let _ = rd2.u8().unwrap(); // animation byte
		}
		let _ = rd2.take(12).unwrap(); // wield_scale
		let _ = rd2.s16().unwrap();
		let _ = rd2.u8().unwrap();
		let _ = rd2.u8().unwrap();
		let embedded = rd2.string16_bytes().unwrap();
		assert_eq!(embedded, direct.as_slice());
		assert_eq!(embedded[0], 5, "ToolCapabilities v5 at proto >= 38");

		// proto 37 → ToolCapabilities v4 and no punch_attack_uses field.
		let mut os37 = Writer::new();
		def.serialize(&mut os37, 37);
		let mut direct37 = Writer::new();
		def.tool_capabilities.as_ref().unwrap().serialize(&mut direct37, 37);
		assert_eq!(direct37.as_slice()[0], 4, "ToolCapabilities v4 at proto 37");
		let _ = os37;
	}
}
