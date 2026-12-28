// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2026 luanti-rs contributors

//! Privilege helpers, ported from `builtin/common/misc_helpers.lua`
//! (`core.string_to_privs`, `core.privs_to_string`), the grant checking in
//! `builtin/game/chat.lua` (`basic_priv_check`) and the admin-privilege
//! rules of `builtin/game/auth.lua` (`query_player_privs`).
//!
//! The upstream implementations are Lua-side (the builtin tree already
//! defines `core.string_to_privs` / `core.privs_to_string` after a game
//! boot, so nothing is re-installed here); this module provides the
//! identical semantics to Rust callers (auth DB, chat command and net
//! slices) with the upstream error messages.

use std::collections::BTreeMap;

use crate::ScriptError;
use crate::ScriptResult;

/// Privilege table: name -> granted flag (upstream Lua `{priv = true}`).
pub type Privs = BTreeMap<String, bool>;

/// Upstream `core.string_to_privs(str, delim)`: `assert(type(str) ==
/// "string")` first, then split and trim each entry.
pub fn string_to_privs(s: &str, delim: Option<char>) -> ScriptResult<Privs> {
	let delim = delim.unwrap_or(',');
	let mut privs = Privs::new();
	for part in s.split(delim) {
		privs.insert(part.trim().to_string(), true);
	}
	Ok(privs)
}

/// Upstream `core.privs_to_string(privs, delim)`: only `true` entries,
/// sorted (upstream `table.sort`), joined with the delimiter.
pub fn privs_to_string(privs: &Privs, delim: Option<&str>) -> ScriptResult<String> {
	let delim = delim.unwrap_or(",");
	let mut list: Vec<&str> = privs
		.iter()
		.filter(|(_, granted)| **granted)
		.map(|(name, _)| name.as_str())
		.collect();
	list.sort_unstable();
	Ok(list.join(delim))
}

/// Definition of a registered privilege (upstream
/// `core.registered_privileges[name]`).
#[derive(Debug, Clone, Copy)]
pub struct PrivDef {
	pub give_to_singleplayer: bool,
	pub give_to_admin: bool,
}

impl PrivDef {
    /// Upstream `fill_defaults` in `builtin/game/privileges.lua`:
    /// `give_to_admin` defaults to `give_to_singleplayer` (which defaults
    /// to `true`).
	pub fn new(give_to_singleplayer: Option<bool>, give_to_admin: Option<bool>) -> Self {
		let sp = give_to_singleplayer.unwrap_or(true);
		Self {
			give_to_singleplayer: sp,
			give_to_admin: give_to_admin.unwrap_or(sp),
		}
	}
}

/// Compute a player's effective privileges from their auth-record
/// privileges plus the builtin rules (upstream `builtin/game/auth.lua`
/// `get_auth`):
///
/// * singleplayer: every registered privilege with
///   `give_to_singleplayer` is added;
/// * otherwise, if `name == settings:get("name")` (the admin), every
///   registered privilege with `give_to_admin` is added.
pub fn query_player_privs(
	name: &str,
	auth_privs: &[String],
	is_singleplayer: bool,
	admin_name: Option<&str>,
	registered: &BTreeMap<String, PrivDef>,
) -> Privs {
	let mut privs: Privs = auth_privs.iter().map(|p| (p.clone(), true)).collect();
	if is_singleplayer {
		for (priv_name, def) in registered {
			if def.give_to_singleplayer {
				privs.insert(priv_name.clone(), true);
			}
		}
	} else if Some(name) == admin_name {
		for (priv_name, def) in registered {
			if def.give_to_admin {
				privs.insert(priv_name.clone(), true);
			}
		}
	}
	privs
}

