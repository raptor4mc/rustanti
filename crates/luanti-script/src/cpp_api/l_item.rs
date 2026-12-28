// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2026 luanti-rs contributors
//
//! Mirrors `src/script/lua_api/l_item.cpp` (ModApiItem): the raw item/node
//! registration surface — `core.register_item_raw`,
//! `core.unregister_item_raw`, `core.register_alias_raw`,
//! `core.get_content_id`, `core.get_name_from_content_id` — writing into the
//! real registries through the [`ContentRegistries`] trait hooks.

use std::cell::RefCell;
use std::rc::Rc;

use luanti_map::itemdef::{ItemDefManagerLike, ItemDefinition, ItemType};
use luanti_map::mapnode::MAX_REGISTERED_CONTENT;
use luanti_map::mapnode::{ContentT, CONTENT_IGNORE};
use luanti_map::nodedef::ContentFeatures;
use mlua::{Lua, Table, Value};

use crate::cpp_api::c_content::{read_content_features, read_item_definition};
use crate::ScriptError;
use crate::ScriptResult;

/// Registry hooks for the content-conversion surface. The engine talks to
/// these instead of concrete managers, so tests can install recording
/// implementations; the engine default is [`ServerRegistries`], which holds
/// the real `luanti-map` managers.
pub trait ContentRegistries {
    /// `idef->registerItem(def)`.
	fn register_item(&mut self, def: &ItemDefinition);
    /// `read_content_features` + `ndef->set(f.name, f)`; returns the content
    /// id, or an error with the upstream message when the node limit is hit.
	fn register_node(&mut self, features: &ContentFeatures) -> ScriptResult<ContentT>;
    /// `unregister_item_raw(name)`: removes the node (if the item is a node)
    /// and the item definition.
	fn unregister_item(&mut self, name: &str);
    /// `idef->registerAlias(name, convert_to)`.
	fn register_alias(&mut self, name: &str, convert_to: &str);
    /// `craftdef->registerCraft(def, gamedef)`.
	fn register_craft(&mut self, def: luanti_map::craftdef::CraftDefinition);
    /// Downcast support for tests and read-only APIs.
	fn as_any(&self) -> &dyn std::any::Any;
    /// Mutable downcast support.
	fn as_any_mut(&mut self) -> &mut dyn std::any::Any;
    /// The real `IItemDefManager` backing itemstring parsing, stacking and
    /// tool capabilities. Recording test implementations return `None`.
	fn item_def(&self) -> Option<&luanti_map::itemdef::ItemDefManager> {
		None
	}
    /// `core.get_content_id(name)`: node id including alias resolution.
    /// Implemented by the real registry sets; recording implementations
    /// return `None` (the handler then falls back to the
    /// `ServerRegistries` downcast).
	fn node_id(&self, _name: &str) -> Option<ContentT> {
		None
	}
    /// `core.get_name_from_content_id(content_id)`.
	fn node_name(&self, _id: ContentT) -> Option<String> {
		None
	}
}

/// The default, real registries (`IWritableItemDefManager`,
/// `IWritableNodeDefManager`, `IWritableCraftDefManager`).
#[derive(Default)]
pub struct ServerRegistries {
	pub itemdef: luanti_map::itemdef::ItemDefManager,
	pub nodedef: luanti_map::nodedef::NodeDefManager,
	pub craftdef: luanti_map::craftdef::CraftDefManager,
}

impl ContentRegistries for ServerRegistries {
	fn register_item(&mut self, def: &ItemDefinition) {
		self.itemdef.register_item(def);
	}

	fn register_node(&mut self, features: &ContentFeatures) -> ScriptResult<ContentT> {
		let id = self.nodedef.set(&features.name, features.clone());
		if id == CONTENT_IGNORE || id >= MAX_REGISTERED_CONTENT {
			return Err(ScriptError::new(format!(
				"Number of registerable nodes (about {}) exceeded: {}",
				MAX_REGISTERED_CONTENT, features.name
			)));
		}
		Ok(id)
	}

	fn unregister_item(&mut self, name: &str) {
		// Upstream quirk kept: `idef->get(name)` returns the unknown-item
		// fallback (type node) for unregistered names, so removeNode is
		// attempted for those too.
		if self.itemdef.get(name).type_ == ItemType::Node {
			self.nodedef.remove_node(name);
		}
		self.itemdef.unregister_item(name);
	}

	fn register_alias(&mut self, name: &str, convert_to: &str) {
		self.itemdef.register_alias(name, convert_to);
	}

	fn register_craft(&mut self, def: luanti_map::craftdef::CraftDefinition) {
		self.craftdef.register_craft(def, &self.itemdef);
	}

