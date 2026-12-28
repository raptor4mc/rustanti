// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2026 luanti-rs contributors
//
// Mirrors `src/script/lua_api/l_inventory.cpp` (InvRef + ModApiInventory):
// the full InvRef metatable (`is_empty`, `get_size`, `set_size`,
// `get_width`, `set_width`, `get_stack`, `set_stack`, `get_list`,
// `set_list`, `get_lists`, `set_lists`, `add_item`, `room_for_item`,
// `contains_item`, `remove_item`, `get_location`) plus the mod API surface
// (`core.get_inventory`, `core.create_detached_inventory_raw`,
// `core.remove_detached_inventory_raw`), backed by real `luanti-map`
// inventories through the [`InventoryMgrs`] trait hooks.
//
// Also mirrors `InventoryLocation::serialize`/`deSerialize`
// (`src/inventorymanager.cpp`) for the byte-exact location encoding.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use luanti_map::inventory::{Inventory, ItemStack};
use luanti_map::itemdef::ItemDefManager;
use luanti_map::serveractiveobject::InventoryLocation;
use mlua::{Lua, Table, UserData, UserDataMethods, Value};

use crate::cpp_api::l_item::{ContentRegistries, ContentRegistriesHandle};
use crate::ScriptResult;

/// Separator used by `ServerInventoryMgr` for per-player detached
/// inventories (upstream: `name + '\x01' + player`).
const DETACHED_PLAYER_SEP: char = '\x01';

/// Hooks onto the server inventory manager (`IServerInventoryManager`):
/// script-side inventory access resolves locations through these so tests
/// can install their own backing store.
pub trait InventoryMgrs {
    /// `getInventory(location)` — mutable access while the caller operates.
	fn inventory_mut(&mut self, loc: &InventoryLocation) -> Option<&mut Inventory>;
    /// `setInventoryModified(location)` (no-op when it does not exist).
	fn set_inventory_modified(&mut self, loc: &InventoryLocation);
    /// `createDetachedInventory(name, idef, player)` — true if created.
	fn create_detached_inventory(&mut self, name: &str, player: &str) -> bool;
    /// `removeDetachedInventory(name)` — true if anything was removed.
	fn remove_detached_inventory(&mut self, name: &str) -> bool;
    /// Downcast support for tests.
	fn as_any(&self) -> &dyn std::any::Any;
    /// Mutable downcast support.
	fn as_any_mut(&mut self) -> &mut dyn std::any::Any;
}

/// Alias of the shared inventory-manager handle.
pub type InventoryMgrsHandle = Rc<RefCell<dyn InventoryMgrs>>;

/// Default real inventory manager: one `Inventory` per player / node meta
/// location (keyed by the byte-exact `InventoryLocation` encoding) plus the
/// detached inventory namespace.
#[derive(Default)]
pub struct ServerInventoryMgr {
	inventories: HashMap<String, Inventory>,
	detached: HashMap<String, Inventory>,
}

impl InventoryMgrs for ServerInventoryMgr {
	fn inventory_mut(&mut self, loc: &InventoryLocation) -> Option<&mut Inventory> {
		match loc {
			InventoryLocation::Player(name) => {
				self.inventories.get_mut(&format!("player:{name}"))
			}
			InventoryLocation::NodeMeta { p } => self
				.inventories
				.get_mut(&format!("nodemeta:{},{},{}", p.x, p.y, p.z)),
			InventoryLocation::Detached(name) => {
				if self.detached.contains_key(name) {
					self.detached.get_mut(name)
				} else {
					// Per-player detached inventory: "name\x01player".
					let prefix = format!("{name}{DETACHED_PLAYER_SEP}");
					self.detached
						.iter_mut()
						.find(|(key, _)| key.starts_with(&prefix))
						.map(|(_, inv)| inv)
				}
			}
			InventoryLocation::Invalid | InventoryLocation::CurrentPlayer => None,
		}
	}

	fn set_inventory_modified(&mut self, loc: &InventoryLocation) {
		if let Some(inv) = self.inventory_mut(loc) {
			inv.set_modified(true);
		}
	}

	fn create_detached_inventory(&mut self, name: &str, player: &str) -> bool {
		let key = if player.is_empty() {
			name.to_string()
		} else {
			format!("{name}{DETACHED_PLAYER_SEP}{player}")
		};
		if self.detached.contains_key(&key) {
			return false;
		}
		self.detached.insert(key, Inventory::new());
		true
	}

	fn remove_detached_inventory(&mut self, name: &str) -> bool {
		let prefix = format!("{name}{DETACHED_PLAYER_SEP}");
		let mut removed = false;
		self.detached.retain(|key, _| {
			if key == name || key.starts_with(&prefix) {
				removed = true;
				return false;
			}
			true
		});
		removed
	}

