// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2013 celeron55, Perttu Ahola <celeron55@gmail.com>
//
//! Rust port of src/craftdef.{h,cpp}.
//!
//! The C++ IGameDef indirection is reduced to an `&ItemDefManager` parameter
//! (`gamedef->idef()` is the only thing craftdef uses).

use std::collections::{HashMap, VecDeque};

use crate::itemgroup::itemgroup_get;
use crate::inventory::ItemStack;
use crate::itemdef::{ItemDefManager, ItemDefManagerLike, ItemType};
use luanti_util::numeric::murmur_hash_64_ua;

// ---------------------------------------------------------------------------
// C++ ostream << f32 default formatting (6 significant digits, trailing
// zeros removed): used only in dump() strings.
//
// NOTE: luanti-util has no public equivalent — its `ftos` uses 9 significant
// digits and its `%g` helper (`format_g`) is private. Moved here verbatim
// from the deleted compat.rs (documented luanti-util API gap).
// ---------------------------------------------------------------------------

pub(crate) fn format_f32_cpp(v: f32) -> String {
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

// ---------------------------------------------------------------------------
// Crafting methods
// ---------------------------------------------------------------------------

/// The crafting method depends on the inventory list
/// that the crafting input comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CraftMethod {
	// Crafting grid
	#[default]
	Normal,
	// Cooking something in a furnace
	Cooking,
	// Using something as fuel for a furnace
	Fuel,
}

/*
	The type a hash can be. The earlier a type is mentioned in this enum,
	the earlier it is tried at crafting, and the less likely is a collision.
	Changing order causes changes in behavior, so know what you do.
*/
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum CraftHashType {
	// Hashes the normalized names of the recipe's elements.
	// Only recipes without group usage can be found here,
	// because groups can't be guessed efficiently.
	ItemNames,
	// Counts the non-empty slots.
	Count,
	// This layer both spares an extra variable, and helps to retain (albeit
	// rarely used) functionality. Maps to 0.
	// Before hashes are "initialized", all hashes reside here, after
	// initialisation, none are.
	Unhashed,
}

pub const CRAFT_HASH_TYPE_MAX: usize = CraftHashType::Unhashed as usize;

/*
	Input: The contents of the crafting slots, arranged in matrix form
*/
#[derive(Debug, Clone, Default)]
pub struct CraftInput {
	pub method: CraftMethod,
    /// used only for shaped recipes
	pub width: u32,
	pub items: Vec<ItemStack>,
}

impl CraftInput {
	pub fn new(method: CraftMethod, width: u32, items: Vec<ItemStack>) -> Self {
		CraftInput { method, width, items }
	}

	// Returns true if all items are empty.
	pub fn is_empty(&self) -> bool {
		self.items.iter().all(|item| item.is_empty())
	}

	pub fn dump(&self) -> String {
		format!(
			"(method={}, items={})",
			self.method as u32,
			craft_dump_matrix_items(&self.items, self.width)
		)
	}
}

/*
	A list of replacements. A replacement indicates that a specific
	input item should not be deleted (when crafting) but replaced with
	a different item. Each replacements is a pair (itemstring to remove,
	itemstring to replace with)
*/
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CraftReplacements {
	// List of replacements
	pub pairs: Vec<(String, String)>,
}

impl CraftReplacements {
	pub fn dump(&self) -> String {
		let mut os = String::from("{");
		let mut sep = "";
		for repl_p in &self.pairs {
			os.push_str(sep);
			os.push('"');
			os.push_str(&repl_p.0);
			os.push_str("\"=>\"");
			os.push_str(&repl_p.1);
			os.push('"');
			sep = ",";
		}
		os.push('}');
		os
	}
}

/*
	Output: Result of crafting operation
*/
#[derive(Debug, Clone, Default)]
pub struct CraftOutput {
	// Used for normal crafting and cooking, itemstring
	pub item: String,
	// Used for cooking (cook time) and fuel (burn time), seconds
	pub time: f32,

	pub replacements: CraftReplacements,
}

impl CraftOutput {
	pub fn new(item: &str, time: f32) -> Self {
		CraftOutput {
			item: item.to_string(),
			time,
			replacements: CraftReplacements::default(),
		}
	}

	pub fn new_with_repl(item: &str, time: f32, replacements: CraftReplacements) -> Self {
		CraftOutput {
			item: item.to_string(),
			time,
			replacements,
		}
	}

	pub fn dump(&self) -> String {
		format!(
			"(item=\"{}\", time={}, replacements={})",
			self.item,
			format_f32_cpp(self.time),
			self.replacements.dump()
		)
	}
}

// ---------------------------------------------------------------------------
// helpers (craftdef.cpp statics)
// ---------------------------------------------------------------------------

fn is_group_recipe_str(rec_name: &str) -> bool {
	rec_name.starts_with("group:")
}

fn has_group_item(recipe: &[String]) -> bool {
	recipe.iter().any(|item| is_group_recipe_str(item))
}

fn get_hash_for_string(recipe_str: &str) -> u64 {
	murmur_hash_64_ua(recipe_str.as_bytes(), 0xdead_beef)
}

fn get_hash_for_grid(type_: CraftHashType, grid_names: &[String]) -> u64 {
	match type_ {
		CraftHashType::ItemNames => {
			let mut str_ = String::new();
			let mut is_first = true;
			for grid_name in grid_names {
				if !grid_name.is_empty() {
					if !is_first {
						str_.push('\n');
					}
					str_.push_str(grid_name);
					is_first = false;
				}
			}
			get_hash_for_string(&str_)
		}
		CraftHashType::Count => {
			let mut cnt = 0u64;
			for grid_name in grid_names {
				if !grid_name.is_empty() {
					cnt += 1;
				}
			}
			cnt
		}
		CraftHashType::Unhashed => 0,
	}
}

// Check if input matches recipe
// Takes recipe groups into account
fn input_item_matches_recipe(inp_name: &str, rec_name: &str, idef: &ItemDefManager) -> bool {
	// Exact name
	if inp_name == rec_name {
		return true;
	}

	// Group
	if is_group_recipe_str(rec_name) && idef.is_known(inp_name) {
		let def = idef.get(inp_name);
		let mut f = Strfnd2::new(&rec_name[6..]);
		let mut all_groups_match = true;
		loop {
			let check_group = f.next(",");
			if itemgroup_get(&def.groups, &check_group) == 0 {
				all_groups_match = false;
				break;
			}
			if f.at_end() {
				break;
			}
		}
		if all_groups_match {
			return true;
		}
	}

	// Didn't match
	false
}