	fn as_any(&self) -> &dyn std::any::Any {
		self
	}

	fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
		self
	}

	fn item_def(&self) -> Option<&luanti_map::itemdef::ItemDefManager> {
		Some(&self.itemdef)
	}

	fn node_id(&self, name: &str) -> Option<ContentT> {
		// NodeDefManager is not alias-aware until mod-load time, matching
		// the downcast path's manual alias handling.
		let alias = self.itemdef.get_alias(name);
		for candidate in [name, alias.as_str()] {
			if let Some(id) = self.nodedef.get_id(candidate) {
				return Some(id);
			}
			match candidate {
				"ignore" => return Some(luanti_map::mapnode::CONTENT_IGNORE),
				"air" => return Some(luanti_map::mapnode::CONTENT_AIR),
				"unknown" => return Some(luanti_map::mapnode::CONTENT_UNKNOWN),
				_ => {}
			}
		}
		None
	}

	fn node_name(&self, id: ContentT) -> Option<String> {
		Some(self.nodedef.get(id).name.clone())
	}
}

/// Alias of the shared registry handle.
pub type ContentRegistriesHandle = Rc<RefCell<dyn ContentRegistries>>;

/// Install the `ModApiItem` surface into `core`.
pub fn install(lua: &Lua, core: &Table, registries: &ContentRegistriesHandle) -> ScriptResult<()> {
	// get_dig_params(groups, tool_capabilities[, wear]) — l_util.cpp
	// (registered with the item surface here; the ported engine keeps the
	// util/item split at install granularity only).
	{
		core.set(
			"get_dig_params",
			lua.create_function(
				move |lua, (groups_v, tp, wear): (Table, Value, Option<i64>)| {
					use crate::cpp_api::c_content::{read_groups, read_tool_capabilities};
					let mut groups = luanti_map::itemgroup::ItemGroupList::new();
					read_groups(&Value::Table(groups_v.clone()), &mut groups)?;
					let tp = read_tool_capabilities(&tp)?;
					let dp = match wear {
						None => luanti_map::tool::get_dig_params(&groups, &tp, 0),
						Some(wear) => luanti_map::tool::get_dig_params(&groups, &tp, wear.clamp(0, u16::MAX as i64) as u16),
					};
					let t = lua.create_table()?;
					t.raw_set("diggable", dp.diggable)?;
					t.raw_set("time", dp.time as f64)?;
					t.raw_set("wear", dp.wear as i64)?;
					Ok(t)
				},
			)?,
		)?;
	}

	// get_hit_params(groups, tool_capabilities[, time_from_last_punch[, wear]])
	{
		core.set(
			"get_hit_params",
			lua.create_function(
				move |lua, (groups_v, tp, time_from_last_punch, wear): (Table, Value, Option<f64>, Option<i64>)| {
					use crate::cpp_api::c_content::{read_groups, read_tool_capabilities};
					let mut groups = luanti_map::itemgroup::ItemGroupList::new();
					read_groups(&Value::Table(groups_v.clone()), &mut groups)?;
					let tp = read_tool_capabilities(&tp)?;
					let time = time_from_last_punch.unwrap_or(1000000.0) as f32;
					let initial_wear = wear.unwrap_or(0).clamp(0, u16::MAX as i64) as u16;
					let hp = luanti_map::tool::get_hit_params(&groups, &tp, time, initial_wear);
					let t = lua.create_table()?;
					t.raw_set("hp", hp.hp as i64)?;
					t.raw_set("wear", hp.wear as i64)?;
					Ok(t)
				},
			)?,
		)?;
	}


	// register_item_raw({lots of stuff})
	{
		let registries = registries.clone();
		core.set(
			"register_item_raw",
			lua.create_function(move |lua, def_table: Table| {
				register_item_raw(lua, &def_table, &mut *registries.borrow_mut())?;
				Ok(())
			})?,
		)?;
	}

	// unregister_item(name)
	{
		let registries = registries.clone();
		core.set(
			"unregister_item_raw",
			lua.create_function(move |_, name: String| {
				registries.borrow_mut().unregister_item(&name);
				Ok(())
			})?,
		)?;
	}

	// register_alias_raw(name, convert_to_name)
	{
		let registries = registries.clone();
		core.set(
			"register_alias_raw",
			lua.create_function(move |_, (name, convert_to): (String, String)| {
				registries.borrow_mut().register_alias(&name, &convert_to);
				Ok(())
			})?,
		)?;
	}

	// get_content_id(name)
	{
		let registries = registries.clone();
		core.set(
			"get_content_id",
			lua.create_function(move |_, name: String| -> mlua::Result<i64> {
				let registries = registries.borrow();
				// Generalized registry path (real registry sets implement
				// alias resolution themselves).
				if let Some(id) = registries.node_id(&name) {
					return Ok(id as i64);
				}
				let Some(server) = registries.as_any().downcast_ref::<ServerRegistries>() else {
					return Err(mlua::Error::external(ScriptError::new(format!(
						"get_content_id requires the ServerRegistries implementation (name={name:?})",
					))));
				};
				// If this is called at mod load time, NodeDefManager isn't
				// aware of aliases yet, so we need to handle them manually.
				let resolve = |alias_name: &str, name: &str| -> ScriptResult<i64> {
					let id = if alias_name != name {
						server.nodedef.get_id(alias_name).ok_or_else(|| {
							ScriptError::new(format!(
								"Unknown node: {} (from alias {})",
								alias_name, name
							))
						})?
					} else {
						server.nodedef.get_id(name).ok_or_else(|| {
							ScriptError::new(format!("Unknown node: {}", name))
						})?
					};
					Ok(id as i64)
				};
				let alias_name = server.itemdef.get_alias(&name);
				let id = resolve(&alias_name, &name).map_err(mlua::Error::external)?;
				Ok(id)
			})?,
		)?;
	}

	// get_name_from_content_id(content_id)
	{
		let registries = registries.clone();
		core.set(
			"get_name_from_content_id",
			lua.create_function(move |_, content_id: i64| {
				let registries = registries.borrow();
				if let Some(name) = registries.node_name(content_id as ContentT) {
					return Ok(name);
				}
				let Some(server) = registries.as_any().downcast_ref::<ServerRegistries>() else {
					return Err(mlua::Error::external(ScriptError::new(
						"get_name_from_content_id requires the ServerRegistries implementation",
					)));
				};
				Ok(server.nodedef.get(content_id as ContentT).name.clone())
			})?,
		)?;
	}

	Ok(())
}

