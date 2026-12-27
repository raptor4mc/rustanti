// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2026 luanti-rs contributors

//! Mirrors `src/script/cpp_api/s_base.cpp` (`ScriptApiBase`): owns the Lua
//! state, tracks the last-run mod, provides script error handling with the
//! upstream message format, and injects the deterministic `SimClock`.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

use mlua::{Lua, MultiValue, Value};

use crate::common::c_internal::{format_script_error, script_error_from_lua, ScriptErrorKind};
use crate::sim_clock::SimClock;
use crate::ScriptResult;

/// A recorded log line (level, message).
#[derive(Debug, Clone, PartialEq)]
pub struct LogLine {
	pub level: String,
	pub message: String,
}

/// A recorded raw item registration (`core.register_item_raw`).
#[derive(Debug, Clone)]
pub struct RawItemRegistration {
	pub name: String,
	pub definition: Value,
}

/// Minimal settings store mirroring the engine's `Settings` surface used by
/// builtin (`settings:get`, `settings:get_bool(key, default)`), with
/// `minetest.conf` parsing (comment lines, `key = value`).
#[derive(Debug, Default, Clone)]
pub struct Settings {
	values: HashMap<String, String>,
}

impl Settings {
	/// Parse a `minetest.conf`-style string: `#` comment lines and
	/// `key = value` pairs; values keep surrounding whitespace stripped.
	pub fn parse(conf: &str) -> Self {
		let mut values = HashMap::new();
		for line in conf.lines() {
			let line = line.trim();
			if line.is_empty() || line.starts_with('#') {
				continue;
			}
			if let Some((key, value)) = line.split_once('=') {
				values.insert(key.trim().to_string(), value.trim().to_string());
			}
		}
		Self { values }
	}

	pub fn get(&self, key: &str) -> Option<&str> {
		self.values.get(key).map(String::as_str)
	}

	/// `settings:get_bool(key, default)`: stored `"true"`/`"false"` (and
	/// `1`/`0`, matching the engine's `Settings::getBool`), otherwise default.
	pub fn get_bool(&self, key: &str, default: bool) -> bool {
		match self.get(key) {
			Some("true") | Some("1") => true,
			Some("false") | Some("0") => false,
			_ => default,
		}
	}

	pub fn set(&mut self, key: &str, value: &str) {
		self.values.insert(key.to_string(), value.to_string());
	}
}

/// Registry of callbacks recorded by the generic `core.register_*` stubs
/// (event name, in registration order).
#[derive(Debug, Default)]
pub struct CallbackRegistry {
	callbacks: HashMap<String, Vec<mlua::Function>>,
}

impl CallbackRegistry {
	pub fn register(&mut self, event: &str, func: mlua::Function) {
		self.callbacks.entry(event.to_string()).or_default().push(func);
	}

	pub fn get(&self, event: &str) -> Option<&[mlua::Function]> {
		self.callbacks.get(event).map(Vec::as_slice)
	}

	pub fn event_names(&self) -> Vec<String> {
		let mut names: Vec<String> = self.callbacks.keys().cloned().collect();
		names.sort();
		names
	}
}

/// The Lua script engine base (upstream `ScriptApiBase`).
pub struct ScriptApiBase {
	lua: Lua,
	clock: Rc<RefCell<SimClock>>,
	last_run_mod: Rc<RefCell<String>>,
	builtin_path: PathBuf,
	world_path: PathBuf,
	mod_paths: Rc<RefCell<HashMap<String, PathBuf>>>,
	settings: Rc<RefCell<Settings>>,
	log: Rc<RefCell<Vec<LogLine>>>,
	registry: Rc<RefCell<CallbackRegistry>>,
	raw_items: Rc<RefCell<Vec<RawItemRegistration>>>,
	aliases: Rc<RefCell<HashMap<String, String>>>,
}

impl ScriptApiBase {
	/// Create the engine: fresh Lua state with the deterministic clock and
	/// the minimal `core.*` stub surface installed.
	pub fn new(builtin_path: impl Into<PathBuf>, world_path: impl Into<PathBuf>) -> ScriptResult<Self> {
		// SAFETY: we deliberately load the full standard library, including
		// `debug` and `package`, because upstream builtin scripts require
		// them (`strict.lua` uses `debug.getinfo`, `init.lua` uses `dofile`,
		// the mainmenu path uses `io.open`). The engine runs fully sandboxed
		// user scripts in later waves; for the builtin boot this is the
		// upstream-equivalent environment.
		let lua = unsafe { Lua::unsafe_new() };
		let clock = Rc::new(RefCell::new(SimClock::new()));
		let base = Self {
			lua,
			clock: clock.clone(),
			last_run_mod: Rc::new(RefCell::new("??".to_string())),
			builtin_path: builtin_path.into(),
			world_path: world_path.into(),
			mod_paths: Rc::new(RefCell::new(HashMap::new())),
			settings: Rc::new(RefCell::new(Settings::default())),
			log: Rc::new(RefCell::new(Vec::new())),
			registry: Rc::new(RefCell::new(CallbackRegistry::default())),
			raw_items: Rc::new(RefCell::new(Vec::new())),
			aliases: Rc::new(RefCell::new(HashMap::new())),
		};
		base.install_core_stubs()?;
		base.install_deterministic_os_time()?;
		Ok(base)
	}