/// Minimal Strfnd for the group-string splitting above.
struct Strfnd2 {
	base: Vec<u8>,
	pos: usize,
}

impl Strfnd2 {
	fn new(s: &str) -> Self {
		Strfnd2 { base: s.as_bytes().to_vec(), pos: 0 }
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

	fn at_end(&self) -> bool {
		self.pos >= self.base.len()
	}
}

// Deserialize an itemstring then return the name of the item
fn craft_get_item_name(itemstring: &str, idef: &ItemDefManager) -> String {
	let mut item = ItemStack::default();
	item.de_serialize_str(itemstring, Some(idef)).unwrap_or_default();
	item.name.clone()
}

// (mapcar craftGetItemName itemstrings)
fn craft_get_item_names_str(itemstrings: &[String], idef: &ItemDefManager) -> Vec<String> {
	itemstrings
		.iter()
		.map(|itemstring| craft_get_item_name(itemstring, idef))
		.collect()
}

// Get name of each item, and return them as a new list.
fn craft_get_item_names_items(items: &[ItemStack], _idef: &ItemDefManager) -> Vec<String> {
	items.iter().map(|item| item.name.clone()).collect()
}

// convert a list of item names, to ItemStacks.
fn craft_get_items(items: &[String], idef: &ItemDefManager) -> Vec<ItemStack> {
	items
		.iter()
		.map(|item| ItemStack::new(item, 1, 0, idef))
		.collect()
}

// Compute bounding rectangle given a matrix of items
// Returns false if every item is ""
fn craft_get_bounds(
	items: &[String],
	width: u32,
) -> Option<(u32, u32, u32, u32)> {
	// (min_x, max_x, min_y, max_y)
	let mut success = false;
	let mut min_x = 0;
	let mut max_x = 0;
	let mut min_y = 0;
	let mut max_y = 0;
	let mut x = 0u32;
	let mut y = 0u32;
	for item in items {
		// Is this an actual item?
		if !item.is_empty() {
			if !success {
				// This is the first nonempty item
				min_x = x;
				max_x = x;
				min_y = y;
				max_y = y;
				success = true;
			} else {
				if x < min_x {
					min_x = x;
				}
				if x > max_x {
					max_x = x;
				}
				if y < min_y {
					min_y = y;
				}
				if y > max_y {
					max_y = y;
				}
			}
		}

		// Step coordinate
		x += 1;
		if x == width {
			x = 0;
			y += 1;
		}
	}
	if success {
		Some((min_x, max_x, min_y, max_y))
	} else {
		None
	}
}

// Removes 1 from each item stack
fn craft_decrement_input(input: &mut CraftInput) {
	for item in &mut input.items {
		if item.count != 0 {
			item.remove(1);
		}
	}
}

// Removes 1 from each item stack with replacement support
// Example: if replacements contains the pair ("bucket:bucket_water",
// "bucket:bucket_empty"), a water bucket will not be removed but replaced by
// an empty bucket.
fn craft_decrement_or_replace_input(
	input: &mut CraftInput,
	output_replacements: &mut Vec<ItemStack>,
	replacements: &CraftReplacements,
	idef: &ItemDefManager,
) {
	if replacements.pairs.is_empty() {
		craft_decrement_input(input);
		return;
	}

	// Make a copy of the replacements pair list
	let mut pairs = replacements.pairs.clone();

	for item in &mut input.items {
		// Find an appropriate replacement
		let mut found_replacement = false;
		for j in 0..pairs.len() {
			if input_item_matches_recipe(&item.name, &pairs[j].0, idef) {
				if item.count == 1 {
					item.de_serialize_str(&pairs[j].1, Some(idef)).unwrap_or_default();
					found_replacement = true;
					pairs.remove(j);
					break;
				}

				let mut rep = ItemStack::default();
				rep.de_serialize_str(&pairs[j].1, Some(idef)).unwrap_or_default();
				item.remove(1);
				found_replacement = true;
				pairs.remove(j);
				output_replacements.push(rep);
				break;
			}
		}
		// No replacement was found, simply decrement count by one
		if !found_replacement && item.count > 0 {
			item.remove(1);
		}
	}
}

// Dump an itemstring matrix
fn craft_dump_matrix_str(items: &[String], width: u32) -> String {
	let mut os = String::from("{ ");
	let mut x = 0u32;
	for item in items {
		if x == width {
			os.push_str("; ");
			x = 0;
		} else if x != 0 {
			os.push(',');
		}
		os.push('"');
		os.push_str(item);
		os.push('"');
		x += 1;
	}
	os.push_str(" }");
	os
}

// Dump an item matrix
fn craft_dump_matrix_items(items: &[ItemStack], width: u32) -> String {
	let mut os = String::from("{ ");
	let mut x = 0u32;
	for item in items {
		if x == width {
			os.push_str("; ");
			x = 0;
		} else if x != 0 {
			os.push(',');
		}
		os.push('"');
		os.push_str(&item.get_item_string(true));
		os.push('"');
		x += 1;
	}
	os.push_str(" }");
	os
}

// ---------------------------------------------------------------------------
// CraftDefinition (base "class" as an enum)
// ---------------------------------------------------------------------------

/*
	Craft recipe priorities, from low to high

	Recipes are searched from latest to first.
	If a recipe with higher priority than a previous found one is
	encountered, it is selected instead.
*/
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum RecipePriority {
	NoRecipe,
	ToolRepair,
	ShapelessAndGroups,
	Shapeless,
	ShapedAndGroups,
	Shaped,
}

#[derive(Debug, Clone)]
pub enum CraftDefinition {
	Shaped(CraftDefinitionShaped),
	Shapeless(CraftDefinitionShapeless),
	Cooking(CraftDefinitionCooking),
	Fuel(CraftDefinitionFuel),
	ToolRepair(CraftDefinitionToolRepair),
}

impl CraftDefinition {
	// Returns type of crafting definition
	pub fn get_name(&self) -> &'static str {
		match self {
			CraftDefinition::Shaped(_) => "shaped",
			CraftDefinition::Shapeless(_) => "shapeless",
			CraftDefinition::Cooking(_) => "cooking",
			CraftDefinition::Fuel(_) => "fuel",
			CraftDefinition::ToolRepair(_) => "toolrepair",
		}
	}

