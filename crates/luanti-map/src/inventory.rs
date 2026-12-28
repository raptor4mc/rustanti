// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2010-2013 celeron55, Perttu Ahola <celeron55@gmail.com>
//
//! Rust port of src/inventory.{h,cpp}.

use crate::itemdef::{ItemDefManager, ItemDefManagerLike, ItemImageDef, ItemType, V3f};
use crate::itemstackmetadata::ItemStackMetadata;
use crate::wire::{
	err, stoi, strtol, Result, SerializationError, TextCursor, Writer,
};

// ---------------------------------------------------------------------------
// Legacy MaterialItem translation (content_mapnode.cpp / nameidmapping)
// ---------------------------------------------------------------------------

/// content_t values from content_mapnode.cpp (legacy ids)
const CONTENT_GRASS: u16 = 0x800;
const CONTENT_TREE: u16 = 0x801;
const CONTENT_LEAVES: u16 = 0x802;
const CONTENT_GRASS_FOOTSTEPS: u16 = 0x803;
const CONTENT_MESE: u16 = 0x804;
const CONTENT_MUD: u16 = 0x805;
const CONTENT_CLOUD: u16 = 0x806;
const CONTENT_COALSTONE: u16 = 0x807;
const CONTENT_WOOD: u16 = 0x808;
const CONTENT_SAND: u16 = 0x809;
const CONTENT_COBBLE: u16 = 0x80a;
const CONTENT_STEEL: u16 = 0x80b;
const CONTENT_GLASS: u16 = 0x80c;
const CONTENT_MOSSYCOBBLE: u16 = 0x80d;
const CONTENT_GRAVEL: u16 = 0x80e;
const CONTENT_SANDSTONE: u16 = 0x80f;
const CONTENT_CACTUS: u16 = 0x810;
const CONTENT_BRICK: u16 = 0x811;
const CONTENT_CLAY: u16 = 0x812;
const CONTENT_PAPYRUS: u16 = 0x813;
const CONTENT_BOOKSHELF: u16 = 0x814;

const CONTENT_AIR: u16 = 126;
const CONTENT_IGNORE: u16 = 127;

/// A conversion table for backwards compatibility.
/// Maps <=v19 content types to current ones.
/// Should never be touched.
const TRANS_TABLE_19: [(u16, u16); 21] = [
	(CONTENT_GRASS, 1),
	(CONTENT_TREE, 4),
	(CONTENT_LEAVES, 5),
	(CONTENT_GRASS_FOOTSTEPS, 6),
	(CONTENT_MESE, 7),
	(CONTENT_MUD, 8),
	(CONTENT_CLOUD, 10),
	(CONTENT_COALSTONE, 11),
	(CONTENT_WOOD, 12),
	(CONTENT_SAND, 13),
	(CONTENT_COBBLE, 18),
	(CONTENT_STEEL, 19),
	(CONTENT_GLASS, 20),
	(CONTENT_MOSSYCOBBLE, 22),
	(CONTENT_GRAVEL, 23),
	(CONTENT_SANDSTONE, 24),
	(CONTENT_CACTUS, 25),
	(CONTENT_BRICK, 26),
	(CONTENT_CLAY, 27),
	(CONTENT_PAPYRUS, 28),
	(CONTENT_BOOKSHELF, 29),
];

fn content_translate_from_19_to_internal(c_from: u16) -> u16 {
	for tt in &TRANS_TABLE_19 {
		if tt.1 == c_from {
			return tt.0;
		}
	}
	c_from
}

/// content_mapnode_get_name_id_mapping: (id, name) pairs
pub fn content_mapnode_get_name_id_mapping() -> Vec<(u16, &'static str)> {
	vec![
		(0, "default:stone"),
		(2, "default:water_flowing"),
		(3, "default:torch"),
		(9, "default:water_source"),
		(14, "default:sign_wall"),
		(15, "default:chest"),
		(16, "default:furnace"),
		(17, "default:chest_locked"),
		(21, "default:fence_wood"),
		(30, "default:rail"),
		(31, "default:ladder"),
		(32, "default:lava_flowing"),
		(33, "default:lava_source"),
		(0x800, "default:dirt_with_grass"),
		(0x801, "default:tree"),
		(0x802, "default:leaves"),
		(0x803, "default:dirt_with_grass_footsteps"),
		(0x804, "default:mese"),
		(0x805, "default:dirt"),
		(0x806, "default:cloud"),
		(0x807, "default:coalstone"),
		(0x808, "default:wood"),
		(0x809, "default:sand"),
		(0x80a, "default:cobble"),
		(0x80b, "default:steelblock"),
		(0x80c, "default:glass"),
		(0x80d, "default:mossycobble"),
		(0x80e, "default:gravel"),
		(0x80f, "default:sandstone"),
		(0x810, "default:cactus"),
		(0x811, "default:brick"),
		(0x812, "default:clay"),
		(0x813, "default:papyrus"),
		(0x814, "default:bookshelf"),
		(0x815, "default:jungletree"),
		(0x816, "default:junglegrass"),
		(0x817, "default:nyancat"),
		(0x818, "default:nyancat_rainbow"),
		(0x819, "default:apple"),
		(0x820, "default:sapling"),
		// Static types
		(CONTENT_IGNORE, "ignore"),
		(CONTENT_AIR, "air"),
	]
}

fn legacy_name_for(material: u16) -> Option<&'static str> {
	content_mapnode_get_name_id_mapping()
		.into_iter()
		.find(|(id, _)| *id == material)
		.map(|(_, name)| name)
}

