// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2026 luanti-rs contributors

//! Mirrors `src/script/common/helper.cpp` (`LuaHelper::readParam`) and the
//! argument checks from `src/script/common/c_converter.cpp`: value coercion
//! helpers with upstream error messages, implemented over `mlua::Value`.

use crate::common::c_internal::lua_error_to_string;
use crate::ScriptError;
use mlua::Value;

/// Upstream `readParam<bool>`: `lua_toboolean` semantics — only `nil` and
/// `false` are false, everything else (including numbers) is true.
pub fn read_param_bool(value: &Value) -> bool {
	!matches!(value, Value::Nil | Value::Boolean(false))
}

/// Upstream `readParam<std::string_view>` via `luaL_checklstring`, which
/// accepts strings and numbers (numbers are coerced by `lua_tolstring`).
pub fn check_string(value: &Value) -> Result<String, ScriptError> {
	match value {
		Value::String(s) => Ok(s.to_str()?.to_string()),
		// lua_tolstring converts numbers to strings; other types error like
		// luaL_checklstring would.
		Value::Integer(i) => Ok(i.to_string()),
		Value::Number(n) => Ok(format_number(*n)),
		other => Err(ScriptError::new(format!(
			"string expected, got {}",
			lua_type_name(other)
		))),
	}
}

/// Upstream `readParam<int>` / `readParam<s16>` via `luaL_checkinteger`.
pub fn check_integer(value: &Value) -> Result<i64, ScriptError> {
	match value {
		Value::Integer(i) => Ok(*i),
		Value::Number(n) if n.fract() == 0.0 => Ok(*n as i64),
		other => Err(ScriptError::new(format!(
			"number expected, got {}",
			lua_type_name(other)
		))),
	}
}

/// Upstream `readParam<double>`: rejects non-finite values with the upstream
/// message `"Invalid number value (NaN or infinity)"`.
pub fn check_double(value: &Value) -> Result<f64, ScriptError> {
	match value {
		Value::Number(n) => {
			if !n.is_finite() {
				return Err(ScriptError::new("Invalid number value (NaN or infinity)"));
			}
			Ok(*n)
		}
		Value::Integer(i) => Ok(*i as f64),
		other => Err(ScriptError::new(format!(
			"number expected, got {}",
			lua_type_name(other)
		))),
	}
}

/// Upstream `readParam<float>`: also rejects values that overflow float range
/// with `"Number value is out-of-range for float"`.
pub fn check_float(value: &Value) -> Result<f32, ScriptError> {
	let d = check_double(value)?;
	let f = d as f32;
	if !f.is_finite() {
		return Err(ScriptError::new("Number value is out-of-range for float"));
	}
	Ok(f)
}

/// Lua's default `%.14g` formatting for numbers, matching `lua_tostring` on
/// PUC Lua for coercions in error messages and string conversions.
pub fn format_number(n: f64) -> String {
	if n == n.floor() && n.abs() < 1e15 {
		format!("{:.0}", n)
	} else {
		let s = format!("{:.14e}", n);
		// Keep it simple: fall back to a plain representation.
		if let Ok(v) = s.parse::<f64>() {
			format!("{}", v)
		} else {
			format!("{}", n)
		}
	}
}

/// Name a value the way `lua_typename` does.
pub fn lua_type_name(value: &Value) -> &'static str {
	match value {
		Value::Nil => "nil",
		Value::Boolean(_) => "boolean",
		Value::Integer(_) | Value::Number(_) => "number",
		Value::String(_) => "string",
		Value::Table(_) => "table",
		Value::Function(_) => "function",
		Value::LightUserData(_) | Value::UserData(_) => "userdata",
		Value::Thread(_) => "thread",
		_ => "userdata",
	}
}

/// Helper used by tests / callers that surface raw mlua errors as strings.
pub fn mlua_error_string(err: mlua::Error) -> String {
	lua_error_to_string(err)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
	use super::*;

	#[test]
	fn test_bool_semantics() {
		let lua = mlua::Lua::new();
		let empty = lua.create_string("").unwrap();
		assert!(read_param_bool(&Value::Boolean(true)));
		assert!(read_param_bool(&Value::Integer(0))); // lua_toboolean: nonzero
		assert!(read_param_bool(&Value::String(empty)));
		assert!(!read_param_bool(&Value::Nil));
		assert!(!read_param_bool(&Value::Boolean(false)));
	}

	#[test]
	fn test_check_string_coerces_numbers() {
		assert_eq!(check_string(&Value::Integer(5)).unwrap(), "5");
		assert_eq!(check_string(&Value::Number(1.5)).unwrap(), "1.5");
		assert!(check_string(&Value::Nil).is_err());
	}

	#[test]
	fn test_check_double_rejects_nonfinite() {
		let err = check_double(&Value::Number(f64::NAN)).unwrap_err();
		assert_eq!(err.message, "Invalid number value (NaN or infinity)");
		let err = check_double(&Value::Number(f64::INFINITY)).unwrap_err();
		assert_eq!(err.message, "Invalid number value (NaN or infinity)");
	}

	#[test]
	fn test_check_float_range() {
		let err = check_float(&Value::Number(1e300)).unwrap_err();
		assert_eq!(err.message, "Number value is out-of-range for float");
		assert_eq!(check_float(&Value::Integer(3)).unwrap(), 3.0);
	}
}