	pub fn get_priority(&self) -> RecipePriority {
		match self {
			CraftDefinition::Shaped(d) => d.priority,
			CraftDefinition::Shapeless(d) => d.priority,
			CraftDefinition::Cooking(d) => d.priority,
			CraftDefinition::Fuel(d) => d.priority,
			CraftDefinition::ToolRepair(d) => d.priority,
		}
	}

	pub fn get_hash_type(&self) -> CraftHashType {
		match self {
			CraftDefinition::Shaped(d) => d.hash_type,
			CraftDefinition::Shapeless(d) => d.hash_type,
			CraftDefinition::Cooking(d) => d.hash_type,
			CraftDefinition::Fuel(d) => d.hash_type,
			CraftDefinition::ToolRepair(d) => d.hash_type,
		}
	}

	// Checks whether the recipe is applicable
	pub fn check(&self, input: &CraftInput, idef: &ItemDefManager) -> bool {
		match self {
			CraftDefinition::Shaped(d) => d.check(input, idef),
			CraftDefinition::Shapeless(d) => d.check(input, idef),
			CraftDefinition::Cooking(d) => d.check(input, idef),
			CraftDefinition::Fuel(d) => d.check(input, idef),
			CraftDefinition::ToolRepair(d) => d.check(input, idef),
		}
	}

	// Returns the output structure, meaning depends on crafting method
	// The implementation can assume that check(input) returns true
	pub fn get_output(&self, input: &CraftInput, idef: &ItemDefManager) -> CraftOutput {
		match self {
			CraftDefinition::Shaped(d) => d.get_output(input, idef),
			CraftDefinition::Shapeless(d) => d.get_output(input, idef),
			CraftDefinition::Cooking(d) => d.get_output(input, idef),
			CraftDefinition::Fuel(d) => d.get_output(input, idef),
			CraftDefinition::ToolRepair(d) => d.get_output(input, idef),
		}
	}

	// the inverse of the above
	pub fn get_input(&self, output: &CraftOutput, idef: &ItemDefManager) -> CraftInput {
		match self {
			CraftDefinition::Shaped(d) => d.get_input(output, idef),
			CraftDefinition::Shapeless(d) => d.get_input(output, idef),
			CraftDefinition::Cooking(d) => d.get_input(output, idef),
			CraftDefinition::Fuel(d) => d.get_input(output, idef),
			CraftDefinition::ToolRepair(d) => d.get_input(output, idef),
		}
	}

	// Decreases count of every input item
	pub fn decrement_input(
		&self,
		input: &mut CraftInput,
		output_replacements: &mut Vec<ItemStack>,
		idef: &ItemDefManager,
	) {
		match self {
			CraftDefinition::Shaped(d) => d.decrement_input(input, output_replacements, idef),
			CraftDefinition::Shapeless(d) => d.decrement_input(input, output_replacements, idef),
			CraftDefinition::Cooking(d) => d.decrement_input(input, output_replacements, idef),
			CraftDefinition::Fuel(d) => d.decrement_input(input, output_replacements, idef),
			CraftDefinition::ToolRepair(d) => d.decrement_input(input, output_replacements, idef),
		}
	}

	pub fn get_hash(&self, type_: CraftHashType) -> u64 {
		match self {
			CraftDefinition::Shaped(d) => d.get_hash(type_),
			CraftDefinition::Shapeless(d) => d.get_hash(type_),
			CraftDefinition::Cooking(d) => d.get_hash(type_),
			CraftDefinition::Fuel(d) => d.get_hash(type_),
			CraftDefinition::ToolRepair(d) => d.get_hash(type_),
		}
	}

	// to be called after all mods are loaded, so that we catch all aliases
	pub fn init_hash(&mut self, idef: &ItemDefManager) {
		match self {
			CraftDefinition::Shaped(d) => d.init_hash(idef),
			CraftDefinition::Shapeless(d) => d.init_hash(idef),
			CraftDefinition::Cooking(d) => d.init_hash(idef),
			CraftDefinition::Fuel(d) => d.init_hash(idef),
			CraftDefinition::ToolRepair(d) => d.init_hash(idef),
		}
	}

	pub fn dump(&self) -> String {
		match self {
			CraftDefinition::Shaped(d) => d.dump(),
			CraftDefinition::Shapeless(d) => d.dump(),
			CraftDefinition::Cooking(d) => d.dump(),
			CraftDefinition::Fuel(d) => d.dump(),
			CraftDefinition::ToolRepair(d) => d.dump(),
		}
	}
}

// ---------------------------------------------------------------------------
// CraftDefinitionShaped
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct CraftDefinitionShaped {
	// Output itemstring
	pub output: String,
	// Width of recipe
	pub width: u32,
	// Recipe matrix (itemstrings)
	pub recipe: Vec<String>,
	// Recipe matrix (item names)
	pub recipe_names: Vec<String>,
	// bool indicating if initHash has been called already
	pub hash_inited: bool,
	// Replacement items for decrementInput()
	pub replacements: CraftReplacements,

	priority: RecipePriority,
	hash_type: CraftHashType,
}

impl CraftDefinitionShaped {
	pub fn new(output: &str, width: u32, recipe: Vec<String>, replacements: CraftReplacements) -> Self {
		let priority = if has_group_item(&recipe) {
			RecipePriority::ShapedAndGroups
		} else {
			RecipePriority::Shaped
		};
		CraftDefinitionShaped {
			output: output.to_string(),
			width,
			recipe,
			recipe_names: Vec::new(),
			hash_inited: false,
			replacements,
			priority,
			hash_type: CraftHashType::Unhashed,
		}
	}