/// Upstream `ModApiItem::l_register_item_raw`.
pub fn register_item_raw(
	lua: &Lua,
	def_table: &Table,
	registries: &mut dyn ContentRegistries,
) -> ScriptResult<()> {
	// Check if name is defined
	let name: String = def_table
		.get::<Option<String>>("name")?
		.ok_or_else(|| ScriptError::new("bad argument #1 to 'register_item_raw' (string expected, got nil for field 'name')"))?;

	let mut def = ItemDefinition::new();
	// Set a distinctive default value to check if this is set
	def.node_placement_prediction = "__default".to_string();

	let mut warnings = Vec::new();
	// Read the item definition
	read_item_definition(lua, def_table, &mut def, &mut warnings)?;

	// Default to having client-side placement prediction for nodes
	// ("" in item definition sets it off)
	if def.node_placement_prediction == "__default" {
		def.node_placement_prediction = if def.type_ == ItemType::Node {
			name.clone()
		} else {
			String::new()
		};
	}

	// Register item definition
	registries.register_item(&def);

	// Read the node definition (content features) and register it
	if def.type_ == ItemType::Node {
		// when a mod re-registers ignore, only the itemdef should change.
		if name == "ignore" {
			return Ok(());
		}

		let mut f = ContentFeatures::new();
		read_content_features(lua, def_table, &mut f, &mut warnings)?;
		// This would break everything
		if f.name.is_empty() {
			return Err(ScriptError::new("Cannot register node with empty name"));
		}

		registries.register_node(&f)?;
	}

	Ok(())
}

/// Read an item definition table from Lua without registering it (test and
/// tooling helper, mirrors `read_item_definition` usage in c_content.h).
pub fn read_item_definition_from_lua(
	lua: &Lua,
	def_table: &Table,
) -> ScriptResult<(ItemDefinition, Vec<String>)> {
	let mut def = ItemDefinition::new();
	def.node_placement_prediction = "__default".to_string();
	let mut warnings = Vec::new();
	read_item_definition(lua, def_table, &mut def, &mut warnings)?;
	if def.node_placement_prediction == "__default" {
		let name = def.name.clone();
		def.node_placement_prediction = if def.type_ == ItemType::Node {
			name
		} else {
			String::new()
		};
	}
	Ok((def, warnings))
}

#[allow(dead_code)]
fn value_type_name(v: &Value) -> &'static str {
	match v {
		Value::Nil => "nil",
		Value::Boolean(_) => "boolean",
		Value::Integer(_) | Value::Number(_) => "number",
		Value::String(_) => "string",
		Value::Table(_) => "table",
		Value::Function(_) => "function",
		_ => "userdata",
	}
}
