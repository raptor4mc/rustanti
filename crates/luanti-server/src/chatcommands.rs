// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2013 celeron55, Perttu Ahola <celeron55@gmail.com>
//
//! Chat command surface (upstream `chatcommands` — the registration
//! machinery lives in `builtin/common/chatcommands.lua`
//! (`core.register_chatcommand` / `core.registered_chatcommands`) and the
//! command dispatch in `builtin/game/chat.lua`'s
//! `register_on_chat_message` handler; there is no C++ `chatcommands.cpp`
//! in current upstream).
//!
//! This module is the engine-side slice: the on-chat-message script hook
//! runner (`ScriptApiServer::on_chat_message` — runs the handlers in
//! registration order and reports whether the message was consumed) and
//! the registry snapshot used by tests to verify the `/help` output
//! format of the builtin commands.

use mlua::Lua;

use luanti_script::ScriptResult;

/// Run the `core.registered_on_chat_messages` hooks (upstream
/// `ScriptApiServer::on_chat_message` / `callback` order): each handler
/// that returns a truthy value consumes the message and stops the chain.
/// Returns `true` when a handler consumed the message.
pub fn on_chat_message_hook(lua: &Lua, name: &str, message: &str) -> ScriptResult<bool> {
    let chunk = "local name, message = ...\n\
         local msgs = core.registered_on_chat_messages or {}\n\
         for _, f in ipairs(msgs) do\n\
             if f(name, message) then\n\
                 return true\n\
             end\n\
         end\n\
         return false\n".to_string();
    let func = lua
        .load(chunk)
        .set_name("=on_chat_message")
        .into_function()
        .map_err(luanti_script::common::c_internal::lua_error_to_string)
        .map_err(luanti_script::ScriptError::new)?;
    lua.globals().set("__luanti_rs_chat_name", name)?;
    lua.globals().set("__luanti_rs_chat_msg", message)?;
    let consumed: bool = func
        .call((name, message))
        .map_err(luanti_script::common::c_internal::lua_error_to_string)
        .map_err(luanti_script::ScriptError::new)?;
    Ok(consumed)
}

/// One entry of `core.registered_chatcommands`.
#[derive(Debug, Clone)]
pub struct ChatCommandDef {
    pub name: String,
    pub params: String,
    pub description: String,
    /// Sorted privilege names (`def.privs` keys).
    pub privs: Vec<String>,
    pub mod_origin: String,
}

