// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2026 luanti-rs contributors

//! Boots the upstream builtin scripts: executes `builtin/init.lua` (and the
//! `game` chain it dofile's) inside the engine created by
//! [`crate::cpp_api::s_base::ScriptApiBase`], mirroring
//! `src/script/cpp_api/s_base.cpp::loadScript` + the server bootstrap that
//! runs `builtin/init.lua` with `INIT = "game"`.

use std::path::Path;

use crate::ScriptError;
use crate::ScriptResult;
use crate::cpp_api::s_base::ScriptApiBase;

/// Builtin initialization mode (mirrors the upstream `INIT` global).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuiltinMode {
	Game,
	Mainmenu,
}

impl BuiltinMode {
	fn as_str(self) -> &'static str {
		match self {
			BuiltinMode::Game => "game",
			BuiltinMode::Mainmenu => "mainmenu",
		}
	}
}

/// Run `builtin/init.lua` from `builtin_dir` with the given mode.
///
/// On success the builtin environment is live: `core.register_*` callbacks
/// are recorded, `core.run_callbacks` / registration machinery from the
/// upstream Lua files is defined and usable.
pub fn boot_builtin(base: &ScriptApiBase, builtin_dir: impl AsRef<Path>, mode: BuiltinMode) -> ScriptResult<()> {
	let lua = base.lua();
	let init_path = builtin_dir.as_ref().join("init.lua");
	// Upstream `loadMod(init.lua, BUILTIN_MOD_NAME)` (`s_base.cpp`
	// `ModNameStorer`): the builtin boot runs with the current mod name
	// scoped to the builtin module, so registrations during boot record
	// `mod_origin` correctly; the scope closes when the boot returns.
	base.set_current_mod_name(crate::BUILTIN_MOD_NAME);
	let result = (|| -> ScriptResult<()> {
	let source = std::fs::read_to_string(&init_path).map_err(|e| {
		ScriptError::new(format!("Failed to load builtin init.lua at {}: {}", init_path.display(), e))
	})?;

	// Globals upstream init.lua expects: INIT and DIR_DELIM.
	lua.globals().set("INIT", mode.as_str())?;
	lua.globals().set("DIR_DELIM", "/")?;

	let chunk = lua
		.load(source)
		.set_name("@builtin/init.lua")
		.into_function()?;
	lua.globals().set("__luanti_boot_chunk", chunk)?;
	// Run with a traceback handler like upstream's `core.error_handler`
	// (`debug.traceback`), so boot failures carry a full trace.
	lua.load(
		r#"
		local ok, err = xpcall(__luanti_boot_chunk, debug.traceback)
		__luanti_boot_chunk = nil
		if not ok then error(err, 0) end
		"#,
	)
	.set_name("=boot")
	.exec()
	.map_err(|e| {
		ScriptError::new(format!(
			"builtin init.lua failed: {}",
			crate::common::c_internal::lua_error_to_string(e)
		))
	})?;

	// Sanity: the game chain must have defined the registration machinery.
	if mode == BuiltinMode::Game {
		let core: mlua::Table = lua.globals().get("core")?;
		let has_run_callbacks: bool = core.get::<Option<mlua::Function>>("run_callbacks")?.is_some();
		if !has_run_callbacks {
			return Err(ScriptError::new(
				"builtin boot incomplete: core.run_callbacks was not defined by the game chain",
			));
		}
	}
	Ok(())
	})();
	base.clear_current_mod_name();
	result
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
	use super::*;
	use crate::sim_clock::SimClock;
	use std::rc::Rc;
	use std::cell::RefCell;

	fn upstream_builtin_dir() -> &'static str {
		"/root/oc/luanti-master/builtin"
	}

	#[test]
	fn test_boot_game_builtin() {
		let dir = upstream_builtin_dir();
		let base = ScriptApiBase::new(dir, "/tmp/world").unwrap();
		boot_builtin(&base, dir, BuiltinMode::Game).unwrap();
		// Registration machinery is live.
		let core: mlua::Table = base.lua().globals().get("core").unwrap();
		assert!(core.get::<mlua::Function>("run_callbacks").is_ok());
		// Builtin upstream files ran (math helpers defined).
		assert!(core.get::<mlua::Function>("is_nan").is_ok());
	}

	#[test]
	fn test_boot_registers_callback_fired_from_rust() {
		let dir = upstream_builtin_dir();
		let base = ScriptApiBase::new(dir, "/tmp/world").unwrap();
		boot_builtin(&base, dir, BuiltinMode::Game).unwrap();
		// A builtin-level Lua file registers a callback through the generic
		// registry stub, and Rust fires it.
		base.lua()
			.load("core.register_builtin_generic('on_test_event', function(a) return a + 1 end)")
			.exec()
			.unwrap();
		let out = base.run_callbacks("on_test_event", [mlua::Value::Integer(41)]).unwrap();
		assert_eq!(out, Some(mlua::Value::Integer(42)));
	}

	#[test]
	fn test_error_propagation_carries_lua_message() {
		let dir = upstream_builtin_dir();
		let base = ScriptApiBase::new(dir, "/tmp/world").unwrap();
		boot_builtin(&base, dir, BuiltinMode::Game).unwrap();
		base.lua()
			.load("core.register_builtin_generic('on_failing', function() error('exploded') end)")
			.exec()
			.unwrap();
		let err = base
			.run_callbacks("on_failing", [mlua::Value::Nil])
			.unwrap_err();
		assert!(err.message.contains("exploded"), "message: {}", err.message);
		assert!(err.message.contains("Runtime error from mod"), "message: {}", err.message);
	}

	#[test]
	fn test_determinism_over_injected_clock() {
		let dir = upstream_builtin_dir();
		let run = || -> ScriptResult<()> {
			let base = ScriptApiBase::new(dir, "/tmp/world").unwrap();
			let clock: Rc<RefCell<SimClock>> = base.clock();
			clock.borrow_mut().step(0.125);
			boot_builtin(&base, dir, BuiltinMode::Game)?;
			base.lua()
				.load("core.register_builtin_generic('on_tick', function() return core.get_us_time() end)")
				.exec()?;
			let out = base.run_callbacks("on_tick", [mlua::Value::Nil])?;
			assert_eq!(out, Some(mlua::Value::Integer(125_000)));
			Ok(())
		};
		run().unwrap();
		run().unwrap();
	}
}