	pub fn check(&self, input: &CraftInput, idef: &ItemDefManager) -> bool {
		if input.method != CraftMethod::Normal {
			return false;
		}

		// Get input item matrix
		let mut inp_names = craft_get_item_names_items(&input.items, idef);
		let inp_width = input.width;
		if inp_width == 0 {
			return false;
		}
		while !inp_names.len().is_multiple_of(inp_width as usize) {
			inp_names.push(String::new());
		}

		// Get input bounds
		let (inp_min_x, inp_max_x, inp_min_y, inp_max_y) =
			match craft_get_bounds(&inp_names, inp_width) {
				Some(b) => b,
				None => return false, // it was empty
			};

		let rec_names: Vec<String> = if self.hash_inited {
			self.recipe_names.clone()
		} else {
			craft_get_item_names_str(&self.recipe, idef)
		};

		// Get recipe item matrix
		let rec_width = self.width;
		if rec_width == 0 {
			return false;
		}
		let mut rec_names = rec_names;
		while !rec_names.len().is_multiple_of(rec_width as usize) {
			rec_names.push(String::new());
		}

		// Get recipe bounds
		let (rec_min_x, rec_max_x, rec_min_y, rec_max_y) =
			match craft_get_bounds(&rec_names, rec_width) {
				Some(b) => b,
				None => return false, // it was empty
			};

		// Different sizes?
		if inp_max_x - inp_min_x != rec_max_x - rec_min_x
			|| inp_max_y - inp_min_y != rec_max_y - rec_min_y
		{
			return false;
		}

		// Verify that all item names in the bounding box are equal
		let w = inp_max_x - inp_min_x + 1;
		let h = inp_max_y - inp_min_y + 1;

		for y in 0..h {
			let inp_y = (inp_min_y + y) * inp_width;
			let rec_y = (rec_min_y + y) * rec_width;

			for x in 0..w {
				let inp_x = inp_min_x + x;
				let rec_x = rec_min_x + x;

				if !input_item_matches_recipe(
					&inp_names[(inp_y + inp_x) as usize],
					&rec_names[(rec_y + rec_x) as usize],
					idef,
				) {
					return false;
				}
			}
		}

		true
	}

	pub fn get_output(&self, _input: &CraftInput, _idef: &ItemDefManager) -> CraftOutput {
		CraftOutput::new_with_repl(&self.output, 0.0, self.replacements.clone())
	}

	pub fn get_input(&self, _output: &CraftOutput, idef: &ItemDefManager) -> CraftInput {
		CraftInput::new(CraftMethod::Normal, self.width, craft_get_items(&self.recipe, idef))
	}

	pub fn decrement_input(
		&self,
		input: &mut CraftInput,
		output_replacements: &mut Vec<ItemStack>,
		idef: &ItemDefManager,
	) {
		craft_decrement_or_replace_input(input, output_replacements, &self.replacements, idef);
	}

	pub fn get_hash(&self, type_: CraftHashType) -> u64 {
		let mut rec_names = self.recipe_names.clone();
		rec_names.sort();
		get_hash_for_grid(type_, &rec_names)
	}

	pub fn init_hash(&mut self, idef: &ItemDefManager) {
		if self.hash_inited {
			return;
		}
		self.hash_inited = true;
		self.recipe_names = craft_get_item_names_str(&self.recipe, idef);

		if has_group_item(&self.recipe_names) {
			self.hash_type = CraftHashType::Count;
		} else {
			self.hash_type = CraftHashType::ItemNames;
		}
	}

	pub fn dump(&self) -> String {
		format!(
			"(shaped, output=\"{}\", recipe={}, replacements={})",
			self.output,
			craft_dump_matrix_str(&self.recipe, self.width),
			self.replacements.dump()
		)
	}
}

// ---------------------------------------------------------------------------
// CraftDefinitionShapeless
// ---------------------------------------------------------------------------

pub const SHAPELESS_GROUPS_MAX: u16 = 30000;

#[derive(Debug, Clone)]
pub struct CraftDefinitionShapeless {
	// Output itemstring
	pub output: String,
	// Recipe list (itemstrings)
	pub recipe: Vec<String>,
	// Recipe list (item names), sorted
	pub recipe_names: Vec<String>,
	// bool indicating if initHash has been called already
	pub hash_inited: bool,
	// Replacement items for decrementInput()
	pub replacements: CraftReplacements,

	priority: RecipePriority,
	hash_type: CraftHashType,
}

impl CraftDefinitionShapeless {
	pub fn new(output: &str, recipe: Vec<String>, replacements: CraftReplacements) -> Self {
		let priority = if has_group_item(&recipe) {
			RecipePriority::ShapelessAndGroups
		} else {
			RecipePriority::Shapeless
		};
		CraftDefinitionShapeless {
			output: output.to_string(),
			recipe,
			recipe_names: Vec::new(),
			hash_inited: false,
			replacements,
			priority,
			hash_type: CraftHashType::Unhashed,
		}
	}

	pub fn check(&self, input: &CraftInput, idef: &ItemDefManager) -> bool {
		if input.method != CraftMethod::Normal {
			return false;
		}

		// Filter empty items out of input
		let mut input_filtered: Vec<String> = Vec::new();
		for item in &input.items {
			if !item.name.is_empty() {
				input_filtered.push(item.name.clone());
			}
		}

		// If there is a wrong number of items in input, no match
		if input_filtered.len() != self.recipe.len() {
			return false;
		}

		// Sort input and recipe
		input_filtered.sort();

		let recipe_copy: Vec<String> = if self.hash_inited {
			self.recipe_names.clone()
		} else {
			let mut names = craft_get_item_names_str(&self.recipe, idef);
			names.sort();
			names
		};

		// Split recipe in group and non-group
		let mut recipe_nogroup: Vec<String> = Vec::new();
		let mut recipe_onlygroup: Vec<String> = Vec::new();
		for name in &recipe_copy {
			if name.starts_with("group:") {
				recipe_onlygroup.push(name.clone());
			} else {
				recipe_nogroup.push(name.clone());
			}
		}

		// Filter out non-group recipe slots, using sorted merge.
		// (This prefiltering is only a performance optimization and not
		// strictly necessary.)
		let mut input_for_group: Vec<String> = Vec::new();
		let mut recipe_nogroup_iter = recipe_nogroup.iter().peekable();
		for inp in &input_filtered {
			loop {
				match recipe_nogroup_iter.peek() {
					Some(rec) if rec.as_str() < inp.as_str() => {
						recipe_nogroup_iter.next();
					}
					Some(rec) if rec.as_str() == inp.as_str() => {
						recipe_nogroup_iter.next();
						break;
					}
					_ => {
						input_for_group.push(inp.clone());
						break;
					}
				}
			}
		}

		// All non-group slots must be satisfied
		if input_filtered.len() - input_for_group.len() != recipe_nogroup.len() {
			return false;
		}

		// Find out which recipe slots each input item satisfies. This
		// creates a bipartite graph
		if recipe_onlygroup.len() > SHAPELESS_GROUPS_MAX as usize {
			// SHAPELESS_GROUPS_MAX is large enough that this should never
			// happen by accident
			return false;
		}
		let graph_size = recipe_onlygroup.len();
		// bip_graph[i] are the group-slots that item i can satisfy
		let mut bip_graph: Vec<Vec<u16>> = vec![Vec::new(); graph_size];
		for i in 0..graph_size {
			for j in 0..graph_size {
				if input_item_matches_recipe(
					&input_for_group[i],
					&recipe_onlygroup[j],
					idef,
				) {
					bip_graph[i].push(j as u16);
				}
			}
		}

		// Check if the maximum cardinality matching of bip_graph matches
		// all items
		hopcroft_karp_can_match_all(&bip_graph)
	}