// ---------------------------------------------------------------------------
// Strfnd (util/strfnd.h), only the operations the legacy parsers use
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct Strfnd {
	base: Vec<u8>,
	pos: usize,
}

impl Strfnd {
	fn new(s: &str) -> Self {
		Strfnd { base: s.as_bytes().to_vec(), pos: 0 }
	}

	fn start(&mut self, s: &str) {
		self.base = s.as_bytes().to_vec();
		self.pos = 0;
	}

	fn next(&mut self, delim: &str) -> String {
		let d = delim.as_bytes();
		let start = self.pos;
		let mut end = self.base.len();
		let mut i = self.pos;
		while i < self.base.len() {
			if d.contains(&self.base[i]) {
				end = i;
				i += 1;
				break;
			}
			i += 1;
		}
		self.pos = i;
		String::from_utf8_lossy(&self.base[start..end]).into_owned()
	}

	fn skip_over(&mut self, delim: &str) {
		let d = delim.as_bytes();
		while self.pos < self.base.len() && d.contains(&self.base[self.pos]) {
			self.pos += 1;
		}
	}

	fn at_end(&self) -> bool {
		self.pos >= self.base.len()
	}
}

fn trim(s: &str) -> &str {
	// C++ trim removes leading/trailing whitespace
	s.trim_matches(|c: char| c == ' ' || c == '\t' || c == '\n' || c == '\r')
}

// ---------------------------------------------------------------------------
// ItemStack
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ItemStack {
	pub name: String,
	pub count: u16,
	pub wear: u16,
	pub metadata: ItemStackMetadata,
}

impl ItemStack {
	pub fn new(name: &str, count: u16, wear: u16, itemdef: &ItemDefManager) -> Self {
		let name = itemdef.get_alias(name);
		let mut stack = ItemStack {
			name,
			count,
			wear,
			metadata: ItemStackMetadata::new(),
		};
		if stack.name.is_empty() || stack.count == 0 {
			stack.clear();
		} else if itemdef.get(&stack.name).type_ == ItemType::Tool {
			stack.count = 1;
		}
		stack
	}

    /// ItemStack::serialize
	pub fn serialize(&self, os: &mut Writer, serialize_meta: bool) {
		if self.is_empty() {
			return;
		}

		// Check how many parts of the itemstring are needed
		let mut parts = 1;
		if !self.metadata.is_empty() {
			parts = 4;
		} else if self.wear != 0 {
			parts = 3;
		} else if self.count != 1 {
			parts = 2;
		}

		let name = crate::wire::serialize_json_string_if_needed(&self.name);
		os.raw(name.as_bytes());
		if parts >= 2 {
			os.raw(format!(" {}", self.count).as_bytes());
		}
		if parts >= 3 {
			os.raw(format!(" {}", self.wear).as_bytes());
		}
		if parts >= 4 {
			os.raw(b" ");
			if serialize_meta {
				self.metadata.serialize(os);
			} else {
				os.raw(
					format!("<metadata size={}>", self.metadata.size()).as_bytes(),
				);
			}
		}
	}

    /// ItemStack::deSerialize(std::istream&, itemdef)
	pub fn de_serialize(&mut self, is: &mut TextCursor<'_>, itemdef: Option<&ItemDefManager>) -> Result<()> {
		self.clear();

		// Read name
		self.name = is.json_string_if_needed()?;

		// Skip space
		let tmp = is.getline(b' ');
		if !tmp.is_empty() {
			return err("Unexpected text after item name");
		}

		if self.name == "MaterialItem" {
			// Obsoleted on 2011-07-30

			let mut material = is.read_u16_ws()?;
			let materialcount = is.read_u16_ws()?;
			// Convert old materials
			if material <= 0xff {
				material = content_translate_from_19_to_internal(material);
			}
			if material > 0xfff {
				return err("Too large material number");
			}
			// Convert old id to name
			self.name = legacy_name_for(material).unwrap_or("unknown_block").to_string();
			if self.name.is_empty() {
				self.name = "unknown_block".to_string();
			}
			if let Some(itemdef) = itemdef {
				self.name = itemdef.get_alias(&self.name);
			}
			self.count = materialcount;
		} else if self.name == "MaterialItem2" {
			// Obsoleted on 2011-11-16

			let material = is.read_u16_ws()?;
			let materialcount = is.read_u16_ws()?;
			if material > 0xfff {
				return err("Too large material number");
			}
			// Convert old id to name
			self.name = legacy_name_for(material).unwrap_or("unknown_block").to_string();
			if self.name.is_empty() {
				self.name = "unknown_block".to_string();
			}
			if let Some(itemdef) = itemdef {
				self.name = itemdef.get_alias(&self.name);
			}
			self.count = materialcount;
		} else if self.name == "node"
			|| self.name == "NodeItem"
			|| self.name == "MaterialItem3"
			|| self.name == "craft"
			|| self.name == "CraftItem"
		{
			// Obsoleted on 2012-01-07

			let all = String::from_utf8_lossy(&is.getline(b'\n')).into_owned();
			// First attempt to read inside ""
			let mut fnd = Strfnd::new(&all);
			fnd.next("\"");
			// If didn't skip to end, we have ""s
			if !fnd.at_end() {
				self.name = fnd.next("\"");
			} else {
				// No luck, just read a word then
				fnd.start(&all);
				self.name = fnd.next(" ");
			}
			fnd.skip_over(" ");
			if let Some(itemdef) = itemdef {
				self.name = itemdef.get_alias(&self.name);
			}
			let count_str = trim(&fnd.next("")).to_string();
			self.count = stoi(&count_str)? as u16;
			if self.count == 0 {
				self.count = 1;
			}
		} else if self.name == "MBOItem" {
			// Obsoleted on 2011-10-14
			return err("MBOItem not supported anymore");
		} else if self.name == "tool" || self.name == "ToolItem" {
			// Obsoleted on 2012-01-07

			let all = String::from_utf8_lossy(&is.getline(b'\n')).into_owned();
			// First attempt to read inside ""
			let mut fnd = Strfnd::new(&all);
			fnd.next("\"");
			// If didn't skip to end, we have ""s
			if !fnd.at_end() {
				self.name = fnd.next("\"");
			} else {
				// No luck, just read a word then
				fnd.start(&all);
				self.name = fnd.next(" ");
			}
			self.count = 1;
			// Then read wear
			fnd.skip_over(" ");
			if let Some(itemdef) = itemdef {
				self.name = itemdef.get_alias(&self.name);
			}
			self.wear = stoi(trim(&fnd.next("")))? as u16;
		} else {
			// The real thing

			if self.name.is_empty() && !is.is_eof() {
				// warning: "Empty name with trailing characters passed to
				// ItemStack." (upstream logs a warning, does not yet error)
			}

			// Apply item aliases
			if let Some(itemdef) = itemdef {
				self.name = itemdef.get_alias(&self.name);
			}

			// Read the count
			let count_str = String::from_utf8_lossy(&is.getline(b' ')).into_owned();
			if count_str.is_empty() {
				self.count = 1;
			} else {
				match strtol(&count_str) {
					Some((val, true)) => {
						self.count = val as i32 as u16;
						if self.count as i64 != val {
							// warning: "Out-of bounds stack count"
						}
					}
					_ => {
						// Read failed. Do not clear the stack.
						self.count = 1;
						// warning: "Failed to parse stack size"
					}
				}
			}

			// Read the wear
			let wear_str = String::from_utf8_lossy(&is.getline(b' ')).into_owned();
			if wear_str.is_empty() {
				// done
			} else {
				self.wear = stoi(&wear_str)? as u16;

				// Read metadata
				let mut meta_cur = TextCursor::new(is.data_at(is.pos()));
				self.metadata.de_serialize(&mut meta_cur)?;
			}
		}

		if self.name.is_empty() || self.count == 0 {
			self.clear();
		} else if let Some(itemdef) = itemdef {
			if itemdef.get(&self.name).type_ == ItemType::Tool {
				self.count = 1;
			}
		}

		Ok(())
	}