	pub fn lua(&self) -> &Lua {
		&self.lua
	}

	pub fn clock(&self) -> Rc<RefCell<SimClock>> {
		self.clock.clone()
	}

	/// Upstream `ScriptApiBase::setOriginDirect`.
	pub fn set_origin_direct(&self, origin: &str) {
		*self.last_run_mod.borrow_mut() = if origin.is_empty() { "??".to_string() } else { origin.to_string() };
	}

	pub fn get_current_modname(&self) -> String {
		self.last_run_mod.borrow().clone()
	}

	/// Inject the mod environment: modname -> path.
	pub fn add_mod(&self, name: &str, path: impl Into<PathBuf>) {
		self.mod_paths.borrow_mut().insert(name.to_string(), path.into());
	}

	/// Replace the settings store (call before loading builtin).
	pub fn set_settings(&self, settings: Settings) {
		*self.settings.borrow_mut() = settings;
	}

	pub fn log_entries(&self) -> Vec<LogLine> {
		self.log.borrow().clone()
	}

	pub fn registry(&self) -> Rc<RefCell<CallbackRegistry>> {
		self.registry.clone()
	}

	pub fn raw_items(&self) -> Vec<RawItemRegistration> {
		self.raw_items.borrow().clone()
	}

	pub fn aliases(&self) -> HashMap<String, String> {
		self.aliases.borrow().clone()
	}

	/// Log one line (used by `core.log` and from Rust-side code).
	pub fn log(&self, level: &str, message: &str) {
		self.log.borrow_mut().push(LogLine {
			level: level.to_string(),
			message: message.to_string(),
		});
	}

	/// Install `os.time` derived from the simulation clock so that the boot
	/// sequence (`math.randomseed` in `builtin/init.lua`) is deterministic.
	fn install_deterministic_os_time(&self) -> ScriptResult<()> {
		let clock = self.clock.clone();
		let os: mlua::Table = self.lua.globals().get("os")?;
		let time_fn = self.lua.create_function(move |_, ()| {
			let t = clock.borrow().now_epoch_secs();
			Ok(t)
		})?;
		os.set("time", time_fn)?;
		Ok(())
	}