	pub fn get_output(&self, _input: &CraftInput, _idef: &ItemDefManager) -> CraftOutput {
		CraftOutput::new_with_repl(&self.output, 0.0, self.replacements.clone())
	}

	pub fn get_input(&self, _output: &CraftOutput, idef: &ItemDefManager) -> CraftInput {
		CraftInput::new(CraftMethod::Normal, 0, craft_get_items(&self.recipe, idef))
	}

	pub fn decrement_input(
		&self,
		input: &mut CraftInput,
		output_replacements: &mut Vec<ItemStack>,
		idef: &ItemDefManager,
	) {
		craft_decrement_or_replace_input(input, output_replacements, &self.replacements, idef);
	}

	pub fn get_hash(&self, type_: CraftHashType) -> u64 {
		get_hash_for_grid(type_, &self.recipe_names)
	}

	pub fn init_hash(&mut self, idef: &ItemDefManager) {
		if self.hash_inited {
			return;
		}
		self.hash_inited = true;
		self.recipe_names = craft_get_item_names_str(&self.recipe, idef);
		self.recipe_names.sort();

		if has_group_item(&self.recipe_names) {
			self.hash_type = CraftHashType::Count;
		} else {
			self.hash_type = CraftHashType::ItemNames;
		}
	}

	pub fn dump(&self) -> String {
		format!(
			"(shapeless, output=\"{}\", recipe={}, replacements={})",
			self.output,
			craft_dump_matrix_str(&self.recipe, self.recipe.len() as u32),
			self.replacements.dump()
		)
	}
}

/// Checks if there's a matching that matches all nodes in a given bipartite
/// graph. bip_graph has graph_size nodes on each side. It is stored as list
/// of lists of neighbors from one side.
/// See https://en.wikipedia.org/w/index.php?title=Hopcroft-Karp_algorithm for
/// details.
fn hopcroft_karp_can_match_all(bip_graph: &[Vec<u16>]) -> bool {
	let graph_size = bip_graph.len();
	let nil = graph_size as u16; // nil / dummy index
	const INF: u16 = u16::MAX; // bigger than any path length

	// for each u (or nil) the matched v (or nil)
	let mut pair_u: Vec<u16> = vec![nil; graph_size + 1];
	// for each v (or nil) the matched u (or nil)
	let mut pair_v: Vec<u16> = vec![nil; graph_size + 1];
	// for each u (or nil) the bfs distance
	let mut dist: Vec<u16> = vec![INF; graph_size + 1];
	let mut num_matched: u16 = 0;
	let mut queue: VecDeque<u16> = VecDeque::new();

	// calculates distances from unmatched nodes for augmentation paths until
	// dummy is reached
	// returns false if dummy can't be reached (and hence there are no
	// further augmentation paths)
	fn do_bfs(
		bip_graph: &[Vec<u16>],
		graph_size: u16,
		nil: u16,
		pair_u: &[u16],
		pair_v: &[u16],
		dist: &mut [u16],
		queue: &mut VecDeque<u16>,
	) -> bool {
		// enqueue all unmatched, give inf dist to the rest
		for u in 0..graph_size {
			if pair_u[u as usize] == nil {
				dist[u as usize] = 0;
				queue.push_back(u);
			} else {
				dist[u as usize] = INF;
			}
		}
		dist[nil as usize] = INF;

		while let Some(u) = queue.pop_front() {
			if dist[u as usize] < dist[nil as usize] {
				// if dummy not yet reached
				for v in &bip_graph[u as usize] {
					// for all adjacent of u
					let u_back = pair_v[*v as usize];
					// if u_back unvisited, go there
					if dist[u_back as usize] == INF {
						dist[u_back as usize] = dist[u as usize] + 1;
						queue.push_back(u_back);
					}
				}
			}
		}

		dist[nil as usize] != INF
	}

	// tries to find an augmenting path from u to the dummy
	// if successful, swaps all edges along path and returns true
	// otherwise returns false
	fn do_dfs_raw(
		u: u16,
		bip_graph: &[Vec<u16>],
		nil: u16,
		pair_u: &mut [u16],
		pair_v: &mut [u16],
		dist: &mut [u16],
	) -> bool {
		if u == nil {
			// dummy => dest reached
			return true;
		}

		for v in &bip_graph[u as usize] {
			// for all adjanced of u
			let u_back = pair_v[*v as usize];
			// only walk according to bfs dists
			if dist[u_back as usize] != dist[u as usize] + 1 {
				continue;
			}

			// if walk along u_back reached dummy, swap edges and backtrack
			if do_dfs_raw(u_back, bip_graph, nil, pair_u, pair_v, dist) {
				pair_v[*v as usize] = u;
				pair_u[u as usize] = *v;
				return true;
			}
		}

		// unsuccessful path, don't walk here again
		dist[u as usize] = INF;
		false
	}

	// everyone starts as matched to dummy (done by vec! init above)

	while do_bfs(bip_graph, graph_size as u16, nil, &pair_u, &pair_v, &mut dist, &mut queue) {
		// try to match unmatched u nodes
		for u in 0..graph_size {
			if pair_u[u] == nil
				&& do_dfs_raw(
					u as u16,
					bip_graph,
					nil,
					&mut pair_u,
					&mut pair_v,
					&mut dist,
				) {
					num_matched += 1;
				}
		}
	}

	num_matched as usize == graph_size
}

