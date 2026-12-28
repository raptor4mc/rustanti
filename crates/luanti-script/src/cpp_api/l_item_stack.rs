// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2026 luanti-rs contributors
//
// Mirrors `src/script/lua_api/l_item.cpp` (LuaItemStack + ItemStackMetaRef):
// the `ItemStack` global constructor and the full ItemStackRef metatable
// surface (`is_empty`, `get_name`, `set_name`, `get_count`, `set_count`,
// `get_wear`, `set_wear`, `get_meta`, `get_metadata`, `set_metadata`,
// `get_description`, `get_short_description`, `clear`, `replace`,
// `to_string`, `to_table`, `get_stack_max`, `get_free_space`, `is_known`,
// `get_definition`, `get_tool_capabilities`, `add_wear`,
// `add_wear_by_uses`, `add_item`, `item_fits`, `take_item`, `peek_item`,
// `equals`), backed by the real `luanti-map` ItemStack through the
// [`ContentRegistries`] trait hooks.

use std::cell::{Ref, RefCell};
use std::rc::Rc;

use luanti_map::inventory::ItemStack;
use luanti_map::itemdef::ItemDefManager;
use mlua::{AnyUserData, Lua, MultiValue, Table, UserData, UserDataMethods, Value};

use crate::cpp_api::l_item::{ContentRegistries, ContentRegistriesHandle};
use crate::ScriptResult;

/// Borrow the real item definition manager for the duration of one call.
/// Mirrors `getGameDef(L)->idef()`.
fn borrow_idef<'a>(
	registries: &'a ContentRegistriesHandle,
) -> mlua::Result<Ref<'a, ItemDefManager>> {
	Ref::filter_map(registries.borrow(), ContentRegistries::item_def).map_err(|_| {
		mlua::Error::external(crate::ScriptError::new(
			"ItemStack APIs require the ServerRegistries implementation",
		))
	})
}

/// Upstream `read_item` (c_content.cpp): converts a Lua value into a real
/// `ItemStack`. Accepts a LuaItemStack userdata, an itemstring, a table
/// (`{name=, count=, wear=, metadata=, meta={}}`) or nil; anything else
/// raises the upstream error message.
pub fn read_item(
	_lua: &Lua,
	value: &Value,
	idef: &ItemDefManager,
) -> ScriptResult<ItemStack> {
	match value {
		Value::Nil => Ok(ItemStack::default()),
		Value::String(s) => {
			let mut item = ItemStack::default();
			let itemstring: String = s.to_str().map_err(mlua::Error::external)?.to_string();
			if item.de_serialize_str(&itemstring, Some(idef)).is_err() {
				// Upstream logs "unable to create item from itemstring" and
				// returns an empty stack.
				return Ok(ItemStack::default());
			}
			Ok(item)
		}
		Value::Table(t) => {
			let name: String = t
				.get::<Option<String>>("name")?
				.unwrap_or_default();
			let count: i64 = t.get::<Option<i64>>("count")?.unwrap_or(1);
			let wear: i64 = t.get::<Option<i64>>("wear")?.unwrap_or(0);
			let mut item = ItemStack::new(&name, count as u16, wear as u16, idef);

			// BACKWARDS COMPATIBILITY: `metadata` is the value of the "" key.
			let legacy: Option<String> = t.get("metadata")?;
			if let Some(value) = legacy {
				item.metadata.set_string("", &value);
			}
			if let Some(meta) = t.get::<Option<Table>>("meta")? {
				for pair in meta.pairs::<Value, Value>() {
					let (k, v) = pair?;
					let key = lua_string_value(&k)?;
					let val = lua_string_value(&v)?;
					item.metadata.set_string(&key, &val);
				}
			}
			Ok(item)
		}
		Value::UserData(ud) if ud.is::<LuaItemStack>() => {
			let borrowed = ud.borrow::<LuaItemStack>()?;
			let item = borrowed.stack.borrow().clone();
			Ok(item)
		}
		_ => Err(crate::ScriptError::new(
			"Expecting itemstack, itemstring, table or nil",
		)),
	}
}