	pub fn de_serialize_str(&mut self, s: &str, itemdef: Option<&ItemDefManager>) -> Result<()> {
		let mut cur = TextCursor::new(s.as_bytes());
		self.de_serialize(&mut cur, itemdef)
	}

	pub fn get_item_string(&self, include_meta: bool) -> String {
		let mut os = Writer::new();
		self.serialize(&mut os, include_meta);
		String::from_utf8_lossy(os.as_slice()).into_owned()
	}

	pub fn get_description(&self, itemdef: &ItemDefManager) -> String {
		let mut desc = self.metadata.get_string("description");
		if desc.is_empty() {
			desc = self.get_definition(itemdef).description.clone();
		}
		if desc.is_empty() {
			self.name.clone()
		} else {
			desc
		}
	}

	pub fn get_short_description(&self, itemdef: &ItemDefManager) -> String {
		let mut desc = self.metadata.get_string("short_description");
		if desc.is_empty() {
			desc = self.get_definition(itemdef).short_description.clone();
		}
		if !desc.is_empty() {
			return desc;
		}
		// no short_description because of old server version or modified
		// builtin: return first line of description
		let full = self.get_description(itemdef);
		full.lines().next().unwrap_or("").to_string()
	}

	pub fn get_inventory_image(&self, itemdef: &ItemDefManager) -> ItemImageDef {
		let mut image = self.get_definition(itemdef).inventory_image.clone();
		let meta_image = self.metadata.get_string("inventory_image");
		if !meta_image.is_empty() {
			image = ItemImageDef::from_name(&meta_image);
		}
		image
	}

	pub fn get_inventory_overlay(&self, itemdef: &ItemDefManager) -> ItemImageDef {
		let mut image = self.get_definition(itemdef).inventory_overlay.clone();
		let meta_image = self.metadata.get_string("inventory_overlay");
		if !meta_image.is_empty() {
			image = ItemImageDef::from_name(&meta_image);
		}
		image
	}

	pub fn get_wield_image(&self, itemdef: &ItemDefManager) -> ItemImageDef {
		let mut image = self.get_definition(itemdef).wield_image.clone();
		let meta_image = self.metadata.get_string("wield_image");
		if !meta_image.is_empty() {
			image = ItemImageDef::from_name(&meta_image);
		}
		image
	}

	pub fn get_wield_overlay(&self, itemdef: &ItemDefManager) -> ItemImageDef {
		let mut image = self.get_definition(itemdef).wield_overlay.clone();
		let meta_image = self.metadata.get_string("wield_overlay");
		if !meta_image.is_empty() {
			image = ItemImageDef::from_name(&meta_image);
		}
		image
	}

	pub fn get_wield_scale(&self, itemdef: &ItemDefManager) -> V3f {
		let scale = self.metadata.get_string("wield_scale");
		str_to_v3f(&scale).unwrap_or(self.get_definition(itemdef).wield_scale)
	}

	pub fn is_empty(&self) -> bool {
		self.count == 0
	}

	pub fn clear(&mut self) {
		self.name = String::new();
		self.count = 0;
		self.wear = 0;
		self.metadata.clear();
	}