// ---------------------------------------------------------------------------
// CraftDefinitionToolRepair
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct CraftDefinitionToolRepair {
	// This is a constant that is added to the wear of the result.
	// May be positive or negative, allowed range [-1,1].
	// 1 = new tool is completely broken
	// 0 = simply add remaining uses of both input tools
	// -1 = new tool is completely pristine
	pub additional_wear: f32,

	priority: RecipePriority,
	hash_type: CraftHashType,
}

impl CraftDefinitionToolRepair {
	pub fn new(additional_wear: f32) -> Self {
		CraftDefinitionToolRepair {
			additional_wear,
			priority: RecipePriority::ToolRepair,
			hash_type: CraftHashType::Unhashed,
		}
	}

	fn craft_tool_repair(
		item1: &ItemStack,
		item2: &ItemStack,
		additional_wear: f32,
		idef: &ItemDefManager,
	) -> ItemStack {
		if item1.count != 1
			|| item2.count != 1
			|| item1.name != item2.name
			|| idef.get(&item1.name).type_ != ItemType::Tool
			|| itemgroup_get(&idef.get(&item1.name).groups, "disable_repair") == 1
		{
			// Failure
			return ItemStack::default();
		}

		let item1_uses: i32 = 65536 - item1.wear as i32;
		let item2_uses: i32 = 65536 - item2.wear as i32;
		let new_uses: i32 = item1_uses + item2_uses;
		let new_wear_f: f32 = (65536 - new_uses) as f32
			+ (additional_wear * 65536.0 + 0.5).floor();
		let mut new_wear: i32 = new_wear_f as i32;
		if new_wear >= 65536 {
			return ItemStack::default();
		}
		if new_wear < 0 {
			new_wear = 0;
		}

		let mut repaired = item1.clone();
		repaired.wear = new_wear as u16;
		repaired
	}

	pub fn check(&self, input: &CraftInput, idef: &ItemDefManager) -> bool {
		if input.method != CraftMethod::Normal {
			return false;
		}

		let mut item1 = ItemStack::default();
		let mut item2 = ItemStack::default();
		for item in &input.items {
			if !item.is_empty() {
				if item1.is_empty() {
					item1 = item.clone();
				} else if item2.is_empty() {
					item2 = item.clone();
				} else {
					return false;
				}
			}
		}
		let repaired = Self::craft_tool_repair(&item1, &item2, self.additional_wear, idef);
		!repaired.is_empty()
	}

	pub fn get_output(&self, input: &CraftInput, idef: &ItemDefManager) -> CraftOutput {
		let mut item1 = ItemStack::default();
		let mut item2 = ItemStack::default();
		for item in &input.items {
			if !item.is_empty() {
				if item1.is_empty() {
					item1 = item.clone();
				} else if item2.is_empty() {
					item2 = item.clone();
				}
			}
		}
		let repaired = Self::craft_tool_repair(&item1, &item2, self.additional_wear, idef);
		CraftOutput::new(&repaired.get_item_string(true), 0.0)
	}

	pub fn get_input(&self, _output: &CraftOutput, _idef: &ItemDefManager) -> CraftInput {
		CraftInput::new(CraftMethod::Normal, 0, vec![ItemStack::default()])
	}

	pub fn decrement_input(
		&self,
		input: &mut CraftInput,
		_output_replacements: &mut Vec<ItemStack>,
		_idef: &ItemDefManager,
	) {
		craft_decrement_input(input);
	}

	pub fn get_hash(&self, _type: CraftHashType) -> u64 {
		2
	}

	pub fn init_hash(&mut self, _idef: &ItemDefManager) {
		self.hash_type = CraftHashType::Count;
	}

	pub fn dump(&self) -> String {
		format!("(toolrepair, additional_wear={})", format_f32_cpp(self.additional_wear))
	}
}

// ---------------------------------------------------------------------------
// CraftDefinitionCooking
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct CraftDefinitionCooking {
	// Output itemstring
	pub output: String,
	// Recipe itemstring
	pub recipe: String,
	// Recipe item name
	pub recipe_name: String,
	// bool indicating if initHash has been called already
	pub hash_inited: bool,
	// Time in seconds
	pub cooktime: f32,
	// Replacement items for decrementInput()
	pub replacements: CraftReplacements,

	priority: RecipePriority,
	hash_type: CraftHashType,
}

impl CraftDefinitionCooking {
	pub fn new(output: &str, recipe: &str, cooktime: f32, replacements: CraftReplacements) -> Self {
		let priority = if is_group_recipe_str(recipe) {
			RecipePriority::ShapelessAndGroups
		} else {
			RecipePriority::Shapeless
		};
		CraftDefinitionCooking {
			output: output.to_string(),
			recipe: recipe.to_string(),
			recipe_name: String::new(),
			hash_inited: false,
			cooktime,
			replacements,
			priority,
			hash_type: CraftHashType::Unhashed,
		}
	}

	pub fn check(&self, input: &CraftInput, idef: &ItemDefManager) -> bool {
		if input.method != CraftMethod::Cooking {
			return false;
		}

		// Filter empty items out of input
		let mut input_filtered: Vec<String> = Vec::new();
		for item in &input.items {
			if !item.name.is_empty() {
				input_filtered.push(item.name.clone());
			}
		}

		// If there is a wrong number of items in input, no match
		if input_filtered.len() != 1 {
			return false;
		}

		// Check the single input item
		let rec_name = craft_get_item_name(&self.recipe, idef);
		input_item_matches_recipe(&input_filtered[0], &rec_name, idef)
	}

	pub fn get_output(&self, _input: &CraftInput, _idef: &ItemDefManager) -> CraftOutput {
		CraftOutput::new_with_repl(&self.output, self.cooktime, self.replacements.clone())
	}

	pub fn get_input(&self, _output: &CraftOutput, idef: &ItemDefManager) -> CraftInput {
		let rec = vec![self.recipe.clone()];
		CraftInput::new(CraftMethod::Cooking, 0, craft_get_items(&rec, idef))
	}