	fn as_any(&self) -> &dyn std::any::Any {
		self
	}

	fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
		self
	}
}

/// `InventoryLocation::serialize` — the byte-exact string encoding.
pub fn location_dump(loc: &InventoryLocation) -> String {
	match loc {
		InventoryLocation::Invalid => "undefined".to_string(),
		InventoryLocation::CurrentPlayer => "current_player".to_string(),
		InventoryLocation::Player(name) => format!("player:{name}"),
		InventoryLocation::NodeMeta { p } => format!("nodemeta:{},{},{}", p.x, p.y, p.z),
		InventoryLocation::Detached(name) => format!("detached:{name}"),
	}
}

/// `InventoryLocation::deSerialize` — parse the byte-exact encoding; errors
/// with the upstream message for unknown prefixes.
pub fn location_parse(s: &str) -> ScriptResult<InventoryLocation> {
	let (tname, rest) = match s.split_once(':') {
		Some((t, r)) => (t, r),
		None => (s, ""),
	};
	match tname {
		"undefined" => Ok(InventoryLocation::Invalid),
		"current_player" => Ok(InventoryLocation::CurrentPlayer),
		"player" => Ok(InventoryLocation::Player(rest.to_string())),
		"nodemeta" => {
			let nums: Vec<i16> = rest
				.split(',')
				.map(|part| part.parse::<i64>().map_err(|_| serialization_error()))
				.collect::<ScriptResult<Vec<i64>>>()?
				.into_iter()
				.map(|v| v as i16)
				.collect();
			if nums.len() != 3 {
				return Err(serialization_error());
			}
			Ok(InventoryLocation::NodeMeta {
				p: luanti_map::irr_math::V3s16::new(nums[0], nums[1], nums[2]),
			})
		}
		"detached" => Ok(InventoryLocation::Detached(rest.to_string())),
		_ => Err(serialization_error()),
	}
}

/// Serialization-error helper carrying the upstream message.
fn serialization_error() -> crate::ScriptError {
	crate::ScriptError::new("Unknown InventoryLocation type")
}

/// InvRef: a location + the manager handles needed to resolve it.
pub struct InvRef {
	loc: InventoryLocation,
	inventories: InventoryMgrsHandle,
	registries: ContentRegistriesHandle,
}

/// `InvRef::create` (C side only; cannot be constructed from Lua).
pub fn create(
	lua: &Lua,
	loc: InventoryLocation,
	inventories: &InventoryMgrsHandle,
	registries: &ContentRegistriesHandle,
) -> mlua::Result<mlua::AnyUserData> {
	lua.create_userdata(InvRef {
		loc,
		inventories: inventories.clone(),
		registries: registries.clone(),
	})
}

impl InvRef {
	fn idef(&self) -> mlua::Result<std::cell::Ref<'_, ItemDefManager>> {
		std::cell::Ref::filter_map(self.registries.borrow(), ContentRegistries::item_def)
			.map_err(|_| {
				mlua::Error::external(crate::ScriptError::new(
					"InvRef APIs require the ServerRegistries implementation",
				))
			})
	}
}

impl UserData for InvRef {
	fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
		// is_empty(self, listname) -> true/false
		methods.add_method("is_empty", |_, this, listname: String| {
			let mut inv = this.inventories.borrow_mut();
			Ok(match inv.inventory_mut(&this.loc) {
				Some(inv) => match inv.get_list(&listname) {
					Some(list) => list.get_used_slots() == 0,
					None => true,
				},
				None => true,
			})
		});

		// get_size(self, listname) -> number
		methods.add_method("get_size", |_, this, listname: String| {
			let mut inv = this.inventories.borrow_mut();
			Ok(match inv
				.inventory_mut(&this.loc)
				.and_then(|inv| inv.get_list(&listname))
			{
				Some(list) => list.get_size() as i64,
				None => 0,
			})
		});

		// get_width(self, listname) -> number
		methods.add_method("get_width", |_, this, listname: String| {
			let mut inv = this.inventories.borrow_mut();
			Ok(match inv
				.inventory_mut(&this.loc)
				.and_then(|inv| inv.get_list(&listname))
			{
				Some(list) => list.get_width() as i64,
				None => 0,
			})
		});

