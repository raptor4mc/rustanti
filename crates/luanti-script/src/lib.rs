// Upstream C++ port fidelity: keep upstream-shaped patterns (register
// tables built field-by-field, C-style loops, elided-lifetime shims) without
// clippy noise; see the same note in luanti-map.
#![allow(unused_variables)]
#![allow(unused_imports)]
#![allow(dead_code)]
#![allow(unused_mut)]
#![allow(unused_doc_comments)]
#![allow(clippy::field_reassign_with_default)]
#![allow(clippy::type_complexity)]
#![allow(clippy::useless_conversion)]
#![allow(clippy::explicit_counter_loop)]
#![allow(clippy::needless_range_loop)]
#![allow(clippy::needless_borrow)]
#![allow(elided_lifetimes_in_paths)]
#![allow(clippy::collapsible_match)]
#![allow(clippy::match_like_matches_macro)]
#![allow(clippy::unnecessary_lazy_evaluations)]
// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2026 luanti-rs contributors
//
// Lua script engine foundation over mlua 5.4, mirroring src/script of
// upstream Luanti (cpp_api + common + builtin boot).
//
//! # Scope and honest omissions
//!
//! This crate boots upstream `builtin/init.lua` with `INIT = "game"` from
//! the real `builtin/` tree using a minimal, documented `core.*` stub
//! surface ([`crate::cpp_api::s_base::ScriptApiBase::new`]). The stubs exist
//! so that boot succeeds without errors; they are NOT the full server API.
//!
//! ## `core.*` surface provided as stubs at boot
//!
//! `log`, `print`, `get_us_time` (from the injected `SimClock`),
//! `get_builtin_path`, `get_current_modname`, `get_last_run_mod`,
//! `set_last_run_mod`, `get_modpath` (injected mod env), `get_worldpath`,
//! `settings` (`get`/`get_bool`/`set` with minetest.conf defaults),
//! `get_translator` (identity fallback), `register_item_raw`,
//! `unregister_item_raw`, `register_alias_raw` (recorded, not applied),
//! `set_http_api_lua` (no-op, no HTTP API), a generic
//! `register_builtin_generic(event, func)` recorder plus seeded generic
//! `register_*` stubs for common server events (`register_globalstep`,
//! `register_on_joinplayer`, ... — upstream `builtin/game/register.lua`
//! overrides the ones it defines).
//!
//! ## What the next wave must add (real implementations, not stubs)
//!
//! * node/item definition conversion (`c_content.cpp`) — `register_item_raw`
//!   currently only records definitions;
//! * environment/node/player/inventory APIs (`s_env.cpp`, `s_node.cpp`,
//!   `s_player.cpp`, `s_inventory.cpp`, `s_item.cpp`);
//! * async jobs / async environment (`s_async.cpp`, `builtin/async`);
//! * HTTP API, storage (`mod_storage` currently inert), auth handler,
//!   chat channels, sound, HUD, form spec engine — all still C-side stubs
//!   or simply absent;
//! * real settings-backed defaults for every `settings:get*` variant the
//!   builtin files use (`get_u16`, `get_flags`, ... are not provided yet).

pub mod builtin_boot;

/// Upstream `BUILTIN_MOD_NAME` (`src/script/cpp_api/s_base.h`): the mod
/// name the builtin boot is loaded under.
pub const BUILTIN_MOD_NAME: &str = "*builtin*";

pub mod common;
pub mod cpp_api;
pub mod script;
pub mod server;
pub mod sim_clock;

/// Error type used across the script engine. Carries an already formatted
/// message following the upstream `script_error()` format where applicable.
#[derive(Debug, Clone)]
pub struct ScriptError {
	pub message: String,
}

impl ScriptError {
	pub fn new(message: impl Into<String>) -> Self {
		Self { message: message.into() }
	}
}

impl std::fmt::Display for ScriptError {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.write_str(&self.message)
	}
}

impl std::error::Error for ScriptError {}

impl From<ScriptError> for mlua::Error {
	fn from(e: ScriptError) -> Self {
		mlua::Error::external(e)
	}
}

impl From<mlua::Error> for ScriptError {
	fn from(e: mlua::Error) -> Self {
		Self::new(common::c_internal::lua_error_to_string(e))
	}
}

pub type ScriptResult<T> = Result<T, ScriptError>;
