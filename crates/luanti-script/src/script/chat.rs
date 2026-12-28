// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2026 luanti-rs contributors

//! Script-side chat send helpers (the Lua-facing slice of upstream
//! `l_server.cpp` `l_chat_send_all` / `l_chat_send_player`).
//!
//! The full `src/chat.cpp` port belongs to the luanti-net wave-6 slice; this
//! module only defines the [`ChatSender`] sink trait (upstream
//! `Server::notifyPlayers` / `notifyPlayer`) and installs the two Lua
//! entry points that call it. Like upstream, the text travels as the UTF-8
//! form of the wide chat message (no `PacketError` path exists here yet).

use std::cell::RefCell;
use std::rc::Rc;

use crate::common::helper::check_string;
use crate::cpp_api::s_base::ScriptApiBase;
use crate::ScriptResult;
/// Chat sink used by the Lua-facing send helpers (upstream `Server`).
pub trait ChatSender {
    /// Send a chat message to every connected player (upstream
    /// `Server::notifyPlayers(utf8_to_wide(text))`).
	fn send_chat_all(&mut self, message: &str);
    /// Send a chat message to one player by name (upstream
    /// `Server::notifyPlayer(name, utf8_to_wide(text))`).
	fn send_chat_player(&mut self, name: &str, message: &str);
}

/// Install `core.chat_send_all(text)` and `core.chat_send_player(name,
/// text)` backed by the shared [`ChatSender`].
pub fn install(
	base: &ScriptApiBase,
	sender: Rc<RefCell<dyn ChatSender>>,
) -> ScriptResult<()> {
	let lua = base.lua();
	let core: mlua::Table = lua.globals().get("core")?;

	// chat_send_all(text)
	let s1 = sender.clone();
	core.set(
		"chat_send_all",
		lua.create_function(move |_, text: mlua::String| {
			s1.borrow_mut().send_chat_all(&text.to_str()?);
			Ok(())
		})?,
	)?;

	// chat_send_player(name, text)
	let s2 = sender.clone();
	core.set(
		"chat_send_player",
		lua.create_function(move |_, (name, text): (mlua::String, mlua::String)| {
			s2.borrow_mut().send_chat_player(&name.to_str()?, &text.to_str()?);
			Ok(())
		})?,
	)?;

	Ok(())
}

/// Convert a chat-command parameter list into the upstream
/// `string_to_privs`-shaped table (kept here because `chat.rs` owns the
/// chat-facing helpers; see `privs.rs` for the actual conversion).
#[allow(dead_code)]
fn param_to_string(v: mlua::Value) -> Result<String, crate::ScriptError> {
	check_string(&v)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
	use super::*;
	use std::cell::RefCell;

	struct RecordingSender {
		all: Vec<String>,
		player: Vec<(String, String)>,
	}

	impl ChatSender for RecordingSender {
		fn send_chat_all(&mut self, message: &str) {
			self.all.push(message.to_string());
		}
		fn send_chat_player(&mut self, name: &str, message: &str) {
			self.player.push((name.to_string(), message.to_string()));
		}
	}

	fn boot() -> (ScriptApiBase, Rc<RefCell<RecordingSender>>) {
		let base = ScriptApiBase::new("/root/oc/luanti-master/builtin", "/tmp/world").unwrap();
		crate::builtin_boot::boot_builtin(&base, "/root/oc/luanti-master/builtin", crate::builtin_boot::BuiltinMode::Game).unwrap();
		let sender = Rc::new(RefCell::new(RecordingSender { all: Vec::new(), player: Vec::new() }));
		install(&base, sender.clone()).unwrap();
		(base, sender)
	}

	#[test]
	fn test_chat_send_all_via_trait() {
		let (base, sender) = boot();
		base.lua()
			.load("core.chat_send_all('hello everyone')")
			.exec()
			.unwrap();
		assert_eq!(sender.borrow().all, vec!["hello everyone".to_string()]);
	}

	#[test]
	fn test_chat_send_player_via_trait() {
		let (base, sender) = boot();
		base.lua()
			.load("core.chat_send_player('bob', 'hi bob')")
			.exec()
			.unwrap();
		assert_eq!(
			sender.borrow().player,
			vec![("bob".to_string(), "hi bob".to_string())]
		);
	}

	#[test]
	fn test_upstream_error_message_for_missing_argument() {
		let (base, _sender) = boot();
		let err = base
			.lua()
			.load("core.chat_send_all()")
			.exec()
			.unwrap_err();
		let msg = crate::common::c_internal::lua_error_to_string(err);
		assert!(
			msg.contains("expected"),
			"message: {msg}"
		);
	}
}