		// set_size(self, listname, size) -> true/false
		methods.add_method("set_size", |_, this, (listname, newsize): (String, i64)| {
			let mut inv = this.inventories.borrow_mut();
			if newsize < 0 {
				return Ok(false);
			}
			let Some(inv_ref) = inv.inventory_mut(&this.loc) else {
				return Ok(false);
			};
			if newsize == 0 {
				inv_ref.delete_list(&listname);
			} else if let Some(list) = inv_ref.get_list_mut(&listname) {
				list.set_size(newsize as u32);
			} else if inv_ref.add_list(&listname, newsize as u32).is_none() {
				return Ok(false);
			}
			inv_ref.set_modified(true);
			Ok(true)
		});

		// set_width(self, listname, size) -> true/false
		methods.add_method("set_width", |_, this, (listname, newwidth): (String, i64)| {
			let mut inv = this.inventories.borrow_mut();
			if newwidth < 0 {
				return Ok(false);
			}
			let Some(inv_ref) = inv.inventory_mut(&this.loc) else {
				return Ok(false);
			};
			let Some(list) = inv_ref.get_list_mut(&listname) else {
				return Ok(false);
			};
			list.set_width(newwidth as u32);
			inv_ref.set_modified(true);
			Ok(true)
		});

		// get_stack(self, listname, i) -> itemstack
		methods.add_method("get_stack", |lua, this, (listname, i): (String, i64)| {
			let mut inv = this.inventories.borrow_mut();
			let item = inv
				.inventory_mut(&this.loc)
				.and_then(|inv| inv.get_list(&listname).cloned())
				.filter(|list| i >= 1 && i <= list.get_size() as i64)
				.and_then(|list| list.get_item((i - 1) as u32).ok().cloned())
				.unwrap_or_default();
			crate::cpp_api::l_item_stack::LuaItemStack::create(
				lua, item, &this.registries,
			)
		});

		// set_stack(self, listname, i, stack) -> true/false
		methods.add_method(
			"set_stack",
			|lua, this, (listname, i, value): (String, i64, Value)| {
				let idef = this.idef()?;
				let newitem = crate::cpp_api::l_item_stack::read_item(lua, &value, &idef)
					.map_err(mlua::Error::external)?;
				let mut inv = this.inventories.borrow_mut();
				let Some(inv_ref) = inv.inventory_mut(&this.loc) else {
					return Ok(false);
				};
				let ok = match inv_ref.get_list_mut(&listname) {
					Some(list)
						if i >= 1 && i <= list.get_size() as i64 =>
					{
						list.change_item((i - 1) as u32, &newitem);
						true
					}
					_ => false,
				};
				if ok {
					inv_ref.set_modified(true);
				}
				Ok(ok)
			},
		);

		// get_list(self, listname) -> list or nil
		methods.add_method("get_list", |lua, this, listname: String| {
			let mut inv = this.inventories.borrow_mut();
			let Some(inv_ref) = inv.inventory_mut(&this.loc) else {
				return Ok(Value::Nil);
			};
			let Some(list) = inv_ref.get_list(&listname) else {
				return Ok(Value::Nil);
			};
			let t = lua.create_table()?;
			for (idx, item) in list.get_items().iter().enumerate() {
				t.set(
					idx + 1,
					crate::cpp_api::l_item_stack::LuaItemStack::create(
						lua,
						item.clone(),
						&this.registries,
					)?,
				)?;
			}
			Ok(Value::Table(t))
		});

		// set_list(self, listname, list)
		methods.add_method("set_list", |lua, this, (listname, value): (String, Value)| {
			let mut inv = this.inventories.borrow_mut();
			let Some(inv_ref) = inv.inventory_mut(&this.loc) else {
				return Ok(());
			};
			let forcesize = inv_ref
				.get_list(&listname)
				.map(|l| l.get_size() as i64)
				.unwrap_or(-1);
			read_inventory_list(lua, &value, inv_ref, &listname, forcesize, &this.registries)
				.map_err(mlua::Error::external)?;
			inv_ref.set_modified(true);
			Ok(())
		});

		// get_lists(self) -> table or nothing
		methods.add_method("get_lists", |lua, this, ()| {
			let mut inv = this.inventories.borrow_mut();
			let Some(inv_ref) = inv.inventory_mut(&this.loc) else {
				return Ok(Value::Nil);
			};
			let t = lua.create_table()?;
			for list in inv_ref.get_lists() {
				let lt = lua.create_table()?;
				for (idx, item) in list.get_items().iter().enumerate() {
					lt.set(
						idx + 1,
						crate::cpp_api::l_item_stack::LuaItemStack::create(
							lua,
							item.clone(),
							&this.registries,
						)?,
					)?;
				}
				t.set(list.get_name(), lt)?;
			}
			Ok(Value::Table(t))
		});

