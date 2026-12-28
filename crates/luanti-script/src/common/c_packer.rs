// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2026 luanti-rs contributors

//! Mirrors `src/script/common/c_packer.cpp`: `PackedValue`, `script_pack`
//! and `script_unpack` — moving values out of (and into) a Lua state.
//!
//! The Rust representation is a value tree (`PackedValue`) carrying nil,
//! booleans, numbers, strings, byte-dumped functions and tables (with
//! arbitrarily keyed entries). This is the in-memory equivalent of the
//! upstream instruction stream without the async-thread specifics, which are
//! out of scope for this crate (see `omissions` in the crate docs):
//!
//! * functions are packed with `string.dump` exactly like upstream
//!   `dump_function_to_string` and restored with `load`;
//! * userdata is rejected with the upstream message
//!   `"Cannot serialize unsupported userdata"` (upstream only serializes
//!   userdata that registered a packer callback — none exist in this crate);
//! * any other unsupported type is rejected with
//!   `"Cannot serialize type {name}"` (upstream `pack_inner` default branch);
//! * cyclic tables are rejected (`"Cannot serialize cyclic table"`), because
//!   the tree representation has no reference instructions — upstream
//!   resolves cycles via `INSTR_PUSHREF`, which is not representable here.

use crate::{ScriptError, ScriptResult};
use mlua::{Lua, Value};

/// Name of the mlua registry table holding per-table identity ids for cycle
/// detection. Initialized by `ensure_identity_table`.
const PACK_IDS_KEY: &str = "luanti_script.pack_ids";

/// A packed Lua value. Tables own their entries recursively; functions hold
/// the bytes produced by `string.dump`.
#[derive(Debug, Clone, PartialEq)]
pub enum PackedValue {
	Nil,
	Bool(bool),
	Number(f64),
	Integer(i64),
	String(Vec<u8>),
	Function(Vec<u8>),
	Table(Vec<(PackedValue, PackedValue)>),
}

impl PackedValue {
    /// Pack a value taken from the given Lua state
    /// (upstream `script_pack(L, idx)`).
	pub fn pack(lua: &Lua, value: Value) -> ScriptResult<Self> {
		ensure_identity_table(lua)?;
		let mut path: Vec<i64> = Vec::new();
		let out = pack_inner(lua, value, &mut path);
		clear_identity_table(lua)?;
		out
	}

    /// Unpack into a fresh `mlua::Value` (upstream `script_unpack(L, pv)`).
	pub fn unpack(&self, lua: &Lua) -> ScriptResult<Value> {
		unpack_inner(lua, self)
	}
}

fn pack_inner(lua: &Lua, value: Value, path: &mut Vec<i64>) -> ScriptResult<PackedValue> {
	match value {
		Value::Table(t) => {
			let id = table_identity(lua, &t)?;
			if path.contains(&id) {
				return Err(ScriptError::new("Cannot serialize cyclic table"));
			}
			path.push(id);
			let mut entries = Vec::new();
			for pair in t.clone().pairs::<Value, Value>() {
				let (k, v) = pair.map_err(mlua_error)?;
				let pk = pack_inner(lua, k, path)?;
				let pv = pack_inner(lua, v, path)?;
				entries.push((pk, pv));
			}
			path.pop();
			Ok(PackedValue::Table(entries))
		}
		other => pack_scalar_or_leaf(lua, other),
	}
}

fn pack_scalar_or_leaf(_lua: &Lua, value: Value) -> ScriptResult<PackedValue> {
	match value {
		Value::Nil => Ok(PackedValue::Nil),
		Value::Boolean(b) => Ok(PackedValue::Bool(b)),
		Value::Integer(i) => Ok(PackedValue::Integer(i)),
		Value::Number(n) => Ok(PackedValue::Number(n)),
		Value::String(s) => Ok(PackedValue::String(s.as_bytes().to_vec())),
		Value::Function(f) => Ok(PackedValue::Function(f.dump(false))),
		Value::UserData(_) | Value::LightUserData(_) => {
			Err(ScriptError::new("Cannot serialize unsupported userdata"))
		}
		other => Err(ScriptError::new(format!(
			"Cannot serialize type {}",
			crate::common::helper::lua_type_name(&other)
		))),
	}
}

/// Unique identity for a Lua table, used for cycle detection (the Rust-side
/// equivalent of upstream's `lua_topointer`-keyed `seen` map).
fn table_identity(lua: &Lua, t: &mlua::Table) -> ScriptResult<i64> {
	let ids: mlua::Table = lua.named_registry_value(PACK_IDS_KEY)?;
	let key = Value::Table(t.clone());
	let existing: Option<i64> = ids.raw_get(key.clone())?;
	if let Some(id) = existing {
		return Ok(id);
	}
	let next: i64 = ids.raw_get("next")?;
	ids.raw_set(key, next)?;
	ids.raw_set("next", next + 1)?;
	Ok(next)
}