	pub fn add(&mut self, n: u16) {
		// C++ u16 addition wraps
		self.count = self.count.wrapping_add(n);
	}

	pub fn remove(&mut self, n: u16) {
		debug_assert!(self.count >= n); // Pre-condition
		self.count -= n;
		if self.count == 0 {
			self.clear(); // reset name, wear and metadata too
		}
	}

	// Maximum size of a stack
	pub fn get_stack_max(&self, itemdef: &ItemDefManager) -> u16 {
		itemdef.get(&self.name).stack_max
	}

	// Number of items that can be added to this stack
	pub fn free_space(&self, itemdef: &ItemDefManager) -> u16 {
		let max = self.get_stack_max(itemdef);
		if self.count >= max {
			return 0;
		}
		max - self.count
	}

	// Returns false if item is not known and cannot be used
	pub fn is_known(&self, itemdef: &ItemDefManager) -> bool {
		itemdef.is_known(&self.name)
	}

	// Returns a reference to the item definition, or a fallback one
	// (name="unknown") if the item is unknown.
	pub fn get_definition<'a>(&self, itemdef: &'a ItemDefManager) -> &'a crate::itemdef::ItemDefinition {
		itemdef.get(&self.name)
	}

	// Get tool digging properties, or those of the hand if not a tool
	pub fn get_tool_capabilities(
		&self,
		itemdef: &ItemDefManager,
		hand: Option<&ItemStack>,
	) -> crate::tool::ToolCapabilities {
		// Check for override
		if let Some(meta_item_cap) = self.metadata.get_tool_capabilities_override() {
			return meta_item_cap.clone();
		}

		let item_cap = itemdef.get(&self.name).tool_capabilities.as_ref();
		if let Some(cap) = item_cap {
			return cap.clone();
		}

		// Fall back to the hand's tool capabilities
		if let Some(hand) = hand {
			if let Some(hand_meta_item_cap) = hand.metadata.get_tool_capabilities_override() {
				return hand_meta_item_cap.clone();
			}

			let hand_cap = itemdef.get(&hand.name).tool_capabilities.as_ref();
			if let Some(cap) = hand_cap {
				return cap.clone();
			}
		}

		itemdef
			.get("")
			.tool_capabilities
			.clone()
			.unwrap_or_default()
	}

	pub fn get_wear_bar_params(&self, itemdef: &ItemDefManager) -> Option<crate::tool::WearBarParams> {
		if let Some(meta_override) = self.metadata.get_wear_bar_param_override() {
			return Some(meta_override.clone());
		}
		itemdef.get(&self.name).wear_bar_params.clone()
	}

	// Wear out (only tools)
	// Returns true if the item is (was) a tool
	pub fn add_wear(&mut self, amount: i32, itemdef: &ItemDefManager) -> bool {
		if self.get_definition(itemdef).type_ == ItemType::Tool {
			if amount > 65535 - self.wear as i32 {
				self.clear();
			} else if amount < -(self.wear as i32) {
				self.wear = 0;
			} else {
				self.wear += amount as u16;
			}
			return true;
		}

		false
	}

	// If possible, adds newitem to this item.
	// If cannot be added at all, returns the item back.
	// If can be added partly, decremented item is returned back.
	// If can be added fully, empty item is returned.
	pub fn add_item(&mut self, mut newitem: ItemStack, itemdef: &ItemDefManager) -> ItemStack {
		// If the item is empty or the position invalid, bail out
		if newitem.is_empty() {
			// nothing can be added trivially
		}
		// If this is an empty item, it's an easy job.
		else if self.is_empty() {
            *self = newitem.clone();
			newitem.clear();
		}
		// If item name or metadata differs, bail out
		else if self.name != newitem.name || self.metadata != newitem.metadata {
			// cannot be added
		}
		// If the item fits fully, add counter and delete it
		else if newitem.count <= self.free_space(itemdef) {
			self.add(newitem.count);
			newitem.clear();
		}
		// Else the item does not fit fully. Add all that fits and return
		// the rest.
		else {
			let freespace = self.free_space(itemdef);
			self.add(freespace);
			newitem.remove(freespace);
		}

		newitem
	}

	// Checks whether newitem could be added.
	// If restitem is Some, it receives the part of newitem that
	// would be left over after adding.
	pub fn item_fits(
		&self,
		mut newitem: ItemStack,
		mut restitem: Option<&mut ItemStack>,
		itemdef: &ItemDefManager,
	) -> bool {
		// If the item is empty or the position invalid, bail out
		if newitem.is_empty() {
			// nothing can be added trivially
		}
		// If this is an empty item, it's an easy job.
		else if self.is_empty() {
			newitem.clear();
		}
		// If item name or metadata differs, bail out
		else if self.name != newitem.name || self.metadata != newitem.metadata {
			// cannot be added
		}
		// If the item fits fully, delete it
		else if newitem.count <= self.free_space(itemdef) {
			newitem.clear();
		}
		// Else the item does not fit fully. Return the rest.
		else {
			let freespace = self.free_space(itemdef);
			newitem.remove(freespace);
		}

		let fits = newitem.is_empty();
		if let Some(rest) = restitem {
            *rest = newitem;
		}
		fits
	}

	// Checks if another itemstack would stack with this one.
	// Does not check if the item actually fits in the stack.
	pub fn stacks_with(&self, other: &ItemStack) -> bool {
		self.name == other.name && self.wear == other.wear && self.metadata == other.metadata
	}

	// Takes some items.
	// If there are not enough, takes as many as it can.
	// Returns empty item if couldn't take any.
	pub fn take_item(&mut self, takecount: u32) -> ItemStack {
		if takecount == 0 || self.count == 0 {
			return ItemStack::default();
		}

		let mut result = self.clone();
		if takecount >= self.count as u32 {
			// Take all
			self.clear();
		} else {
			// Take part
			self.remove(takecount as u16);
			result.count = takecount as u16;
		}
		result
	}

	// Similar to take_item, but keeps this ItemStack intact.
	pub fn peek_item(&self, peekcount: u32) -> ItemStack {
		if peekcount == 0 || self.count == 0 {
			return ItemStack::default();
		}

		let mut result = self.clone();
		if peekcount < self.count as u32 {
			result.count = peekcount as u16;
		}
		result
	}
}