	/// Install the minimal `core.*` stub surface needed to boot upstream
	/// `builtin/init.lua` and the `game` chain without errors. Functions that
	/// the builtin Lua itself defines later simply get overridden.
	fn install_core_stubs(&self) -> ScriptResult<()> {
		let lua = &self.lua;
		let core = lua.create_table()?;

		// -- logging -----------------------------------------------------
		let log_sink = self.log.clone();
		let log_fn = lua.create_function(move |_, args: MultiValue| {
			let it = args.into_vec();
			let (level, message) = match it.len() {
				0 => ("none".to_string(), String::new()),
				1 => ("none".to_string(), value_to_log_string(&it[0])),
				_ => (value_to_log_string(&it[0]), value_to_log_string(&it[1])),
			};
			log_sink.borrow_mut().push(LogLine { level, message });
			Ok(())
		})?;
		core.set("log", log_fn)?;
		core.set(
			"print",
			// `core.print` exists only so builtin/init.lua can override the
			// global `print`; it discards its arguments.
			lua.create_function(|_, _args: MultiValue| Ok(()))?,
		)?;

		// -- time --------------------------------------------------------
		let clock = self.clock.clone();
		core.set(
			"get_us_time",
			lua.create_function(move |_, ()| Ok(clock.borrow().now_micros()))?,
		)?;

		// -- paths & mod environment ---------------------------------------
		let builtin_path = self.builtin_path.display().to_string();
		let builtin_for_path = if builtin_path.ends_with('/') {
			builtin_path.clone()
		} else {
			format!("{}/", builtin_path)
		};
		core.set(
			"get_builtin_path",
			lua.create_function(move |_, ()| {
				// Upstream BUILTIN_PATH ends with DIR_DELIM.
				Ok(builtin_for_path.clone())
			})?,
		)?;
		let last_mod_a = self.last_run_mod.clone();
		let last_mod_b = self.last_run_mod.clone();
		core.set(
			"get_current_modname",
			lua.create_function(move |_, ()| Ok(last_mod_a.borrow().clone()))?,
		)?;
		core.set(
			"get_last_run_mod",
			lua.create_function(move |_, ()| Ok(last_mod_b.borrow().clone()))?,
		)?;
		core.set(
			"set_last_run_mod",
			lua.create_function(|_, _mod: String| Ok(()))?,
		)?;
		let mod_paths = self.mod_paths.clone();
		core.set(
			"get_modpath",
			lua.create_function(move |_, name: String| {
				Ok(mod_paths.borrow().get(&name).map(|p| p.display().to_string()))
			})?,
		)?;
		let world_path = self.world_path.display().to_string();
		let world_for_path = world_path;
		core.set(
			"get_worldpath",
			lua.create_function(move |_, ()| Ok(world_for_path.clone()))?,
		)?;

		// -- settings stub -------------------------------------------------
		let settings = self.settings.clone();
		let settings_table = lua.create_table()?;
		let meta = lua.create_table()?;
		let s1 = settings.clone();
		meta.set(
			"get",
			lua.create_function(move |_, (_self, key): (Value, String)| {
				Ok(s1.borrow().get(&key).map(str::to_string))
			})?,
		)?;
		let s2 = settings.clone();
		meta.set(
			"get_bool",
			lua.create_function(
				move |_, (_self, key, default): (Value, String, Option<bool>)| {
					Ok(s2.borrow().get_bool(&key, default.unwrap_or(false)))
				},
			)?,
		)?;
		let s3 = settings.clone();
		meta.set(
			"set",
			lua.create_function(move |_, (_self, key, value): (Value, String, String)| {
				s3.borrow_mut().set(&key, &value);
				Ok(())
			})?,
		)?;
		meta.set("__index", meta.clone())?;
		settings_table.set_metatable(Some(meta));
		core.set("settings", settings_table)?;

		// -- translator stub -------------------------------------------------
		core.set("get_translator", lua.create_function(|lua, _ctx: Value| {
			// Fallback translator: identity, like upstream's when no
			// translation is loaded.
			let t = lua.create_function(|lua, (text, args): (Value, MultiValue)| {
				let mut out = value_to_log_string(&text);
				if !args.is_empty() {
					// Minimal @n/@1 substitution is upstream Lua-side
					// (`core.translate`); the C function only formats.
					let _ = lua;
					for (i, a) in args.into_vec().into_iter().enumerate() {
						out = out.replace(&format!("@{}", i + 1), &value_to_log_string(&a));
					}
				}
				Ok(out)
			})?;
			Ok(t)
		})?)?;

		// -- raw item/alias registration (recorded, not applied) ------------
		let raw_items = self.raw_items.clone();
		core.set(
			"register_item_raw",
			lua.create_function(move |_, (name, def): (Value, Value)| {
				raw_items.borrow_mut().push(RawItemRegistration {
					name: name_to_string(&name),
					definition: def,
				});
				Ok(())
			})?,
		)?;
		let raw_items2 = self.raw_items.clone();
		core.set(
			"unregister_item_raw",
			lua.create_function(move |_, name: Value| {
				raw_items2.borrow_mut().retain(|r| r.name != name_to_string(&name));
				Ok(())
			})?,
		)?;
		let aliases = self.aliases.clone();
		core.set(
			"register_alias_raw",
			lua.create_function(move |_, (name, target): (Value, Value)| {
				aliases
					.borrow_mut()
					.insert(name_to_string(&name), name_to_string(&target));
				Ok(())
			})?,
		)?;

		// -- generic register_* recorder ------------------------------------
		// For any `core.register_<event>` that the builtin Lua does not
		// (re)define, record the callback into the Rust registry and into the
		// Lua-visible `core.builtin_registry` table.
		let registry_lua = lua.create_table()?;
		core.set("builtin_registry", registry_lua.clone())?;
		// Upstream: s_server.cpp provides `core.set_http_api_lua` to install
		// the HTTP API implementation. We have no HTTP API, so record the
		// provided implementation but never expose it (matches the builtin
		// assert that `core.get_http_api` must NOT exist in game mode).
		core.set(
			"set_http_api_lua",
			lua.create_function(|_, _impl: Value| Ok(()))?,
		)?;
		let registry = self.registry.clone();
		let register_generic = lua.create_function(
			move |lua, (name, func): (String, mlua::Function)| {
				registry.borrow_mut().register(&name, func.clone());
				let list: mlua::Table = match registry_lua.raw_get(name.as_str())? {
					Value::Table(t) => t,
					_ => lua.create_table()?,
				};
				let len = list.raw_len() + 1;
				list.raw_set(len, func)?;
				registry_lua.raw_set(name.as_str(), list)?;
				Ok(())
			},
		)?;
		core.set("register_builtin_generic", register_generic.clone())?;
		// Generic __newindex: assignment to unknown `core.register_*` fields
		// is not intercepted in Lua, so seed explicit generic stubs for the
		// common server-side events that builtin expects from the engine.
		for event in [
			"register_globalstep",
			"register_on_step",
			"register_on_newplayer",
			"register_on_respawnplayer",
			"register_on_joinplayer",
			"register_on_leaveplayer",
			"register_on_player_receive_fields",
			"register_on_chat_message",
			"register_on_authplayer",
			"register_on_dieplayer",
			"register_on_punchplayer",
			"register_on_rightclickplayer",
			"register_on_player_hpchange",
			"register_on_craft",
			"register_craft_predict",
			"register_on_protection_violation",
			"register_on_mods_loaded",
			"register_on_shutdown",
			"register_on_placenode",
			"register_on_dignode",
			"register_on_punchnode",
			"register_on_node_drops",
		] {
			core.raw_set(event, register_generic.clone())?;
		}

		self.lua.globals().set("core", core)?;
		Ok(())
	}