/// Accept only string-typed Lua values (used for metadata keys/values).
fn lua_string_value(value: &Value) -> ScriptResult<String> {
	match value {
		Value::String(s) => Ok(s
			.to_str()
			.map_err(mlua::Error::external)
			.map(|bs| bs.to_string())?),
		Value::Nil => Ok(String::new()),
		_ => Err(crate::ScriptError::new("expected string in meta table")),
	}
}

/// Upstream `push_tool_capabilities` (c_content.cpp).
pub fn push_tool_capabilities(
	lua: &Lua,
	caps: &luanti_map::tool::ToolCapabilities,
) -> mlua::Result<Table> {
	let t = lua.create_table()?;
	t.set("full_punch_interval", caps.full_punch_interval as f64)?;
	t.set("max_drop_level", caps.max_drop_level)?;
	t.set("punch_attack_uses", caps.punch_attack_uses)?;
	let groupcaps = lua.create_table()?;
	for (name, gc) in &caps.groupcaps {
		let gct = lua.create_table()?;
		let times = lua.create_table()?;
		for (rating, time) in &gc.times {
			times.set(*rating, *time as f64)?;
		}
		gct.set("times", times)?;
		gct.set("maxlevel", gc.maxlevel)?;
		gct.set("uses", gc.uses)?;
		groupcaps.set(name.clone(), gct)?;
	}
	t.set("groupcaps", groupcaps)?;
	let damage = lua.create_table()?;
	for (name, dmg) in &caps.damage_groups {
		damage.set(name.clone(), *dmg)?;
	}
	t.set("damage_groups", damage)?;
	Ok(t)
}

/// LuaItemStack: a shared handle onto one real `ItemStack`.
#[derive(Clone)]
pub struct LuaItemStack {
	stack: Rc<RefCell<ItemStack>>,
	registries: ContentRegistriesHandle,
}

impl LuaItemStack {
    /// `LuaItemStack::create` (C side only).
	pub fn create(
		lua: &Lua,
		stack: ItemStack,
		registries: &ContentRegistriesHandle,
	) -> mlua::Result<AnyUserData> {
		lua.create_userdata(LuaItemStack {
			stack: Rc::new(RefCell::new(stack)),
			registries: registries.clone(),
		})
	}
}

impl UserData for LuaItemStack {
	fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
		// is_empty(self) -> true/false
		methods.add_method("is_empty", |_, this, ()| {
			Ok(this.stack.borrow().is_empty())
		});

		// get_name(self) -> string
		methods.add_method("get_name", |_, this, ()| {
			Ok(this.stack.borrow().name.clone())
		});

		// set_name(self, name) -> bool
		methods.add_method("set_name", |_, this, name: String| {
			let mut item = this.stack.borrow_mut();
			let mut status = true;
			item.name = name;
			if item.name.is_empty() || item.is_empty() {
				item.clear();
				status = false;
			}
			Ok(status)
		});

		// get_count(self) -> number
		methods.add_method("get_count", |_, this, ()| {
			Ok(this.stack.borrow().count as i64)
		});

		// set_count(self, number) -> bool
		methods.add_method("set_count", |_, this, count: i64| {
			let mut item = this.stack.borrow_mut();
			let status = if count > 0 && count <= 65535 {
				item.count = count as u16;
				true
			} else {
				item.clear();
				false
			};
			Ok(status)
		});

		// get_wear(self) -> number
		methods.add_method("get_wear", |_, this, ()| {
			Ok(this.stack.borrow().wear as i64)
		});

		// set_wear(self, number) -> bool
		methods.add_method("set_wear", |_, this, wear: i64| {
			let mut item = this.stack.borrow_mut();
			let status = if wear <= 65535 {
				item.wear = wear as u16;
				true
			} else {
				item.clear();
				false
			};
			Ok(status)
		});

