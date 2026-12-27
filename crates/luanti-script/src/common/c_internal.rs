// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2026 luanti-rs contributors

//! Mirrors `src/script/common/c_internal.cpp`: error classification and the
//! upstream `script_error()` message format.

/// Result classification equivalent to the `pcall` return codes handled by
/// upstream `script_error()` (`LUA_ERRRUN` / `LUA_ERRMEM` / `LUA_ERRERR`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScriptErrorKind {
	Runtime,
	Oom,
	DoubleFault,
	Unknown,
}

impl ScriptErrorKind {
	fn label(self) -> &'static str {
		match self {
			ScriptErrorKind::Runtime => "Runtime",
			ScriptErrorKind::Oom => "OOM",
			ScriptErrorKind::DoubleFault => "Double fault",
			ScriptErrorKind::Unknown => "Unknown",
		}
	}
}

/// Classify an mlua error the way upstream classifies a `lua_pcall` result.
pub fn classify_lua_error(err: &mlua::Error) -> ScriptErrorKind {
	match err {
		mlua::Error::MemoryError(_) => ScriptErrorKind::Oom,
		mlua::Error::RuntimeError(_)
		| mlua::Error::CallbackError { .. }
		| mlua::Error::BadArgument { .. }
		| mlua::Error::BindError
		| mlua::Error::SafetyError(_)
		| mlua::Error::ToLuaConversionError { .. }
		| mlua::Error::FromLuaConversionError { .. } => ScriptErrorKind::Runtime,
		_ => ScriptErrorKind::Unknown,
	}
}

/// Extract the plain error description from an mlua error
/// (upstream: `lua_tostring(L, -1)`, `"<no description>"` when not a string).
pub fn lua_error_description(err: &mlua::Error) -> String {
	let msg = match err {
		mlua::Error::RuntimeError(e) => e.clone(),
		mlua::Error::CallbackError { cause, .. } => {
			return lua_error_description(cause);
		}
		other => other.to_string(),
	};
	if msg.is_empty() {
		"<no description>".to_string()
	} else {
		msg
	}
}

/// Convert an mlua error to a plain string description.
pub fn lua_error_to_string(err: mlua::Error) -> String {
	lua_error_description(&err)
}

/// Format an error exactly like upstream `script_error()` in
/// `src/script/common/c_internal.cpp`:
/// `"{type} error from mod '{mod}' in callback {fxn}(): {descr}"`.
pub fn format_script_error(kind: ScriptErrorKind, last_run_mod: &str, fxn: &str, descr: &str) -> String {
	let descr = if descr.is_empty() { "<no description>" } else { descr };
	format!(
		"{} error from mod '{}' in callback {}(): {}",
		kind.label(),
		if last_run_mod.is_empty() { "??" } else { last_run_mod },
		if fxn.is_empty() { "??" } else { fxn },
		descr
	)
}

/// Convenience wrapper: classify + format an mlua error.
pub fn script_error_from_lua(err: &mlua::Error, last_run_mod: &str, fxn: &str) -> String {
	format_script_error(
		classify_lua_error(err),
		last_run_mod,
		fxn,
		&lua_error_description(err),
	)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
	use super::*;

	#[test]
	fn test_upstream_message_format() {
		let msg = format_script_error(
			ScriptErrorKind::Runtime,
			"mymod",
			"on_generated",
			"attempt to index a nil value",
		);
		assert_eq!(
			msg,
			"Runtime error from mod 'mymod' in callback on_generated(): attempt to index a nil value"
		);
	}

	#[test]
	fn test_placeholders_for_missing_mod_and_fxn() {
		let msg = format_script_error(ScriptErrorKind::Oom, "", "", "boom");
		assert_eq!(msg, "OOM error from mod '??' in callback ??(): boom");
	}

	#[test]
	fn test_no_description_placeholder() {
		let msg = format_script_error(ScriptErrorKind::Runtime, "m", "f", "");
		assert_eq!(msg, "Runtime error from mod 'm' in callback f(): <no description>");
	}

	#[test]
	fn test_classify() {
		assert_eq!(
			classify_lua_error(&mlua::Error::MemoryError("oom".into())),
			ScriptErrorKind::Oom
		);
		assert_eq!(
			classify_lua_error(&mlua::Error::RuntimeError("x".into())),
			ScriptErrorKind::Runtime
		);
	}
}