		// set_lists(self, lists)
		methods.add_method("set_lists", |lua, this, lists: Table| {
			let mut inv = this.inventories.borrow_mut();
			let Some(inv_ref) = inv.inventory_mut(&this.loc) else {
				return Ok(());
			};
			// Make a temporary inventory in case reading fails.
			let mut temp_inv = inv_ref.clone();
			temp_inv.clear();
			for pair in lists.pairs::<String, Value>() {
				let (listname, value) = pair?;
				read_inventory_list(
					lua,
					&value,
					&mut temp_inv,
					&listname,
					-1,
					&this.registries,
				)
				.map_err(mlua::Error::external)?;
			}
            *inv_ref = temp_inv;
			inv_ref.set_modified(true);
			Ok(())
		});

		// add_item(self, listname, stack) -> leftover itemstack
		methods.add_method(
			"add_item",
			|lua, this, (listname, value): (String, Value)| {
				let idef = this.idef()?;
				let item =
					crate::cpp_api::l_item_stack::read_item(lua, &value, &idef)
						.map_err(mlua::Error::external)?;
				let mut inv = this.inventories.borrow_mut();
				let leftover = match inv.inventory_mut(&this.loc) {
					None => item,
					Some(inv_ref) => match inv_ref.get_list_mut(&listname) {
						Some(list) => {
							let leftover = list.add_item(&item, &idef);
							if leftover.count != item.count {
								inv.set_inventory_modified(&this.loc);
							}
							leftover
						}
						None => item,
					},
				};
				crate::cpp_api::l_item_stack::LuaItemStack::create(
					lua,
					leftover,
					&this.registries,
				)
			},
		);

		// room_for_item(self, listname, stack) -> true/false
		methods.add_method(
			"room_for_item",
			|lua, this, (listname, value): (String, Value)| {
				let idef = this.idef()?;
				let item =
					crate::cpp_api::l_item_stack::read_item(lua, &value, &idef)
						.map_err(mlua::Error::external)?;
				let mut inv = this.inventories.borrow_mut();
				Ok(match inv
					.inventory_mut(&this.loc)
					.and_then(|inv| inv.get_list(&listname).cloned())
				{
					Some(list) => list.room_for_item(&item, &idef),
					None => false,
				})
			},
		);

		// contains_item(self, listname, stack, [match_meta]) -> true/false
		methods.add_method(
			"contains_item",
			|lua, this, (listname, value, match_meta): (String, Value, Option<bool>)| {
				let idef = this.idef()?;
				let item =
					crate::cpp_api::l_item_stack::read_item(lua, &value, &idef)
						.map_err(mlua::Error::external)?;
				let mut inv = this.inventories.borrow_mut();
				Ok(match inv
					.inventory_mut(&this.loc)
					.and_then(|inv| inv.get_list(&listname).cloned())
				{
					Some(list) => list.contains_item(&item, match_meta.unwrap_or(false)),
					None => false,
				})
			},
		);

		// remove_item(self, listname, stack, [match_meta]) -> itemstack
		methods.add_method(
			"remove_item",
			|lua, this, (listname, value, match_meta): (String, Value, Option<bool>)| {
				let idef = this.idef()?;
				let item =
					crate::cpp_api::l_item_stack::read_item(lua, &value, &idef)
						.map_err(mlua::Error::external)?;
				let mut inv = this.inventories.borrow_mut();
				let removed = match inv.inventory_mut(&this.loc) {
					Some(inv_ref) => {
						let removed = inv_ref
							.get_list_mut(&listname)
							.map(|list| {
								list.remove_item(&item, match_meta.unwrap_or(false), &idef)
							})
							.unwrap_or_default();
						inv.set_inventory_modified(&this.loc);
						removed
					}
					None => ItemStack::default(),
				};
				crate::cpp_api::l_item_stack::LuaItemStack::create(
					lua,
					removed,
					&this.registries,
				)
			},
		);

		// get_location(self) -> location table
		methods.add_method("get_location", |lua, this, ()| {
			let t = lua.create_table()?;
			match &this.loc {
				InventoryLocation::Player(name) => {
					t.set("type", "player")?;
					t.set("name", name.clone())?;
				}
				InventoryLocation::NodeMeta { p } => {
					t.set("type", "node")?;
					let pos = lua.create_table()?;
					pos.set("x", p.x as i64)?;
					pos.set("y", p.y as i64)?;
					pos.set("z", p.z as i64)?;
					t.set("pos", pos)?;
				}
				InventoryLocation::Detached(name) => {
					t.set("type", "detached")?;
					t.set("name", name.clone())?;
				}
				InventoryLocation::Invalid | InventoryLocation::CurrentPlayer => {
					t.set("type", "undefined")?;
				}
			}
			Ok(t)
		});
	}
}