/// The grant check of `builtin/game/chat.lua::handle_grant_command`:
/// a caller holding only `basic_privs` may not grant anything outside the
/// `basic_privs` setting (unless they hold the `privs` privilege).
///
/// Returns the upstream (translated) error text on violation:
/// `"Your privileges are insufficient. 'basic_privs' only allows you to
/// grant: {basic_privs, ', '}"`.
pub fn basic_priv_check(
	basic_privs: &Privs,
	requested: &Privs,
	caller_has_privs_privilege: bool,
) -> ScriptResult<()> {
	if caller_has_privs_privilege {
		return Ok(());
	}
	for name in requested.keys() {
		if !basic_privs.get(name).copied().unwrap_or(false) {
			return Err(ScriptError::new(format!(
				"Your privileges are insufficient. 'basic_privs' only allows you to grant: {}",
				privs_to_string(basic_privs, Some(", "))?
			)));
		}
	}
	Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
	use super::*;

	#[test]
	fn test_string_to_privs_basic() {
		// Port of builtin/common/tests/misc_helpers_spec.lua
		let privs = string_to_privs("a,b", None).unwrap();
		assert_eq!(privs.get("a"), Some(&true));
		assert_eq!(privs.get("b"), Some(&true));
		assert_eq!(privs.len(), 2);
	}

	#[test]
	fn test_string_to_privs_trims_and_custom_delim() {
		let privs = string_to_privs("a, b ,c", Some(';')).unwrap();
		assert_eq!(privs.len(), 1); // ';' split -> one entry kept verbatim
		assert!(privs.contains_key("a, b ,c"));
		let privs = string_to_privs(" foo ,bar", None).unwrap();
		assert!(privs.contains_key("foo"));
		assert!(privs.contains_key("bar"));
		assert_eq!(privs.len(), 2);
	}

	#[test]
	fn test_privs_to_string_sorted() {
		// Port of builtin/common/tests/misc_helpers_spec.lua
		let mut privs = Privs::new();
		privs.insert("one".to_string(), true);
		assert_eq!(privs_to_string(&privs, None).unwrap(), "one");

		let mut privs = Privs::new();
		for name in ["a", "b"] {
			privs.insert(name.to_string(), true);
		}
		let ret = privs_to_string(&privs, None).unwrap();
		assert!(ret == "a,b" || ret == "b,a");

		let mut privs = Privs::new();
		for name in ["e", "c", "d", "a", "b"] {
			privs.insert(name.to_string(), true);
		}
		assert_eq!(privs_to_string(&privs, None).unwrap(), "a,b,c,d,e");

		// false entries are skipped
		let mut privs = Privs::new();
		privs.insert("yes".to_string(), true);
		privs.insert("no".to_string(), false);
		assert_eq!(privs_to_string(&privs, Some(", ")).unwrap(), "yes");
	}

	#[test]
	fn test_admin_priv_from_settings() {
		let mut registered = BTreeMap::new();
		registered.insert("server".to_string(), PrivDef::new(Some(false), Some(true)));
		registered.insert("interact".to_string(), PrivDef::new(None, None));
		registered.insert("teleport".to_string(), PrivDef::new(Some(false), None));

		// Admin (name == settings "name") gets give_to_admin privs.
		let privs = query_player_privs("admin", &[], false, Some("admin"), &registered);
		assert_eq!(privs.get("server"), Some(&true));
		assert_eq!(privs.get("interact"), Some(&true));
		assert_eq!(privs.get("teleport"), None);

		// Non-admin gets only their auth-record privileges.
		let privs = query_player_privs(
			"bob",
			&["interact".to_string()],
			false,
			Some("admin"),
			&registered,
		);
		assert_eq!(privs.get("interact"), Some(&true));
		assert_eq!(privs.get("server"), None);

		// Singleplayer gets give_to_singleplayer privs.
		let privs = query_player_privs("singleplayer", &[], true, None, &registered);
		assert_eq!(privs.get("interact"), Some(&true));
		assert_eq!(privs.get("teleport"), None);
		assert_eq!(privs.get("server"), None);
	}

	#[test]
	fn test_basic_priv_check_upstream_message() {
		let basic = string_to_privs("interact,shout", None).unwrap();
		let mut requested = Privs::new();
		requested.insert("server".to_string(), true);
		let err = basic_priv_check(&basic, &requested, false).unwrap_err();
		assert_eq!(
			err.message,
			"Your privileges are insufficient. 'basic_privs' only allows you to grant: interact, shout"
		);
		assert!(basic_priv_check(&basic, &requested, true).is_ok());

		let mut allowed = Privs::new();
		allowed.insert("interact".to_string(), true);
		assert!(basic_priv_check(&basic, &allowed, false).is_ok());
	}
}