	/// Call a registered callback with upstream error formatting
	/// (`fxn` = event name). Mirrors `ScriptApiBase::runCallbacks` without
	/// the mode filtering (generic stubs run callbacks in registration order
	/// and propagate the first error).
	pub fn run_callbacks(&self, event: &str, args: impl IntoIterator<Item = Value>) -> ScriptResult<Option<Value>> {
		let funcs = {
			let reg = self.registry.borrow();
			match reg.get(event) {
				Some(f) => f.to_vec(),
				None => return Ok(None),
			}
		};
		let args: Vec<Value> = args.into_iter().collect();
		let last_run_mod = self.last_run_mod.borrow().clone();
		let mut last = None;
		for func in funcs {
			match func.call::<Value>(MultiValue::from_vec(args.clone())) {
				Ok(v) => last = Some(v),
				Err(e) => {
					let msg = script_error_from_lua(&e, &last_run_mod, event);
					return Err(crate::ScriptError::new(msg));
				}
			}
		}
		Ok(last)
	}
}

/// Log a Lua error that happened outside a callback, in the upstream shape,
/// as a runtime error `ScriptError`.
pub fn script_error_at(kind: ScriptErrorKind, last_run_mod: &str, fxn: &str, descr: &str) -> crate::ScriptError {
	crate::ScriptError::new(format_script_error(kind, last_run_mod, fxn, descr))
}

fn value_to_log_string(value: &Value) -> String {
	match value {
		Value::Nil => "nil".to_string(),
		Value::Boolean(b) => b.to_string(),
		Value::Integer(i) => i.to_string(),
		Value::Number(n) => crate::common::helper::format_number(*n),
		Value::String(s) => s
			.to_str()
			.map(|x| x.to_string())
			.unwrap_or_else(|_| "<binary string>".to_string()),
		other => crate::common::helper::lua_type_name(other).to_string(),
	}
}

fn name_to_string(value: &Value) -> String {
	match value {
		Value::String(s) => s
			.to_str()
			.map(|x| x.to_string())
			.unwrap_or_else(|_| "<binary string>".to_string()),
		other => crate::common::helper::lua_type_name(other).to_string(),
	}
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
	use super::*;

	#[test]
	fn test_settings_parse() {
		let s = Settings::parse("# comment\nprofiler.load = true\nfoo = bar\n\nbad line");
		assert!(s.get_bool("profiler.load", false));
		assert!(s.get_bool("unknown", true));
		assert!(!s.get_bool("unknown", false));
		assert_eq!(s.get("foo"), Some("bar"));
	}

	#[test]
	fn test_settings_bool_semantics() {
		let mut s = Settings::default();
		s.set("a", "true");
		s.set("b", "1");
		s.set("c", "false");
		s.set("d", "0");
		s.set("e", "yes");
		assert!(s.get_bool("a", false));
		assert!(s.get_bool("b", false));
		assert!(!s.get_bool("c", true));
		assert!(!s.get_bool("d", true));
		assert!(!s.get_bool("e", false)); // non-boolean falls back to default
	}
}