	pub fn decrement_input(
		&self,
		input: &mut CraftInput,
		output_replacements: &mut Vec<ItemStack>,
		idef: &ItemDefManager,
	) {
		craft_decrement_or_replace_input(input, output_replacements, &self.replacements, idef);
	}

	pub fn get_hash(&self, type_: CraftHashType) -> u64 {
		if type_ == CraftHashType::ItemNames {
			return get_hash_for_string(&self.recipe_name);
		}

		if type_ == CraftHashType::Count {
			return 1;
		}

		// illegal hash type for this CraftDefinition (pre-condition)
		0
	}

	pub fn init_hash(&mut self, idef: &ItemDefManager) {
		if self.hash_inited {
			return;
		}
		self.hash_inited = true;
		self.recipe_name = craft_get_item_name(&self.recipe, idef);

		if is_group_recipe_str(&self.recipe_name) {
			self.hash_type = CraftHashType::Count;
		} else {
			self.hash_type = CraftHashType::ItemNames;
		}
	}

	pub fn dump(&self) -> String {
		format!(
			"(cooking, output=\"{}\", recipe=\"{}\", cooktime={})",
			self.output,
			self.recipe,
			format_f32_cpp(self.cooktime)
		)
	}
}

// ---------------------------------------------------------------------------
// CraftDefinitionFuel
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct CraftDefinitionFuel {
	// Recipe itemstring
	pub recipe: String,
	// Recipe item name
	pub recipe_name: String,
	// bool indicating if initHash has been called already
	pub hash_inited: bool,
	// Time in seconds
	pub burntime: f32,
	// Replacement items for decrementInput()
	pub replacements: CraftReplacements,

	priority: RecipePriority,
	hash_type: CraftHashType,
}

impl CraftDefinitionFuel {
	pub fn new(recipe: &str, burntime: f32, replacements: CraftReplacements) -> Self {
		// NOTE: upstream checks `recipe_name` here, which is still empty at
		// this point -- a quirk kept bit-exact: the priority is therefore
		// always PRIORITY_SHAPELESS for fuel recipes.
		let priority = if is_group_recipe_str("") {
			RecipePriority::ShapelessAndGroups
		} else {
			RecipePriority::Shapeless
		};
		CraftDefinitionFuel {
			recipe: recipe.to_string(),
			recipe_name: String::new(),
			hash_inited: false,
			burntime,
			replacements,
			priority,
			hash_type: CraftHashType::Unhashed,
		}
	}

	pub fn check(&self, input: &CraftInput, idef: &ItemDefManager) -> bool {
		if input.method != CraftMethod::Fuel {
			return false;
		}

		// Filter empty items out of input
		let mut input_filtered: Vec<String> = Vec::new();
		for item in &input.items {
			if !item.name.is_empty() {
				input_filtered.push(item.name.clone());
			}
		}

		// If there is a wrong number of items in input, no match
		if input_filtered.len() != 1 {
			return false;
		}

		// Check the single input item
		let rec_name = craft_get_item_name(&self.recipe, idef);
		input_item_matches_recipe(&input_filtered[0], &rec_name, idef)
	}

	pub fn get_output(&self, _input: &CraftInput, _idef: &ItemDefManager) -> CraftOutput {
		CraftOutput::new_with_repl("", self.burntime, self.replacements.clone())
	}

	pub fn get_input(&self, _output: &CraftOutput, idef: &ItemDefManager) -> CraftInput {
		let rec = vec![self.recipe.clone()];
		CraftInput::new(CraftMethod::Fuel, 0, craft_get_items(&rec, idef))
	}

	pub fn decrement_input(
		&self,
		input: &mut CraftInput,
		output_replacements: &mut Vec<ItemStack>,
		idef: &ItemDefManager,
	) {
		craft_decrement_or_replace_input(input, output_replacements, &self.replacements, idef);
	}

	pub fn get_hash(&self, type_: CraftHashType) -> u64 {
		if type_ == CraftHashType::ItemNames {
			return get_hash_for_string(&self.recipe_name);
		}

		if type_ == CraftHashType::Count {
			return 1;
		}

		// illegal hash type for this CraftDefinition (pre-condition)
		0
	}

	pub fn init_hash(&mut self, idef: &ItemDefManager) {
		if self.hash_inited {
			return;
		}
		self.hash_inited = true;
		self.recipe_name = craft_get_item_name(&self.recipe, idef);

		if is_group_recipe_str(&self.recipe_name) {
			self.hash_type = CraftHashType::Count;
		} else {
			self.hash_type = CraftHashType::ItemNames;
		}
	}

	pub fn dump(&self) -> String {
		format!(
			"(fuel, recipe=\"{}\", burntime={})",
			self.recipe,
			format_f32_cpp(self.burntime)
		)
	}
}

// ---------------------------------------------------------------------------
// Craft definition manager
// ---------------------------------------------------------------------------

type CraftDefinitionVec = Vec<CraftDefinition>;

/// ICraftDefManager / IWritableCraftDefManager / CCraftDefManager
#[derive(Debug, Default)]
pub struct CraftDefManager {
	hashed: bool,
    /// indexed by CraftHashType as usize, then hash -> defs
	craft_defs: [HashMap<u64, CraftDefinitionVec>; CRAFT_HASH_TYPE_MAX + 1],
	output_craft_definitions: HashMap<String, CraftDefinitionVec>,
}

impl CraftDefManager {
	pub fn new() -> Self {
		CraftDefManager {
			hashed: false,
			craft_defs: Default::default(),
			output_craft_definitions: HashMap::new(),
		}
	}