		// get_meta(self) -> ItemStackMetaRef
		methods.add_method("get_meta", |lua, this, ()| {
			let ud = lua.create_userdata(ItemStackMetaRef {
				stack: this.stack.clone(),
			})?;
			Ok(ud)
		});

		// DEPRECATED: get_metadata(self) -> string
		methods.add_method("get_metadata", |_, this, ()| {
			Ok(this.stack.borrow().metadata.get_string(""))
		});

		// DEPRECATED: set_metadata(self, string) -> true
		methods.add_method("set_metadata", |_, this, value: String| {
			this.stack.borrow_mut().metadata.set_string("", &value);
			Ok(true)
		});

		// get_description(self) -> string
		methods.add_method("get_description", |_, this, ()| {
			let registries = this.registries.borrow();
			let Some(idef) = registries.item_def() else {
				return Err(mlua::Error::external(crate::ScriptError::new(
					"ItemStack APIs require the ServerRegistries implementation",
				)));
			};
			Ok(this.stack.borrow().get_description(idef))
		});

		// get_short_description(self) -> string
		methods.add_method("get_short_description", |_, this, ()| {
			let registries = this.registries.borrow();
			let Some(idef) = registries.item_def() else {
				return Err(mlua::Error::external(crate::ScriptError::new(
					"ItemStack APIs require the ServerRegistries implementation",
				)));
			};
			Ok(this.stack.borrow().get_short_description(idef))
		});

		// clear(self)
		methods.add_method("clear", |_, this, ()| {
			this.stack.borrow_mut().clear();
			Ok(())
		});

		// replace(self, itemstack or itemstring or table or nil) -> true
		methods.add_method("replace", |lua, this, value: Value| {
			let registries = this.registries.borrow();
			let Some(idef) = registries.item_def() else {
				return Err(mlua::Error::external(crate::ScriptError::new(
					"ItemStack APIs require the ServerRegistries implementation",
				)));
			};
			let newitem = read_item(lua, &value, idef).map_err(mlua::Error::external)?;
            *this.stack.borrow_mut() = newitem;
			Ok(true)
		});

		// to_string(self) -> string
		methods.add_method("to_string", |_, this, ()| {
			Ok(this.stack.borrow().get_item_string(false))
		});

		// to_table(self) -> table or nil
		methods.add_method("to_table", |lua, this, ()| {
			let item = this.stack.borrow();
			if item.is_empty() {
				return Ok(Value::Nil);
			}
			let t = lua.create_table()?;
			t.set("name", item.name.clone())?;
			t.set("count", item.count as i64)?;
			t.set("wear", item.wear as i64)?;
			t.set("metadata", item.metadata.get_string(""))?;
			let meta = lua.create_table()?;
			for (key, value) in item.metadata.get_strings() {
				if key.is_empty() {
					continue;
				}
				meta.set(key, value)?;
			}
			t.set("meta", meta)?;
			Ok(Value::Table(t))
		});

		// get_stack_max(self) -> number
		methods.add_method("get_stack_max", |_, this, ()| {
			let registries = this.registries.borrow();
			let Some(idef) = registries.item_def() else {
				return Err(mlua::Error::external(crate::ScriptError::new(
					"ItemStack APIs require the ServerRegistries implementation",
				)));
			};
			Ok(this.stack.borrow().get_stack_max(idef) as i64)
		});

		// get_free_space(self) -> number
		methods.add_method("get_free_space", |_, this, ()| {
			let registries = this.registries.borrow();
			let Some(idef) = registries.item_def() else {
				return Err(mlua::Error::external(crate::ScriptError::new(
					"ItemStack APIs require the ServerRegistries implementation",
				)));
			};
			Ok(this.stack.borrow().free_space(idef) as i64)
		});