/// Upstream `read_items` (c_content.cpp): an array table of stack values,
/// indexed from 1; non-1-based indices raise "Invalid inventory list index".
fn read_items(
	lua: &Lua,
	table: &Table,
	idef: &ItemDefManager,
) -> ScriptResult<Vec<ItemStack>> {
	let mut items: Vec<ItemStack> = Vec::new();
	for pair in table.pairs::<Value, Value>() {
		let (key, value) = pair?;
		let key_i = match key {
			Value::Integer(k) => k,
			_ => {
				return Err(crate::ScriptError::new("Invalid inventory list index"));
			}
		};
		if key_i < 1 {
			return Err(crate::ScriptError::new("Invalid inventory list index"));
		}
		if items.len() < key_i as usize {
			items.resize(key_i as usize, ItemStack::default());
		}
		items[(key_i - 1) as usize] =
			crate::cpp_api::l_item_stack::read_item(lua, &value, idef)?;
	}
	Ok(items)
}

/// Upstream `read_inventory_list` (c_content.cpp): nil deletes the list,
/// otherwise items are written into a list created/resized to `forcesize`
/// (or `items.len()` when `forcesize < 0`).
fn read_inventory_list(
	lua: &Lua,
	value: &Value,
	inv: &mut Inventory,
	name: &str,
	forcesize: i64,
	registries: &ContentRegistriesHandle,
) -> ScriptResult<()> {
	if matches!(value, Value::Nil) {
		inv.delete_list(name);
		return Ok(());
	}
	let Value::Table(table) = value else {
		return Err(crate::ScriptError::new("Invalid inventory list index"));
	};
	let idef = std::cell::Ref::filter_map(
		registries.borrow(),
		ContentRegistries::item_def,
	)
	.map_err(|_| {
		crate::ScriptError::new(
			"InvRef APIs require the ServerRegistries implementation",
		)
	})?;
	let items = read_items(lua, table, &idef)?;
	let listsize = if forcesize >= 0 {
		forcesize as u32
	} else {
		items.len() as u32
	};
	let Some(list) = inv.add_list(name, listsize) else {
		return Err(crate::ScriptError::new(format!(
			"inventory list: cannot create list named '{name}'"
		)));
	};
	for (i, item) in items.into_iter().enumerate() {
		if i as u32 == listsize {
			break; // Truncate provided list of items
		}
		list.change_item(i as u32, &item);
	}
	Ok(())
}

/// `check_v3s16`: node meta positions are read as {x=,y=,z=} integer-ish
/// tables (upstream accepts any number and truncates).
fn check_v3s16(table: &Table) -> ScriptResult<luanti_map::irr_math::V3s16> {
	let get = |key: &str| -> ScriptResult<i64> {
		let v: Option<f64> = table.get(key)?;
		v.map(|f| f as i64)
			.ok_or_else(|| crate::ScriptError::new(format!("Invalid node position ({key})")))
	};
	let (x, y, z) = (get("x")?, get("y")?, get("z")?);
	Ok(luanti_map::irr_math::V3s16::new(x as i16, y as i16, z as i16))
}

/// Read an InventoryLocation table (`{type=..., ...}`) as upstream
/// `ModApiInventory::l_get_inventory` does.
pub fn read_inventory_location(table: &Table) -> ScriptResult<InventoryLocation> {
	let type_: String = table.get("type")?;
	match type_.as_str() {
		"node" => {
			let pos: Table = table.get("pos")?;
			Ok(InventoryLocation::NodeMeta { p: check_v3s16(&pos)? })
		}
		"player" => Ok(InventoryLocation::Player(table.get::<String>("name")?)),
		"detached" => Ok(InventoryLocation::Detached(table.get::<String>("name")?)),
		// Upstream leaves the location UNDEFINED for unknown types, which
		// then resolves to no inventory (nil).
		_ => Ok(InventoryLocation::Invalid),
	}
}