// ---------------------------------------------------------------------------
// InventoryList
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct InventoryList {
	items: Vec<ItemStack>,
	name: String,
	// always the same as items.len()
	#[allow(dead_code)]
	size: u32,
	width: u32,
	// NOTE: the C++ m_itemdef pointer is not stored here; Rust ItemStack
	// operations take the manager explicitly.
	dirty: bool,
}

impl PartialEq for InventoryList {
	fn eq(&self, other: &Self) -> bool {
		if self.items.len() as u32 != other.get_size() {
			return false;
		}
		if self.width != other.width {
			return false;
		}
		if self.name != other.name {
			return false;
		}
		for i in 0..self.items.len() {
			if self.items[i] != other.items[i] {
				return false;
			}
		}
		true
	}
}

impl InventoryList {
	pub fn new(name: &str, size: u32) -> Self {
		let mut list = InventoryList {
			items: Vec::new(),
			name: name.to_string(),
			size,
			width: 0,
			dirty: true,
		};
		list.clear_items();
		list
	}

	pub fn clear_items(&mut self) {
		self.items.clear();
		for _ in 0..self.size {
			self.items.push(ItemStack::default());
		}
		self.set_modified(true);
	}

	pub fn set_size(&mut self, newsize: u32) {
		if newsize as usize == self.items.len() {
			return;
		}

		self.items.resize_with(newsize as usize, ItemStack::default);
		self.size = newsize;
		self.set_modified(true);
	}

	pub fn set_width(&mut self, newwidth: u32) {
		self.width = newwidth;
		self.set_modified(true);
	}

	pub fn set_name(&mut self, name: &str) {
		self.name = name.to_string();
		self.set_modified(true);
	}

    /// InventoryList::serialize
	pub fn serialize(&self, os: &mut Writer, _incremental: bool) {
		os.raw(format!("Width {}\n", self.width).as_bytes());

		for item in &self.items {
			if item.is_empty() {
				os.raw(b"Empty");
			} else {
				os.raw(b"Item ");
				item.serialize(os, true);
			}
			os.raw(b"\n");
		}

		os.raw(b"EndInventoryList\n");
	}

    /// InventoryList::deSerialize
	pub fn de_serialize(&mut self, is: &mut TextCursor<'_>, itemdef: Option<&ItemDefManager>) -> Result<()> {
		self.set_modified(true);

		let mut item_i: u32 = 0;
		self.width = 0;

		while !is.is_eof() {
			let line = String::from_utf8_lossy(&is.getline(b'\n')).into_owned();

			let mut cur = TextCursor::new(line.as_bytes());
			let name = String::from_utf8_lossy(&cur.getline(b' ')).into_owned();

			if name == "EndInventoryList" || name == "end" {
				// If partial incremental: Clear leftover items (should not
				// happen!)
				for item in self.items.iter_mut().skip(item_i as usize) {
					item.clear();
				}
				return Ok(());
			}

			if name == "Width" {
				let rest = String::from_utf8_lossy(cur.data_at(cur.pos())).to_string();
				match strtol(&rest) {
					Some((v, _)) => self.width = v as u32,
					None => return err("incorrect width property"),
				}
			} else if name == "Item" {
				if item_i >= self.get_size() {
					return err("too many items");
				}
				let mut item = ItemStack::default();
				let rest = cur.data_at(cur.pos());
				let mut item_cur = TextCursor::new(rest);
				item.de_serialize(&mut item_cur, itemdef)?;
				self.items[item_i as usize] = item;
				item_i += 1;
			} else if name == "Empty" {
				if item_i >= self.get_size() {
					return err("too many items");
				}
				self.items[item_i as usize].clear();
				item_i += 1;
			} else if name == "Keep" {
				item_i += 1; // Unmodified item
			}
		}

		// Contents given to deSerialize() were not terminated properly:
		// throw error.
		Err(SerializationError(format!(
			"Malformatted inventory list. list={}, read {} of {} ItemStacks.",
			self.name, item_i, self.get_size()
		)))
	}

	pub fn get_name(&self) -> &str {
		&self.name
	}

	pub fn get_size(&self) -> u32 {
		self.items.len() as u32
	}

	pub fn get_width(&self) -> u32 {
		self.width
	}

	// Count used slots
	pub fn get_used_slots(&self) -> u32 {
		self.items.iter().filter(|item| !item.is_empty()).count() as u32
	}

	// Get reference to item
	pub fn get_item(&self, i: u32) -> Result<&ItemStack> {
		if (i as usize) >= self.items.len() {
			return err("InventoryList::getItem: index out of range");
		}
		Ok(&self.items[i as usize])
	}

	pub fn get_item_mut(&mut self, i: u32) -> Result<&mut ItemStack> {
		if (i as usize) >= self.items.len() {
			return err("InventoryList::getItem: index out of range");
		}
		Ok(&mut self.items[i as usize])
	}