		// is_known(self) -> true/false
		methods.add_method("is_known", |_, this, ()| {
			let registries = this.registries.borrow();
			let Some(idef) = registries.item_def() else {
				return Err(mlua::Error::external(crate::ScriptError::new(
					"ItemStack APIs require the ServerRegistries implementation",
				)));
			};
			Ok(this.stack.borrow().is_known(idef))
		});

		// get_definition(self) -> table (or the "unknown" fallback)
		methods.add_method("get_definition", |lua, this, ()| {
			let core: Table = lua.globals().get("core")?;
			let registered: Table = core.get("registered_items")?;
			let name = this.stack.borrow().name.clone();
			let found: Value = registered.get(name)?;
			if found == Value::Nil {
				let fallback: Value = registered.get("unknown")?;
				Ok(fallback)
			} else {
				Ok(found)
			}
		});

		// get_tool_capabilities(self) -> table
		methods.add_method("get_tool_capabilities", |lua, this, ()| {
			let registries = this.registries.borrow();
			let Some(idef) = registries.item_def() else {
				return Err(mlua::Error::external(crate::ScriptError::new(
					"ItemStack APIs require the ServerRegistries implementation",
				)));
			};
			let caps = this.stack.borrow().get_tool_capabilities(idef, None);
			push_tool_capabilities(lua, &caps)
		});

		// add_wear(self, amount) -> true/false
		methods.add_method("add_wear", |_, this, amount: i64| {
			let registries = this.registries.borrow();
			let Some(idef) = registries.item_def() else {
				return Err(mlua::Error::external(crate::ScriptError::new(
					"ItemStack APIs require the ServerRegistries implementation",
				)));
			};
			Ok(this.stack.borrow_mut().add_wear(amount as i32, idef))
		});

		// add_wear_by_uses(self, max_uses) -> true/false
		methods.add_method("add_wear_by_uses", |_, this, max_uses: i64| {
			let registries = this.registries.borrow();
			let Some(idef) = registries.item_def() else {
				return Err(mlua::Error::external(crate::ScriptError::new(
					"ItemStack APIs require the ServerRegistries implementation",
				)));
			};
			let mut item = this.stack.borrow_mut();
			let add_wear =
				luanti_map::tool::calculate_result_wear(max_uses as u32, item.wear);
			Ok(item.add_wear(add_wear as i32, idef))
		});

		// add_item(self, itemstack or itemstring or table or nil) -> itemstack
		methods.add_method("add_item", |lua, this, value: Value| {
			let registries = this.registries.borrow();
			let Some(idef) = registries.item_def() else {
				return Err(mlua::Error::external(crate::ScriptError::new(
					"ItemStack APIs require the ServerRegistries implementation",
				)));
			};
			let newitem = read_item(lua, &value, idef).map_err(mlua::Error::external)?;
			let leftover = this.stack.borrow_mut().add_item(newitem, idef);
			LuaItemStack::create(lua, leftover, &this.registries)
		});

		// item_fits(self, ...) -> bool, itemstack
		methods.add_method("item_fits", |lua, this, value: Value| {
			let registries = this.registries.borrow();
			let Some(idef) = registries.item_def() else {
				return Err(mlua::Error::external(crate::ScriptError::new(
					"ItemStack APIs require the ServerRegistries implementation",
				)));
			};
			let newitem = read_item(lua, &value, idef).map_err(mlua::Error::external)?;
			let mut restitem = ItemStack::default();
			let fits =
				this.stack
					.borrow()
					.item_fits(newitem.clone(), Some(&mut restitem), idef);
			Ok((
				fits,
				LuaItemStack::create(lua, restitem, &this.registries)?,
			))
		});

		// take_item(self, takecount=1) -> itemstack
		methods.add_method("take_item", |lua, this, takecount: Option<u32>| {
			let taken = this
				.stack
				.borrow_mut()
				.take_item(takecount.unwrap_or(1));
			LuaItemStack::create(lua, taken, &this.registries)
		});