/// Install the ModApiInventory surface into `core`.
pub fn install(
	lua: &Lua,
	core: &Table,
	registries: &ContentRegistriesHandle,
	inventories: &InventoryMgrsHandle,
) -> ScriptResult<()> {
	// get_inventory(location)
	{
		let inventories = inventories.clone();
		let registries = registries.clone();
		core.set(
			"get_inventory",
			lua.create_function(move |lua, table: Table| -> mlua::Result<Value> {
				let loc = read_inventory_location(&table).map_err(mlua::Error::external)?;
				if inventories.borrow_mut().inventory_mut(&loc).is_some() {
					Ok(Value::UserData(create(
						lua,
						loc,
						&inventories,
						&registries,
					)?))
				} else {
					Ok(Value::Nil)
				}
			})?,
		)?;
	}

	// create_detached_inventory_raw(name, [player_name])
	{
		let inventories = inventories.clone();
		let registries = registries.clone();
		core.set(
			"create_detached_inventory_raw",
			lua.create_function(move |lua, (name, player): (String, Option<String>)| -> mlua::Result<Value> {
				let player = player.unwrap_or_default();
				if inventories
					.borrow_mut()
					.create_detached_inventory(&name, &player)
				{
					Ok(Value::UserData(create(
						lua,
						InventoryLocation::Detached(name),
						&inventories,
						&registries,
					)?))
				} else {
					Ok(Value::Nil)
				}
			})?,
		)?;
	}

	// remove_detached_inventory_raw(name)
	{
		let inventories = inventories.clone();
		core.set(
			"remove_detached_inventory_raw",
			lua.create_function(move |_, name: String| -> mlua::Result<bool> {
				Ok(inventories.borrow_mut().remove_detached_inventory(&name))
			})?,
		)?;
	}

	Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
	use super::*;

	fn test_base() -> (
		crate::cpp_api::s_base::ScriptApiBase,
		Rc<RefCell<ServerInventoryMgr>>,
	) {
		let base = crate::cpp_api::s_base::ScriptApiBase::new(
			"/root/oc/luanti-master/builtin",
			"/tmp/world",
		)
		.unwrap();
		let inventories = base.inventories();
		(base, inventories)
	}

	#[test]
	fn test_location_encoding_roundtrip_bytes() {
		let locs = [
			(InventoryLocation::Invalid, "undefined"),
			(InventoryLocation::CurrentPlayer, "current_player"),
			(
				InventoryLocation::Player("singleplayer".to_string()),
				"player:singleplayer",
			),
			(
				InventoryLocation::NodeMeta {
					p: luanti_map::irr_math::V3s16::new(1, 2, 3),
				},
				"nodemeta:1,2,3",
			),
			(
				InventoryLocation::Detached("creative_trash".to_string()),
				"detached:creative_trash",
			),
		];
		for (loc, expected) in locs {
			assert_eq!(location_dump(&loc), expected, "dump {expected}");
			assert_eq!(
				location_parse(expected).unwrap(),
				loc,
				"parse roundtrip {expected}"
			);
		}
		assert_eq!(
			location_parse("weird:thing").unwrap_err().message,
			"Unknown InventoryLocation type"
		);
		assert_eq!(
			location_parse("nodemeta:1,2").unwrap_err().message,
			"Unknown InventoryLocation type"
		);
	}

	#[test]
	fn test_lua_callback_manipulates_real_detached_inventory() {
		let (base, inventories) = test_base();
		crate::builtin_boot::boot_builtin(
			&base,
			"/root/oc/luanti-master/builtin",
			crate::builtin_boot::BuiltinMode::Game,
		)
		.unwrap();
		base.set_origin_direct("invtest");
		// Register two real items through the real surface.
		base.lua()
			.load(
				r#"core.register_craftitem("invtest:stone", {description="Stone"})
				core.register_craftitem("invtest:stick", {description="Stick"})"#,
			)
			.exec()
			.unwrap();
		// A builtin-level callback drives the real inventory through InvRef.
		base.lua()
			.load(
				r#"core.register_builtin_generic("on_inv_test", function()
					local inv = core.get_inventory({type="detached", name="testinv"})
					assert(inv, "get_inventory returned nil")
					assert(inv:set_size("main", 8))
					for i = 1, 8 do
						assert(inv:add_item("main", "invtest:stone 99"):is_empty())
					end
					-- All 8 slots hold 99 stones now: nothing fits anymore.
					local left = inv:add_item("main", "invtest:stone 900")
					assert(left:get_count() == 900, "overflow count " .. left:get_count())
					assert(left:get_name() == "invtest:stone")
					assert(not inv:room_for_item("main", "invtest:stick 12"))
					local removed = inv:remove_item("main", "invtest:stone 30")
					assert(removed:get_count() == 30)
					local stack = inv:get_stack("main", 1)
					assert(stack:get_count() == 99)
					assert(inv:set_stack("main", 2, {name="invtest:stick", count=5, wear=7}))
					assert(inv:get_stack("main", 2):get_wear() == 7)
					assert(not inv:set_stack("main", 9, "invtest:stone"))
					assert(not inv:is_empty("main"))
					local list = inv:get_list("main")
					assert(#list == 8 and list[1]:get_name() == "invtest:stone")
					return inv:get_size("main")
				end)"#,
			)
			.exec()
			.unwrap();
		// Create the detached inventory before firing the callback.
		inventories
			.borrow_mut()
			.create_detached_inventory("testinv", "");
		let out = base
			.run_callbacks("on_inv_test", [Value::Nil])
			.unwrap()
			.unwrap();
		assert_eq!(out, Value::Integer(8));

		// Verify the real Inventory was mutated.
		let inv = inventories
			.borrow_mut()
			.inventory_mut(&InventoryLocation::Detached("testinv".to_string()))
			.unwrap()
			.clone();
		let list = inv.get_list("main").unwrap();
		assert_eq!(list.get_size(), 8);
		assert_eq!(list.get_item(0).unwrap().name, "invtest:stone");
		assert_eq!(list.get_item(0).unwrap().count, 99);
		assert_eq!(list.get_item(1).unwrap().wear, 7);
	}

	#[test]
	fn test_location_table_roundtrip_and_equality() {
		let (base, inventories) = test_base();
		crate::builtin_boot::boot_builtin(
			&base,
			"/root/oc/luanti-master/builtin",
			crate::builtin_boot::BuiltinMode::Game,
		)
		.unwrap();
		base.lua()
			.load(
				r#"core.register_builtin_generic("on_loc_test", function()
					local a = core.get_inventory({type="detached", name="loc"})
					local b = core.get_inventory({type="detached", name="loc"})
					local la = a:get_location()
					local lb = b:get_location()
					assert(la.type == "detached" and la.name == "loc")
					assert(la.type == lb.type and la.name == lb.name)
					assert(core.get_inventory({type="player", name="nobody"}) == nil)
					assert(core.get_inventory({type="mystery"}) == nil)
					return la.name
				end)"#,
			)
			.exec()
			.unwrap();
		inventories
			.borrow_mut()
			.create_detached_inventory("loc", "");
		let out = base
			.run_callbacks("on_loc_test", [Value::Nil])
			.unwrap()
			.unwrap();
		let expected = Value::String(base.lua().create_string("loc").unwrap());
		assert_eq!(out, expected);
	}

	#[test]
	fn test_set_lists_get_lists_and_set_list_delete() {
		let (base, inventories) = test_base();
		crate::builtin_boot::boot_builtin(
			&base,
			"/root/oc/luanti-master/builtin",
			crate::builtin_boot::BuiltinMode::Game,
		)
		.unwrap();
		base.set_origin_direct("invtest");
		base.lua()
			.load("core.register_craftitem(\"invtest:a\", {})")
			.exec()
			.unwrap();
		base.lua()
			.load(
				r#"core.register_builtin_generic("on_lists_test", function()
					local inv = core.get_inventory({type="detached", name="lists"})
					inv:set_lists({src={"invtest:a 3"}, dst={"", ""}})
					local lists = inv:get_lists()
					assert(lists.src[1]:get_count() == 3)
					assert(#lists.dst == 2)
					assert(inv:get_size("src") == 1 and inv:get_size("dst") == 2)
					-- set_list with nil deletes the list
					inv:set_list("dst", nil)
					assert(inv:get_size("dst") == 0)
					assert(inv:get_lists().dst == nil)
					return inv:get_size("src")
				end)"#,
			)
			.exec()
			.unwrap();
		inventories
			.borrow_mut()
			.create_detached_inventory("lists", "");
		let out = base
			.run_callbacks("on_lists_test", [Value::Nil])
			.unwrap()
			.unwrap();
		assert_eq!(out, Value::Integer(1));
	}

	#[test]
	fn test_move_item_semantics_incl_tool_wear() {
		let (base, inventories) = test_base();
		crate::builtin_boot::boot_builtin(
			&base,
			"/root/oc/luanti-master/builtin",
			crate::builtin_boot::BuiltinMode::Game,
		)
		.unwrap();
		base.set_origin_direct("invtest");
		base.lua()
			.load("core.register_tool(\"invtest:pick\", {tool_capabilities={full_punch_interval=1.0, max_drop_level=1, damage_groups={}, groupcaps={cracky={times={[1]=1.0}, maxlevel=2, uses=2}}}})")
			.exec()
			.unwrap();
		// Builtin-level callback registers the tool with wear in the real
		// inventory and reports state through a callback; the actual move
		// runs through the real InventoryList::move_item (upstream moveItem).
		let lua = base.lua();
		lua.load(
			r#"core.register_builtin_generic("on_move_test", function(inv)
				inv:set_size("src", 2)
				inv:set_size("dst", 2)
				inv:set_stack("src", 1, {name="invtest:pick", wear=100})
				inv:set_stack("src", 2, "invtest:stick 10")
				return inv:get_stack("src", 1):get_wear()
			end)"#,
		)
		.exec()
		.unwrap();
		inventories
			.borrow_mut()
			.create_detached_inventory("move", "");
		let inv_ref = InventoryLocation::Detached("move".to_string());
		let invs: InventoryMgrsHandle = base.inventories();
		let out = base
			.run_callbacks("on_move_test", [Value::UserData(
				crate::cpp_api::l_inventory::create(
					lua,
					inv_ref.clone(),
					&invs,
					&base.content_registries(),
				)
				.unwrap(),
			)])
			.unwrap()
			.unwrap();
		assert_eq!(out, Value::Integer(100));

		// Now drive the real moveItem semantics on those real lists. The
		// idef borrow guard stays alive for the whole block, so no unsafe
		// lifetime tricks are needed.
		let registries = base.content_registries();
		let idef_guard = registries.borrow();
		let idef = idef_guard.item_def().expect("real idef");
		let mut inv2 = inventories.borrow_mut();
		let invm = inv2.inventory_mut(&inv_ref).unwrap();
		let mut src = invm.get_list("src").unwrap().clone();
		let mut dst = invm.get_list("dst").unwrap().clone();
		// A tool never stacks: moving it into the empty slot succeeds and
		// keeps the wear (no swap needed).
		let mut did_swap = false;
		// 1. Move the tool into an empty slot: succeeds, wear preserved.
		let moved = src.move_item(0, Some(&mut dst), 1, 0, true, Some(&mut did_swap), idef);
		assert_eq!(moved.name, "invtest:pick");
		assert!(!did_swap);
		assert!(src.get_item(0).unwrap().is_empty());
		assert_eq!(dst.get_item(1).unwrap().name, "invtest:pick");
		assert_eq!(dst.get_item(1).unwrap().wear, 100);
		// 2. Move the whole stack of sticks into the other empty slot.
		let sticks = src.move_item(1, Some(&mut dst), 0, 0, false, None, idef);
		assert_eq!(sticks.count, 10);
		assert_eq!(dst.get_item(0).unwrap().count, 10);
		// 3. Swap case: a foreign item into the pick's slot swaps both and
		// the wear travels with the tool.
		let foreign = ItemStack::new("invtest:stone", 1, 0, idef);
		src.change_item(0, &foreign);
		let mut did_swap = false;
		let swapped = src.move_item(0, Some(&mut dst), 1, 0, true, Some(&mut did_swap), idef);
		assert_eq!(swapped.name, "invtest:stone");
		assert!(did_swap);
		assert_eq!(src.get_item(0).unwrap().name, "invtest:pick");
		assert_eq!(src.get_item(0).unwrap().wear, 100);
		assert_eq!(dst.get_item(1).unwrap().name, "invtest:stone");
		assert_eq!(dst.get_item(0).unwrap().count, 10);
	}

	#[test]
	fn test_read_inventory_list_error_message() {
		let (base, _inventories) = test_base();
		let lua = base.lua();
		// addList rejects names containing a space.
		let mut inv = Inventory::new();
		let val: Value = lua
			.load("return {\"invtest:a\"}")
			.eval()
			.unwrap();
		let registries = base.content_registries();
		let err = read_inventory_list(lua, &val, &mut inv, "has space", -1, &registries)
			.unwrap_err();
		assert_eq!(
			err.message,
			"inventory list: cannot create list named 'has space'"
		);
		// Invalid (non-1-based) indices are rejected with the upstream error.
		let bad: Value = lua
			.load("return {[0]=\"invtest:a\"}")
			.eval()
			.unwrap();
		let err2 = read_inventory_list(lua, &bad, &mut inv, "ok", -1, &registries)
			.unwrap_err();
		assert_eq!(err2.message, "Invalid inventory list index");
	}

	#[test]
	fn test_remove_detached_inventory() {
		let (base, inventories) = test_base();
		assert!(inventories
			.borrow_mut()
			.create_detached_inventory("gone", ""));
		let lua = base.lua();
		// Surface installed only on a real ScriptApiBase core.
		let core: Table = lua.globals().get("core").unwrap();
		let invs: InventoryMgrsHandle = base.inventories();
		super::install(lua, &core, &base.content_registries(), &invs).unwrap();
		let removed: bool = lua
			.load("return core.remove_detached_inventory_raw('gone')")
			.eval()
			.unwrap();
		assert!(removed);
		let nil: Value = lua
			.load("return core.get_inventory({type=\"detached\", name=\"gone\"})")
			.eval()
			.unwrap();
		assert_eq!(nil, Value::Nil);
	}
}