	// Get reference to all items
	pub fn get_items(&self) -> &[ItemStack] {
		&self.items
	}

	// Returns old item. Parameter can be an empty item.
	pub fn change_item(&mut self, i: u32, newitem: &ItemStack) -> ItemStack {
		if i as usize >= self.items.len() {
			return newitem.clone();
		}

		let olditem = self.items[i as usize].clone();
		if olditem != *newitem {
			self.items[i as usize] = newitem.clone();
			self.set_modified(true);
		}
		olditem
	}

	// Delete item
	pub fn delete_item(&mut self, i: u32) {
		if let Ok(item) = self.get_item_mut(i) {
			item.clear();
		}
		self.set_modified(true);
	}

	// Adds an item to a suitable place. Returns leftover item (possibly
	// empty).
	pub fn add_item(&mut self, newitem: &ItemStack, itemdef: &ItemDefManager) -> ItemStack {
		let mut newitem = newitem.clone();

		if newitem.is_empty() {
			return newitem;
		}

		/*
			First try to find if it could be added to some existing items
        */
		for i in 0..self.items.len() {
			// Ignore empty slots
			if self.items[i].is_empty() {
				continue;
			}
			// Try adding
			let slot = &mut self.items[i];
			newitem = slot.add_item(newitem, itemdef);
			if newitem.is_empty() {
				self.set_modified(true);
				return newitem; // All was eaten
			}
		}

		/*
			Then try to add it to empty slots
        */
		for i in 0..self.items.len() {
			// Ignore unempty slots
			if !self.items[i].is_empty() {
				continue;
			}
			// Try adding
			let slot = &mut self.items[i];
			newitem = slot.add_item(newitem, itemdef);
			if newitem.is_empty() {
				self.set_modified(true);
				return newitem; // All was eaten
			}
		}

		self.set_modified(true);
		// Return leftover
		newitem
	}

	// If possible, adds item to given slot.
	// If cannot be added at all, returns the item back.
	// If can be added partly, decremented item is returned back.
	// If can be added fully, empty item is returned.
	pub fn add_item_at(&mut self, i: u32, newitem: &ItemStack, itemdef: &ItemDefManager) -> ItemStack {
		if i as usize >= self.items.len() {
			return newitem.clone();
		}

		let leftover = self.items[i as usize].add_item(newitem.clone(), itemdef);
		if leftover != *newitem {
			self.set_modified(true);
		}
		leftover
	}

	// Checks whether the item could be added to the given slot
	pub fn item_fits_at(
		&self,
		i: u32,
		newitem: &ItemStack,
		mut restitem: Option<&mut ItemStack>,
		itemdef: &ItemDefManager,
	) -> bool {
		if i as usize >= self.items.len() {
			if let Some(rest) = restitem.as_deref_mut() {
                *rest = newitem.clone();
			}
			return false;
		}

		self.items[i as usize].item_fits(newitem.clone(), restitem, itemdef)
	}

	// Checks whether there is room for a given item
	pub fn room_for_item(&self, item_: &ItemStack, itemdef: &ItemDefManager) -> bool {
		let mut item = item_.clone();
		let mut leftover = ItemStack::default();
		for i in 0..self.items.len() as u32 {
			if self.item_fits_at(i, &item, Some(&mut leftover), itemdef) {
				return true;
			}
			item = leftover.clone();
		}
		false
	}

	// Checks whether the given count of the given item
	// exists in this inventory list.
	// If match_meta is false, only the items' names are compared.
	pub fn contains_item(&self, item: &ItemStack, match_meta: bool) -> bool {
		let mut count = item.count;
		if count == 0 {
			return true;
		}

		for i in self.items.iter().rev() {
			if count == 0 {
				break;
			}
			if i.name == item.name && (!match_meta || i.metadata == item.metadata) {
				if i.count >= count {
					return true;
				}

				count -= i.count;
			}
		}
		false
	}

	// Removes the given count of the given item name from
	// this inventory list. Walks the list in reverse order.
	// If not as many items exist as requested, removes as
	// many as possible.
	// Returns the items that were actually removed.
	pub fn remove_item(&mut self, item: &ItemStack, match_meta: bool, itemdef: &ItemDefManager) -> ItemStack {
		let mut removed = ItemStack::default();
		for i in self.items.iter_mut().rev() {
			if i.name == item.name && (!match_meta || i.metadata == item.metadata) {
				let still_to_remove = (item.count - removed.count) as u32;
				let taken = i.take_item(still_to_remove);
				let leftover = removed.add_item(taken, itemdef);
				// Allow oversized stacks
				removed.count = removed.count.wrapping_add(leftover.count);

				if removed.count == item.count {
					break;
				}
			}
		}
		if !removed.is_empty() {
			self.set_modified(true);
		}
		removed
	}

	// Takes some items from a slot.
	// If there are not enough, takes as many as it can.
	// Returns empty item if couldn't take any.
	pub fn take_item_at(&mut self, i: u32, takecount: u32) -> ItemStack {
		if i as usize >= self.items.len() {
			return ItemStack::default();
		}

		let taken = self.items[i as usize].take_item(takecount);
		if !taken.is_empty() {
			self.set_modified(true);
		}
		taken
	}