		// peek_item(self, peekcount=1) -> itemstack
		methods.add_method("peek_item", |lua, this, peekcount: Option<u32>| {
			let peek = this
				.stack
				.borrow()
				.peek_item(peekcount.unwrap_or(1));
			LuaItemStack::create(lua, peek, &this.registries)
		});

		// equals(self, other) -> bool
		methods.add_method("equals", |_, this, other: Value| {
			if let Value::UserData(ud) = other {
				if ud.is::<LuaItemStack>() {
					let other_ref = ud.borrow::<LuaItemStack>()?;
					let a = this.stack.borrow();
					let b = other_ref.stack.borrow();
					return Ok(*a == *b);
				}
			}
			Ok(false)
		});

		methods.add_meta_method(
			"__tostring",
			|_, this, ()| -> mlua::Result<String> {
				Ok(format!(
					"ItemStack(\"{}\")",
					this.stack.borrow().get_item_string(false)
				))
			},
		);
	}
}

/// ItemStackMetaRef (`l_metadata.cpp`): metadata view onto a shared stack.
pub struct ItemStackMetaRef {
	stack: Rc<RefCell<ItemStack>>,
}

impl UserData for ItemStackMetaRef {
	fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
		methods.add_method("get_string", |_, this, name: String| {
			Ok(this.stack.borrow().metadata.get_string(&name))
		});

		methods.add_method("get_strings", |lua, this, ()| {
			let strings = this.stack.borrow().metadata.get_strings();
			let t = lua.create_table()?;
			for (k, v) in strings {
				t.set(k, v)?;
			}
			Ok(t)
		});

		methods.add_method("set_string", |_, this, (name, value): (String, String)| {
			this.stack.borrow_mut().metadata.set_string(&name, &value);
			Ok(())
		});

		methods.add_method("set_strings", |_, this, table: Table| {
			let mut item = this.stack.borrow_mut();
			for pair in table.pairs::<String, String>() {
				let (k, v) = pair?;
				item.metadata.set_string(&k, &v);
			}
			Ok(())
		});

		// DEPRECATED upstream: get_metadata / set_metadata (the "" key).
		methods.add_method("get_metadata", |_, this, ()| {
			Ok(this.stack.borrow().metadata.get_string(""))
		});

		methods.add_method("set_metadata", |_, this, value: String| {
			this.stack.borrow_mut().metadata.set_string("", &value);
			Ok(true)
		});

		methods.add_method("contains", |_, this, name: String| {
			Ok(this.stack.borrow().metadata.contains(&name))
		});

		methods.add_method("to_table", |lua, this, ()| {
			let t = lua.create_table()?;
			for (k, v) in this.stack.borrow().metadata.get_strings() {
				t.set(k, v)?;
			}
			Ok(t)
		});

		methods.add_method("from_table", |_, this, table: Table| {
			let mut item = this.stack.borrow_mut();
			let mut changed = false;
			for pair in table.pairs::<String, String>() {
				let (k, v) = pair?;
				if item.metadata.get_string(&k) != v {
					changed = true;
				}
				item.metadata.set_string(&k, &v);
			}
			Ok(changed)
		});

		methods.add_method("equals", |_, this, other: Value| {
			if let Value::UserData(ud) = other {
				if ud.is::<ItemStackMetaRef>() {
					let other_ref = ud.borrow::<ItemStackMetaRef>()?;
					let a = this.stack.borrow();
					let b = other_ref.stack.borrow();
					return Ok(a.metadata.get_strings() == b.metadata.get_strings());
				}
			}
			Ok(false)
		});
	}
}