/// Snapshot `core.registered_chatcommands` (sorted by name).
pub fn list_chat_commands(lua: &Lua) -> ScriptResult<Vec<ChatCommandDef>> {
    let chunk = r#"
        local out = {}
        local cmds = core.registered_chatcommands or {}
        for name, def in pairs(cmds) do
            local privs = {}
            for priv, _ in pairs(def.privs or {}) do
                privs[#privs + 1] = priv
            end
            out[#out + 1] = {
                name = name,
                params = def.params or "",
                description = def.description or "",
                privs = privs,
                mod_origin = def.mod_origin or "??",
            }
        end
        return out
    "#
    .to_string();
    let value = lua
        .load(chunk)
        .set_name("=list_chatcommands")
        .eval::<mlua::Value>()
        .map_err(luanti_script::common::c_internal::lua_error_to_string)
        .map_err(luanti_script::ScriptError::new)?;
    let mut out = Vec::new();
    if let mlua::Value::Table(table) = value {
        for entry in table.sequence_values::<mlua::Table>() {
            let entry = entry.map_err(|e| luanti_script::ScriptError::new(e.to_string()))?;
            let get_s = |key: &str| -> String {
                entry.get::<String>(key).unwrap_or_default()
            };
            let mut privs = Vec::new();
            if let Ok(list) = entry.get::<Vec<String>>("privs") {
                privs = list;
            }
            privs.sort();
            out.push(ChatCommandDef {
                name: get_s("name"),
                params: get_s("params"),
                description: get_s("description"),
                privs,
                mod_origin: get_s("mod_origin"),
            });
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use luanti_script::builtin_boot::{boot_builtin, BuiltinMode};
    use luanti_script::cpp_api::s_base::ScriptApiBase;
    use std::cell::RefCell;
    use std::rc::Rc;

    const BUILTIN_DIR: &str = "/root/oc/luanti-master/builtin";

    /// Chat sink recording the sends of the builtin command handlers
    /// (`core.chat_send_all` / `core.chat_send_player`).
    struct Recorder {
        all: Rc<RefCell<Vec<String>>>,
        player: Rc<RefCell<Vec<(String, String)>>>,
    }

    fn boot_with_recorder() -> (ScriptApiBase, Recorder) {
        let base = ScriptApiBase::new(BUILTIN_DIR, "/tmp/world").unwrap();
        boot_builtin(&base, BUILTIN_DIR, BuiltinMode::Game).unwrap();
        // Install the engine-side server API (get_player_privs,
        // get_player_by_name, core_auth, ...) exactly like the assembled
        // Server does; the chat senders are re-overridden below so the
        // recorder observes the builtin handlers.
        let bridge = Rc::new(RefCell::new(
            crate::lua_api::LuaServerBridge {
                // new status-line fields default here (test-only bridge)
                status_game: RefCell::new(String::new()),
                uptime_secs: RefCell::new(0),
                motd: RefCell::new(String::new()),
                max_lag: RefCell::new(0.0),
                auth_db: Rc::new(RefCell::new(luanti_map::auth_db::AuthDatabaseFiles::new(
                    std::path::Path::new("/tmp/world"),
                ))),
                admin: None,
                default_privs: "interact, shout".to_string(),
                online: RefCell::new(Vec::new()),
                add_items: RefCell::new(Vec::new()),
                chat_outbox: RefCell::new(Vec::new()),
                objects: Rc::new(RefCell::new(std::collections::BTreeMap::new())),
                ban: Rc::new(RefCell::new(luanti_map::ban::BanManager::new(
                    &std::env::temp_dir()
                        .join(format!("chatcmd_ban_test_{}.txt", std::process::id()))
                        .to_string_lossy(),
                ))),
                players_info: RefCell::new(std::collections::HashMap::new()),
                kick_requests: RefCell::new(Vec::new()),
                singleplayer: false,
            },
        ));
        crate::lua_api::install(&base, bridge).unwrap();
        let all = Rc::new(RefCell::new(Vec::new()));
        let player = Rc::new(RefCell::new(Vec::new()));
        let core: mlua::Table = base.lua().globals().get("core").unwrap();
        {
            let all2 = all.clone();
            core.set(
                "chat_send_all",
                base.lua()
                    .create_function(move |_, text: mlua::String| {
                        all2.borrow_mut().push(text.to_str()?.to_string());
                        Ok(())
                    })
                    .unwrap(),
            )
            .unwrap();
        }
        {
            let player2 = player.clone();
            core.set(
                "chat_send_player",
                base.lua()
                    .create_function(move |_, (name, text): (mlua::String, mlua::String)| {
                        player2
                            .borrow_mut()
                            .push((name.to_str()?.to_string(), text.to_str()?.to_string()));
                        Ok(())
                    })
                    .unwrap(),
            )
            .unwrap();
        }
        (base, Recorder { all, player })
    }

    #[test]
    fn test_builtin_registers_the_documented_commands() {
        let (base, _rec) = boot_with_recorder();
        let cmds = list_chat_commands(base.lua()).unwrap();
        let names: Vec<&str> = cmds.iter().map(|c| c.name.as_str()).collect();
        for expected in ["help", "privs", "grantme", "status", "me", "shutdown"] {
            assert!(
                names.contains(&expected),
                "builtin must register /{expected}; got {names:?}"
            );
        }
        // Registration surface fields (upstream chatcommands def shape).
        // `params` is registered via `S("<action>")`, which is the
        // translation-escape form the builtin S() returns server-side
        // (upstream unwraps it at render time with core.get_translated_string
        // / the client's escape parser).
        let me = cmds.iter().find(|c| c.name == "me").unwrap();
        assert_eq!(me.params, "\u{1b}(T@__builtin)<action>\u{1b}E");
        assert_eq!(
            me.description,
            "\u{1b}(T@__builtin)Show chat action (e.g., '/me orders a pizza' displays '<player name> orders a pizza')\u{1b}E"
        );
        assert_eq!(me.privs, vec!["shout".to_string()]);
        assert_eq!(me.mod_origin, "*builtin*");
        let shutdown = cmds.iter().find(|c| c.name == "shutdown").unwrap();
        assert_eq!(shutdown.privs, vec!["server".to_string()]);
    }

    #[test]
    fn test_me_command_dispatch_and_output() {
        let (base, rec) = boot_with_recorder();
        // /me has privs = {shout=true}; the dispatcher checks
        // core.check_player_privs(name, def.privs) — grant shout via the
        // builtin string_to_privs path by faking effective privs.
        base.lua()
            .load(
                r#"
                core.check_player_privs = function(name, priv_table)
                    return true, {}
                end
                "#,
            )
            .exec()
            .unwrap();
        let consumed = on_chat_message_hook(base.lua(), "bob", "/me waves hello").unwrap();
        assert!(consumed);
        assert_eq!(
            rec.all.borrow().clone(),
            vec!["* bob waves hello".to_string()]
        );
    }

    #[test]
    fn test_help_lists_commands_in_builtin_format() {
        let (base, rec) = boot_with_recorder();
        // help is listed per privilege; fake the priv check so the full
        // list renders. Upstream `do_help_cmd` with no args and no player
        // (`use_gui` false) sends `S("Available commands: @1", <names>)`.
        base.lua()
            .load("core.check_player_privs = function() return true, {} end")
            .exec()
            .unwrap();
        let consumed = on_chat_message_hook(base.lua(), "bob", "/help").unwrap();
        assert!(consumed);
        let sent = rec.player.borrow().clone();
        assert_eq!(sent.len(), 1, "help output goes to the sender");
        let line = &sent[0].1;
        // S() keeps the translation escapes; the name list is sorted pairs()
        // order of the registry, so only check membership per command.
        assert!(line.contains("Available commands"), "help output mismatch: {line:?}");
        for cmd in ["help", "me", "privs", "grantme", "status", "shutdown"] {
            assert!(line.contains(cmd), "help must list /{cmd}: {line:?}");
        }
        // `/help <cmd>` renders `chatcommand_help_line`:
        // colorize("/me") .. " " .. params .. ": " .. description, with the
        // S()-escaped parts kept verbatim (upstream unwraps them client-side).
        let consumed = on_chat_message_hook(base.lua(), "bob", "/help me").unwrap();
        assert!(consumed);
        let sent = rec.player.borrow().clone();
        let line = &sent[1].1;
        // Upstream core.colorize closes with a reset escape before the
        // (escaped) params; check the parts rather than one contiguous run.
        assert!(
            line.contains("\u{1b}(c@#00ffff)/me"),
            "help line command marker mismatch: {line:?}"
        );
        assert!(
            line.contains("\u{1b}(T@__builtin)<action>\u{1b}E"),
            "help line params mismatch: {line:?}"
        );
        assert!(
            line.contains("Show chat action"),
            "help line description mismatch: {line:?}"
        );
    }

    #[test]
    fn test_unknown_command_is_reported() {
        let (base, rec) = boot_with_recorder();
        let consumed = on_chat_message_hook(base.lua(), "bob", "/definitely_not_a_command").unwrap();
        assert!(consumed);
        let player = rec.player.borrow();
        assert!(
            player
                .iter()
                .any(|(_, text)| text.contains("Invalid command")),
            "got {player:?}"
        );
    }

    #[test]
    fn test_non_command_message_is_not_consumed() {
        let (base, _rec) = boot_with_recorder();
        let consumed = on_chat_message_hook(base.lua(), "bob", "hello everyone").unwrap();
        assert!(!consumed);
        let consumed = on_chat_message_hook(base.lua(), "bob", "").unwrap();
        assert!(!consumed);
    }
}