    /// moveItemSomewhere: like move_item, but without a fixed destination
    /// index. `dest = None` means the same list (in-place move).
    /// also with optional rollback recording
	pub fn move_item_somewhere(
		&mut self,
		i: u32,
		mut dest: Option<&mut InventoryList>,
		count: u32,
		itemdef: &ItemDefManager,
	) {
		// Take item from source list
		let item1;
		if count == 0 {
			item1 = self.change_item(i, &ItemStack::default());
		} else {
			item1 = self.take_item_at(i, count);
		}

		if item1.is_empty() {
			return;
		}

		let leftover = match dest {
			Some(d) => d.add_item(&item1, itemdef),
			None => self.add_item(&item1, itemdef),
		};

		if !leftover.is_empty() {
			// Add the remaining part back to the source item
			// do NOT use addItem to allow oversized stacks!
			let mut leftover = leftover;
			let cur_count = self.get_item(i).map(|s| s.count).unwrap_or(0);
			leftover.add(cur_count);
			self.change_item(i, &leftover);
		}
	}

    /// moveItem: Move an item to a different list (or a different stack in
    /// the same list). count is the maximum number of items to move (0 for
    /// everything); returns the moved stack.
    ///
    /// `dest = None` means the destination is this same list.
	pub fn move_item(
		&mut self,
		i: u32,
		mut dest: Option<&mut InventoryList>,
		dest_i: u32,
		count: u32,
		swap_if_needed: bool,
		mut did_swap: Option<&mut bool>,
		itemdef: &ItemDefManager,
	) -> ItemStack {
		let mut moved = ItemStack::default();
		if dest.is_none() && i == dest_i {
			return moved;
		}

		// Take item from source list
		if count == 0 {
			moved = self.change_item(i, &ItemStack::default());
		} else {
			moved = self.take_item_at(i, count);
		}

		// Try to add the item to destination list
		let mut leftover = match dest.as_deref_mut() {
			Some(d) => d.add_item_at(dest_i, &moved, itemdef),
			None => self.add_item_at(dest_i, &moved, itemdef),
		};

		// If something is returned, the item was not fully added
		if !leftover.is_empty() {
			// Keep track of how many we actually moved
			moved.remove(leftover.count);

			// Add any leftover stack back to the source stack.
			let src_count = self.get_item(i).map(|s| s.count).unwrap_or(0);
			leftover.add(src_count); // leftover + source count
			self.change_item(i, &leftover); // do NOT use addItem to allow oversized stacks!
			leftover.clear();

			// Swap if no items could be moved
			if moved.is_empty() && swap_if_needed {
				// Tell that we swapped
				if let Some(flag) = did_swap {
                    *flag = true;
				}
				// Take item from source list
				moved = self.change_item(i, &ItemStack::default());
				// Adding was not possible, swap the items.
				let item2 = match dest {
					Some(d) => d.change_item(dest_i, &moved),
					None => self.change_item(dest_i, &moved),
				};
				// Put item from destination list to the source list
				self.change_item(i, &item2);
			}
		}

		moved
	}

	pub fn check_modified(&self) -> bool {
		self.dirty
	}

	pub fn set_modified(&mut self, dirty: bool) {
		self.dirty = dirty;
	}
}

// ---------------------------------------------------------------------------
// Inventory
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
pub struct Inventory {
	lists: Vec<InventoryList>,
	dirty: bool,
}

impl PartialEq for Inventory {
	fn eq(&self, other: &Self) -> bool {
		if self.lists.len() != other.lists.len() {
			return false;
		}
		for (a, b) in self.lists.iter().zip(other.lists.iter()) {
			if a != b {
				return false;
			}
		}
		true
	}
}

impl Inventory {
	pub fn new() -> Self {
		Inventory { lists: Vec::new(), dirty: true }
	}

	pub fn clear(&mut self) {
		self.lists.clear();
		self.set_modified(true);
	}

    /// Inventory::serialize
    /// Never ever serialize to disk using `incremental`!
	pub fn serialize(&self, os: &mut Writer, incremental: bool) {
		for list in &self.lists {
			if !incremental || list.check_modified() {
				os.raw(
					format!("List {} {}\n", list.get_name(), list.get_size()).as_bytes(),
				);
				list.serialize(os, incremental);
			} else {
				os.raw(format!("KeepList {}\n", list.get_name()).as_bytes());
			}
		}

		os.raw(b"EndInventory\n");
	}

    /// Inventory::deSerialize
	pub fn de_serialize(&mut self, is: &mut TextCursor<'_>, itemdef: Option<&ItemDefManager>) -> Result<()> {
		let mut new_lists: Vec<usize> = Vec::new();

		while !is.is_eof() {
			let line = String::from_utf8_lossy(&is.getline(b'\n')).into_owned();
			let mut cur = TextCursor::new(line.as_bytes());
			let name = String::from_utf8_lossy(&cur.getline(b' ')).into_owned();

			if name == "EndInventory" || name == "end" {
				// Remove all lists that were not sent
				let mut keep: Vec<InventoryList> = Vec::new();
				let mut removed = false;
				for (idx, list) in self.lists.drain(..).enumerate() {
					if new_lists.contains(&idx) {
						keep.push(list);
					} else {
						removed = true;
					}
				}
				self.lists = keep;
				if removed {
					self.set_modified(true);
				}
				return Ok(());
			}

			if name == "List" {
				let listname = String::from_utf8_lossy(&cur.getline(b' ')).into_owned();
				let rest = String::from_utf8_lossy(cur.data_at(cur.pos())).to_string();
				let listsize = match strtol(trim(&rest)) {
					Some((v, _)) => v as u32,
					None => return err("Malformatted inventory (damaged?)."),
				};

				let existing_index = self.get_list_index(&listname);
				let create_new = existing_index.is_none();
				let index = match existing_index {
					Some(idx) => {
						self.lists[idx].set_size(listsize);
						idx
					}
					None => {
						self.lists.push(InventoryList::new(&listname, listsize));
						self.lists.len() - 1
					}
				};

				{
					let list = &mut self.lists[index];
					list.de_serialize(is, itemdef)?;
				}

				new_lists.push(index);
				if create_new {
					// already pushed above
				}
			} else if name == "KeepList" {
				// Incrementally sent list
				let listname = String::from_utf8_lossy(&cur.getline(b' ')).into_owned();

				match self.get_list_index(&listname) {
					Some(idx) => new_lists.push(idx),
					None => {
						// error: "Tried to keep list ... which is
						// non-existent." (upstream logs and continues)
					}
				}
			}
			// Any additional fields will throw errors when received by a
			// client older than PROTOCOL_VERSION 38
		}

		// Contents given to deSerialize() were not terminated properly:
		// throw error.
		Err(SerializationError(format!(
			"Malformatted inventory (damaged?). {} lists read.",
			self.lists.len()
		)))
	}