fn ensure_identity_table(lua: &Lua) -> ScriptResult<()> {
	if lua.named_registry_value::<mlua::Table>(PACK_IDS_KEY).is_ok() {
		clear_identity_table(lua)?;
		return Ok(());
	}
	let ids = lua.create_table()?;
	ids.raw_set("next", 1)?;
	lua.set_named_registry_value(PACK_IDS_KEY, ids)?;
	Ok(())
}

/// Reset the identity bookkeeping table.
pub fn clear_identity_table(lua: &Lua) -> ScriptResult<()> {
	let ids: mlua::Table = lua.named_registry_value(PACK_IDS_KEY)?;
	ids.clear()?;
	ids.raw_set("next", 1)?;
	Ok(())
}

fn unpack_inner(lua: &Lua, pv: &PackedValue) -> ScriptResult<Value> {
	Ok(match pv {
		PackedValue::Nil => Value::Nil,
		PackedValue::Bool(b) => Value::Boolean(*b),
		PackedValue::Integer(i) => Value::Integer(*i),
		PackedValue::Number(n) => Value::Number(*n),
		PackedValue::String(bytes) => Value::String(lua.create_string(bytes)?),
		PackedValue::Function(dumped) => {
			let func = lua
				.load(dumped.clone())
				.set_name("=(load)")
				.into_function()?;
			Value::Function(func)
		}
		PackedValue::Table(entries) => {
			let table = lua.create_table()?;
			for (k, v) in entries {
				let kv = unpack_inner(lua, k)?;
				let vv = unpack_inner(lua, v)?;
				table.set(kv, vv)?;
			}
			Value::Table(table)
		}
	})
}

fn mlua_error(e: mlua::Error) -> ScriptError {
	ScriptError::from(e)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
	use super::*;

	fn roundtrip(lua: &Lua, v: Value) -> Value {
		let packed = PackedValue::pack(lua, v).unwrap();
		packed.unpack(lua).unwrap()
	}

	#[test]
	fn test_pack_unpack_scalars() {
		let lua = Lua::new();
		assert_eq!(roundtrip(&lua, Value::Nil), Value::Nil);
		assert_eq!(roundtrip(&lua, Value::Boolean(true)), Value::Boolean(true));
		assert_eq!(roundtrip(&lua, Value::Integer(42)), Value::Integer(42));
		assert_eq!(roundtrip(&lua, Value::Number(1.5)), Value::Number(1.5));
		let s = roundtrip(&lua, Value::String(lua.create_string("hi").unwrap()));
		match s {
			Value::String(s) => assert_eq!(s.to_str().unwrap(), "hi"),
			_ => panic!("expected string"),
		}
	}

	#[test]
	fn test_pack_unpack_table() {
		let lua = Lua::new();
		let t = lua.create_table().unwrap();
		t.set("a", 1).unwrap();
		t.set(2, "two").unwrap();
		let out = roundtrip(&lua, Value::Table(t));
		let Value::Table(out) = out else { panic!("expected table") };
		assert_eq!(out.get::<i64>("a").unwrap(), 1);
		assert_eq!(out.get::<String>(2).unwrap(), "two");
	}

	#[test]
	fn test_pack_unpack_function() {
		let lua = Lua::new();
		let f = lua.load("return 6 * 7").into_function().unwrap();
		let out = roundtrip(&lua, Value::Function(f));
		let Value::Function(f) = out else { panic!("expected function") };
		let result: i64 = f.call(()).unwrap();
		assert_eq!(result, 42);
	}

	#[test]
	fn test_userdata_rejected_with_upstream_message() {
		let lua = Lua::new();
		let ud = lua.create_any_userdata(1u32).unwrap();
		let err = PackedValue::pack(&lua, Value::UserData(ud)).unwrap_err();
		assert_eq!(err.message, "Cannot serialize unsupported userdata");
	}

	#[test]
	fn test_unsupported_type_message() {
		let lua = Lua::new();
		let th = lua.create_thread(lua.load("return").into_function().unwrap()).unwrap();
		let err = PackedValue::pack(&lua, Value::Thread(th)).unwrap_err();
		assert_eq!(err.message, "Cannot serialize type thread");
	}

	#[test]
	fn test_cycle_rejected() {
		let lua = Lua::new();
		let t = lua.create_table().unwrap();
		t.set("self", t.clone()).unwrap();
		let err = PackedValue::pack(&lua, Value::Table(t)).unwrap_err();
		assert_eq!(err.message, "Cannot serialize cyclic table");
	}

	#[test]
	fn test_shared_subtable_is_not_a_cycle() {
		let lua = Lua::new();
		let inner = lua.create_table().unwrap();
		inner.set("x", 1).unwrap();
		let outer = lua.create_table().unwrap();
		outer.set("a", inner.clone()).unwrap();
		outer.set("b", inner).unwrap();
		let packed = PackedValue::pack(&lua, Value::Table(outer)).unwrap();
		let Value::Table(out) = packed.unpack(&lua).unwrap() else {
			panic!("expected table");
		};
		let a: Value = out.get("a").unwrap();
		let Value::Table(a) = a else { panic!("expected table") };
		assert_eq!(a.get::<i64>("x").unwrap(), 1);
	}
}