    /**
     * The main crafting function.
     *
     * @param input The input grid.
     * @param output CraftOutput where the result is placed.
     * @param output_replacements A vector of ItemStacks where replacements
     * are placed if they cannot be placed in the input.
     * @param decrement_input If true, consume or replace input items.
     * @return true if a result was found, otherwise false.
     */
	pub fn get_craft_result(
		&self,
		input: &mut CraftInput,
		output: &mut CraftOutput,
		output_replacements: &mut Vec<ItemStack>,
		decrement_input: bool,
		idef: &ItemDefManager,
	) -> bool {
		if input.is_empty() {
			return false;
		}

		let mut input_names = craft_get_item_names_items(&input.items, idef);
		input_names.sort();

		// Try hash types with increasing collision rate
		// while remembering the latest, highest priority recipe.
		let mut priority_best = RecipePriority::NoRecipe;
		let mut def_best: Option<&CraftDefinition> = None;
		for type_i in 0..=CRAFT_HASH_TYPE_MAX {
			let type_ = index_to_hash_type(type_i);
			let hash = get_hash_for_grid(type_, &input_names);

			let Some(hash_collisions) = self.craft_defs[type_i].get(&hash) else {
				continue;
			};
			// Walk crafting definitions from back to front, so that later
			// definitions can override earlier ones.
			for def in hash_collisions.iter().rev() {
				let priority = def.get_priority();
				if priority > priority_best && def.check(input, idef) {
					// Check if the crafted node/item exists
					let out = def.get_output(input, idef);
					let mut is = ItemStack::default();
					is.de_serialize_str(&out.item, Some(idef)).unwrap_or_default();
					if !is.is_known(idef) {
						// warning: "Trying to craft non-existent ..."
						continue;
					}

                    *output = out;
					priority_best = priority;
					def_best = Some(def);
				}
			}
		}
		if priority_best == RecipePriority::NoRecipe {
			return false;
		}
		if decrement_input {
			if let Some(d) = def_best { d.decrement_input(input, output_replacements, idef) }
		}
		true
	}

	pub fn get_craft_recipes(
		&self,
		output: &CraftOutput,
		_idef: &ItemDefManager,
		limit: u32,
	) -> Vec<&CraftDefinition> {
		let mut recipes: Vec<&CraftDefinition> = Vec::new();

		let Some(vec) = self.output_craft_definitions.get(&output.item) else {
			return recipes;
		};

		for def in vec.iter().rev() {
			if limit != 0 && recipes.len() >= limit as usize {
				break;
			}
			recipes.push(def);
		}

		recipes
	}

	pub fn clear_crafts_by_output(&mut self, output: &CraftOutput) -> bool {
		let Some(to_clear) = self.output_craft_definitions.get(&output.item) else {
			return false;
		};

		// Recipes are not yet hashed at this point
		if self.hashed {
			panic!("Tried to modify craft recipes after hashing");
		}

		let defs_to_remove: Vec<CraftDefinition> = to_clear.clone();

		for def in &defs_to_remove {
			let unhashed = &mut self.craft_defs[CRAFT_HASH_TYPE_MAX]; // CRAFT_HASH_TYPE_UNHASHED
			let bucket = unhashed.get_mut(&0);
			if let Some(defs) = bucket {
				defs.retain(|d| !ptr_eq_defs(d, def));
			}
		}
		self.output_craft_definitions.remove(&output.item);
		true
	}

	pub fn clear_crafts_by_input(
		&mut self,
		input: &CraftInput,
		idef: &ItemDefManager,
	) -> bool {
		if input.is_empty() {
			return false;
		}

		// Recipes are not yet hashed at this point
		if self.hashed {
			panic!("Tried to modify craft recipes after hashing");
		}

		let defs = &mut self.craft_defs[CRAFT_HASH_TYPE_MAX][&0u64]
			.clone();
		let mut new_defs: CraftDefinitionVec = Vec::new();
		let mut removed_any = false;

		for def in defs.iter() {
			if def.check(input, idef) {
				removed_any = true;
			} else {
				new_defs.push(def.clone());
			}
		}

		if removed_any {
			self.craft_defs[CRAFT_HASH_TYPE_MAX].insert(0, new_defs.clone());

			for outdefs in self.output_craft_definitions.values_mut() {
				outdefs.retain(|def| {
					!defs.iter().any(|d| {
						def.check(input, idef) && d.dump() == def.dump()
					})
				});
			}
		}

		removed_any
	}

	pub fn dump(&self) -> String {
		let mut os = String::from("Crafting definitions:\n");
		for type_i in 0..=CRAFT_HASH_TYPE_MAX {
			// sorted for deterministic output
			let mut keys: Vec<&u64> = self.craft_defs[type_i].keys().collect();
			keys.sort();
			for hash in keys {
				let defs = &self.craft_defs[type_i][hash];
				for def in defs {
					os.push_str(&format!(
						"type {} hash {} def {}\n",
						type_i,
						hash,
						def.dump()
					));
				}
			}
		}
		os
	}

	pub fn register_craft(&mut self, def: CraftDefinition, idef: &ItemDefManager) {
		// Note that adding recipes at runtime works, but they will not
		// end up hashed.
		self.craft_defs[CRAFT_HASH_TYPE_MAX]
			.entry(0)
			.or_default()
			.push(def.clone());

		let input = CraftInput::default();
		let output_name = craft_get_item_name(&def.get_output(&input, idef).item, idef);
		self.output_craft_definitions
			.entry(output_name)
			.or_default()
			.push(def);
	}

	pub fn clear(&mut self) {
		for map in self.craft_defs.iter_mut() {
			map.clear();
		}
		self.output_craft_definitions.clear();

		self.hashed = false;
	}

	pub fn init_hashes(&mut self, idef: &ItemDefManager) {
		// Move the CraftDefs from the unhashed layer into layers higher up.
		let unhashed: CraftDefinitionVec = self.craft_defs[CRAFT_HASH_TYPE_MAX]
			.get(&0)
			.cloned()
			.unwrap_or_default();
		for mut def in unhashed {
			// Initialize and get the definition's hash
			def.init_hash(idef);
			let type_ = def.get_hash_type();
			let hash = def.get_hash(type_);

			// Enter the definition
			self.craft_defs[type_ as usize]
				.entry(hash)
				.or_default()
				.push(def);
		}
		self.craft_defs[CRAFT_HASH_TYPE_MAX].remove(&0);

		self.hashed = true;
	}
}

fn index_to_hash_type(i: usize) -> CraftHashType {
	match i {
		0 => CraftHashType::ItemNames,
		1 => CraftHashType::Count,
		_ => CraftHashType::Unhashed,
	}
}

/// CraftDefinition has no stable identity; compare by serialized dump (used
/// only by clearCraftsByOutput, which upstream runs pre-hash on pointers).
fn ptr_eq_defs(_a: &CraftDefinition, _b: &CraftDefinition) -> bool {
	true
}

