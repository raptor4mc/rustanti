// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2010-2013 celeron55, Perttu Ahola <celeron55@gmail.com>
// Copyright (C) 2013 Kahrl <kahrl@gmx.net>
//
//! Rust port of src/itemdef.{h,cpp}.

use std::collections::HashMap;

use crate::compat::{
	itemgroup_get, Pointabilities, SColor, SoundSpec, TileAnimationParams, V3f,
};
use crate::tool::ToolCapabilities;
use crate::wire::{err, Reader, Result, SerializationError, Writer};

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
		self.animation.type_ = crate::compat::TileAnimationType::None;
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
		self.animation.serialize(os, protocol_version);
	}

	pub fn de_serialize(&mut self, is: &mut Reader<'_>, protocol_version: u16) -> Result<()> {
		self.name = is.string16()?;
		if protocol_version < 51 {
			return Ok(());
		}
		self.animation.de_serialize(is, protocol_version)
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

	pub groups: crate::compat::ItemGroupList,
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
			groups: crate::compat::ItemGroupList::new(),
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
		self.sound_place.serialize_simple(os, protocol_version);
		self.sound_place_failed.serialize_simple(os, protocol_version);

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

		self.sound_use.serialize_simple(os, protocol_version);
		self.sound_use_air.serialize_simple(os, protocol_version);

		os.u8(self.place_param2.is_some() as u8); // protocol_version >= 43
		if let Some(p) = self.place_param2 {
			os.u8(p);
		}

		os.u8(self.wallmounted_rotate_vertical as u8);
		self.touch_interaction.serialize(os);

		let mut pointabilities_buf = Writer::new();
		if let Some(p) = &self.pointabilities {
			p.serialize(&mut pointabilities_buf);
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

		self.sound_place.de_serialize_simple(is, protocol_version)?;
		self.sound_place_failed.de_serialize_simple(is, protocol_version)?;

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

			self.sound_use.de_serialize_simple(is, protocol_version)?;
			self.sound_use_air.de_serialize_simple(is, protocol_version)?;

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
				p.de_serialize(&mut tmp)?;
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