/// Install the LuaItemStack surface: the global `ItemStack` constructor
/// (`LuaItemStack::create_object`; cannot be created from Lua elsewhere).
pub fn install(
	lua: &Lua,
	_core: &Table,
	registries: &ContentRegistriesHandle,
) -> ScriptResult<()> {
	let registries = registries.clone();
	let constructor = lua.create_function(move |lua, args: MultiValue| -> mlua::Result<AnyUserData> {
		let items: Vec<Value> = args.into_vec();
		let stack = match items.first() {
			None | Some(Value::Nil) => ItemStack::default(),
			Some(value) => {
				let idef = borrow_idef(&registries)?;
				read_item(lua, value, &idef).map_err(mlua::Error::external)?
			}
		};
		LuaItemStack::create(
			lua,
			stack,
			&registries,
		)
	})?;
	lua.globals().set("ItemStack", constructor)?;
	Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
	use super::*;
	use crate::cpp_api::l_item::ServerRegistries;
	use mlua::Lua;

	fn test_lua() -> (Lua, ContentRegistriesHandle) {
		let lua = unsafe { Lua::unsafe_new() };
		let registries: ContentRegistriesHandle =
			Rc::new(RefCell::new(ServerRegistries::default()));
		// `get_definition` reads core.registered_items
		let core = lua.create_table().unwrap();
		let registered = lua.create_table().unwrap();
		core.set("registered_items", registered).unwrap();
		lua.globals().set("core", core).unwrap();
		(lua, registries)
	}

	#[test]
	fn test_constructor_parses_itemstring_and_table() {
		let (lua, registries) = test_lua();
		let stack: LuaItemStack = {
			let idef = borrow_idef(&registries).unwrap();
			let item = read_item(
				&lua,
				&Value::String(lua.create_string("default:stone 7").unwrap()),
				&idef,
			)
			.unwrap();
			LuaItemStack {
				stack: Rc::new(RefCell::new(item)),
				registries: registries.clone(),
			}
		};
		assert_eq!(stack.stack.borrow().name, "default:stone");
		assert_eq!(stack.stack.borrow().count, 7);
		assert!(!stack.stack.borrow().is_empty());
	}

	#[test]
	fn test_read_item_error_message() {
		let (lua, registries) = test_lua();
		let idef = borrow_idef(&registries).unwrap();
		let err = read_item(&lua, &Value::Integer(5), &idef).unwrap_err();
		assert_eq!(err.message, "Expecting itemstack, itemstring, table or nil");
	}

	#[test]
	fn test_to_table_replace_roundtrip_with_meta() {
		let (lua, registries) = test_lua();
		let r: ContentRegistriesHandle = registries.clone();
		let stack = LuaItemStack::create(&lua, ItemStack::default(), &r).unwrap();
		lua.globals().set("st", stack).unwrap();
		lua.load(
			r#"st:replace({name="test:pick", wear=42, metadata="legacy",
				meta={ench="sharp"}})"#,
		)
		.exec()
		.unwrap();
		// Legacy "metadata" lands on the "" key and does not appear in meta.
		let wear: i64 = lua.load("st:get_wear()").eval().unwrap();
		assert_eq!(wear, 42);
		let meta: Table = lua.load("st:get_meta():get_strings()").eval().unwrap();
		assert_eq!(meta.get::<String>("ench").unwrap(), "sharp");
		assert_eq!(meta.get::<String>("").unwrap(), "legacy");
		let name: String = lua.load("st:get_name()").eval().unwrap();
		assert_eq!(name, "test:pick");
		// to_table skips the empty "" key inside `meta`.
		let t: Table = lua.load("st:to_table()").eval().unwrap();
		assert_eq!(t.get::<String>("name").unwrap(), "test:pick");
		assert_eq!(t.get::<i64>("count").unwrap(), 1);
		assert_eq!(t.get::<String>("metadata").unwrap(), "legacy");
		let meta_t: Table = t.get("meta").unwrap();
		assert_eq!(meta_t.get::<String>("ench").unwrap(), "sharp");
		assert!(meta_t.get::<Option<String>>("").unwrap().is_none());
	}

	#[test]
	fn test_setters_clear_on_invalid_values() {
		let (lua, registries) = test_lua();
		let stack = LuaItemStack::create(
			&lua,
			read_item(
				&lua,
				&Value::String(lua.create_string("test:x 5").unwrap()),
				&borrow_idef(&registries).unwrap(),
			)
			.unwrap(),
			&registries,
		)
		.unwrap();
		lua.globals().set("st", stack).unwrap();
		assert!(!lua.load("st:set_count(0)").eval::<bool>().unwrap());
		assert!(lua.load("st:is_empty()").eval::<bool>().unwrap());
		assert!(!lua
			.load("st:replace({name='test:y'}) st:set_wear(65536)")
			.eval::<bool>()
			.unwrap());
		assert!(lua.load("st:is_empty()").eval::<bool>().unwrap());
	}

	#[test]
	fn test_tool_capabilities_fall_back_to_hand() {
		let (lua, registries) = test_lua();
		let stack = LuaItemStack::create(
			&lua,
			read_item(
				&lua,
				&Value::String(lua.create_string("unknown:thing").unwrap()),
				&borrow_idef(&registries).unwrap(),
			)
			.unwrap(),
			&registries,
		)
		.unwrap();
		lua.globals().set("st", stack).unwrap();
		let caps: Table = lua.load("st:get_tool_capabilities()").eval().unwrap();
		assert_eq!(caps.get::<i64>("max_drop_level").unwrap(), 1);
		let groupcaps: Table = caps.get("groupcaps").unwrap();
		assert_eq!(groupcaps.len().unwrap(), 0);
	}

	#[test]
	fn test_add_wear_destroys_tool() {
		let (lua, registries) = test_lua();
		let r: ContentRegistriesHandle = registries.clone();
		let mut def = luanti_map::itemdef::ItemDefinition::new();
		def.name = "test:pick".to_string();
		def.type_ = luanti_map::itemdef::ItemType::Tool;
		let mut caps = luanti_map::tool::ToolCapabilities::default();
		let gc = luanti_map::tool::ToolGroupCap {
			times: vec![(1, 1.0)],
			maxlevel: 2,
			uses: 2,
		};
		caps.groupcaps.insert("cracky".to_string(), gc);
		def.tool_capabilities = Some(caps);
		registries.borrow_mut().register_item(&def);
		let stack = LuaItemStack::create(
			&lua,
			read_item(
				&lua,
				&Value::String(lua.create_string("test:pick").unwrap()),
				&borrow_idef(&registries).unwrap(),
			)
			.unwrap(),
			&r,
		)
		.unwrap();
		lua.globals().set("st", stack).unwrap();
		// uses=2 → each hit costs 32768 wear; second hit destroys the tool.
		assert!(lua.load("st:add_wear(32768)").eval::<bool>().unwrap());
		assert_eq!(lua.load("st:get_wear()").eval::<i64>().unwrap(), 32768);
		assert!(lua.load("st:add_wear(32768)").eval::<bool>().unwrap());
		assert!(lua.load("st:is_empty()").eval::<bool>().unwrap());
	}

	#[test]
	fn test_add_take_peek_and_equals() {
		let (lua, registries) = test_lua();
		let stack = LuaItemStack::create(
			&lua,
			read_item(
				&lua,
				&Value::String(lua.create_string("test:x 40").unwrap()),
				&borrow_idef(&registries).unwrap(),
			)
			.unwrap(),
			&registries,
		)
		.unwrap();
		lua.globals().set("st", stack).unwrap();
		let count: i64 = lua
			.load("st:add_item('test:x 30'):get_count() + st:get_count()")
			.eval()
			.unwrap();
		// stack max for non-node items is 99 in upstream default
		assert_eq!(count, 70);
		let taken: i64 = lua.load("st:take_item(10):get_count()").eval().unwrap();
		assert_eq!(taken, 10);
		let peek: i64 = lua.load("st:peek_item(5):get_count()").eval().unwrap();
		assert_eq!(peek, 5);
		assert!(lua.load("st:equals(st)").eval::<bool>().unwrap());
		assert!(!lua.load("st:equals('test:x')").eval::<bool>().unwrap());
	}
}