    /// Creates a new list if none exists or truncates existing lists
	pub fn add_list(&mut self, name: &str, size: u32) -> Option<&mut InventoryList> {
		self.set_modified(true);

		// Reset existing lists instead of re-creating if possible.
		if let Some(idx) = self.get_list_index(name) {
			let list = &mut self.lists[idx];
			list.set_size(size);
			list.clear_items();
			return Some(list);
		}

		// don't create list with invalid name
		if name.contains(' ') {
			return None;
		}

		let mut list = InventoryList::new(name, size);
		list.set_modified(true);
		self.lists.push(list);
		self.lists.last_mut()
	}

	pub fn get_list(&self, name: &str) -> Option<&InventoryList> {
		self.get_list_index(name).map(|i| &self.lists[i])
	}

	pub fn get_list_mut(&mut self, name: &str) -> Option<&mut InventoryList> {
		self.get_list_index(name).map(|i| &mut self.lists[i])
	}

	pub fn get_lists(&self) -> &[InventoryList] {
		&self.lists
	}

	pub fn delete_list(&mut self, name: &str) -> bool {
		match self.get_list_index(name) {
			Some(i) => {
				self.set_modified(true);
				self.lists.remove(i);
				true
			}
			None => false,
		}
	}

	// A shorthand for adding items. Returns leftover item (possibly empty).
	pub fn add_item(&mut self, listname: &str, newitem: &ItemStack, itemdef: &ItemDefManager) -> ItemStack {
		match self.get_list_mut(listname) {
			None => newitem.clone(),
			Some(list) => list.add_item(newitem, itemdef),
		}
	}

	pub fn check_modified(&self) -> bool {
		if self.dirty {
			return true;
		}

		for list in &self.lists {
			if list.check_modified() {
				return true;
			}
		}

		false
	}

	pub fn set_modified(&mut self, dirty: bool) {
		self.dirty = dirty;
		// Set all as handled
		if !dirty {
			for list in &mut self.lists {
				list.set_modified(dirty);
			}
		}
	}

	// -1 if not found
	fn get_list_index(&self, name: &str) -> Option<usize> {
		self.lists.iter().position(|l| l.get_name() == name)
	}
}

// ---------------------------------------------------------------------------
// str_to_v3f (util/string.cpp) — needed by ItemStack::getWieldScale
// ---------------------------------------------------------------------------

mod v3f_parse {
	use crate::itemdef::V3f;

	pub fn str_to_v3f(s: &str) -> Option<V3f> {
		let s = s.trim();
		if s.is_empty() {
			return None;
		}

		// Strip parentheses if they exist
		let s = if s.starts_with('(') && s.ends_with(')') {
			s[1..s.len() - 1].trim()
		} else {
			s
		};

		// Tokenize by the C++ istringstream >> float with ' ' or ',' delims
		let mut tokens: Vec<&str> = Vec::new();
		let mut rest = s;
		loop {
			let end_ws = rest.trim_start();
			let num_len = number_prefix_len(end_ws);
			if num_len == 0 {
				return None;
			}
			tokens.push(&end_ws[..num_len]);
			rest = &end_ws[num_len..];
			if rest.is_empty() {
				break;
			}
			let c = rest.as_bytes()[0];
			if c != b' ' && c != b',' {
				return None;
			}
			rest = &rest[1..];
		}

		if tokens.len() != 3 {
			return None;
		}

		Some(V3f::new(
			tokens[0].parse().ok()?,
			tokens[1].parse().ok()?,
			tokens[2].parse().ok()?,
		))
	}

	fn number_prefix_len(s: &str) -> usize {
		let b = s.as_bytes();
		let mut i = 0;
		if matches!(b.first(), Some(b'-') | Some(b'+')) {
			i += 1;
		}
		let mut any = false;
		while matches!(b.get(i), Some(c) if c.is_ascii_digit()) {
			i += 1;
			any = true;
		}
		if matches!(b.get(i), Some(b'.')) {
			i += 1;
			while matches!(b.get(i), Some(c) if c.is_ascii_digit()) {
				i += 1;
				any = true;
			}
		}
		if !any {
			return 0;
		}
		// exponent
		if matches!(b.get(i), Some(b'e') | Some(b'E')) {
			let mut j = i + 1;
			if matches!(b.get(j), Some(b'-') | Some(b'+')) {
				j += 1;
			}
			let mut any_e = false;
			while matches!(b.get(j), Some(c) if c.is_ascii_digit()) {
				j += 1;
				any_e = true;
			}
			if any_e {
				i = j;
			}
		}
		i
	}
}

pub use v3f_parse::str_to_v3f;

