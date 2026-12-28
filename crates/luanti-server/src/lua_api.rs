// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2026 luanti-rs contributors
//
//! The engine-side Lua API slice of the assembled `Server` (upstream
//! `src/script/lua_api/l_server.cpp` + `l_auth.cpp` + the
//! `core_auth`/`core.builtin_auth_handler` chain of `builtin/game/auth.lua`
//! backed by `ScriptApiServer`), installed onto the booted builtin state.
//!
//! Scope of this wave:
//! - `core.chat_send_all` / `core.chat_send_player` (chat.rs `ChatSender`
//!   over a message outbox the server drains in `step`)
//! - `core.get_player_privs`, `core.player_exists`
//! - the `core_auth` table (read/create/save/delete/reload/record_login)
//!   so `builtin/game/auth.lua`'s `core.builtin_auth_handler` and the
//!   `core.get_auth_handler()` / `core.set_player_privs` chain work —
//!   which is what `/privs` and `/grantme` drive
//! - `core.get_password_hash` (l_util.cpp, used by `set_privileges` for
//!   players that have no auth row yet)
//! - `core.add_item` as a recorded omission (item entities are not ported;
//!   digging without drops must not crash the builtin `node_dig` path)

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use luanti_map::auth_db::{AuthDatabase, AuthEntry};
use luanti_map::ban::BanDatabase as _;
use luanti_script::script::chat::ChatSender as ChatSenderTrait;
use luanti_util::srp::{
    create_salted_verification_key, OsSecureRand, SecureRand as _, SrpHashAlgorithm,
    SrpNgType,
};
use luanti_net::auth::encode_srp_verifier;

const ALG: SrpHashAlgorithm = SrpHashAlgorithm::Sha256;
const NG: SrpNgType = SrpNgType::Ng2048;

/// `g_version_string` for the `# Server:` status line (`getStatusString`).
pub const SERVER_VERSION_STRING: &str = concat!("5.7.0-rustanti/", env!("CARGO_PKG_VERSION"));

/// One queued chat send: `Some(name)` = direct send, `None` = broadcast.
pub type ChatOutboxEntry = (Option<String>, String);

/// The shared server-side state the installed Lua functions call into
/// (`getServer(L)` upstream). The assembled `Server` owns a handle and
/// keeps `online` in sync with the player map.
pub struct LuaServerBridge {
    /// The auth database handle (`Server::m_authdb`).
    pub auth_db: Rc<RefCell<dyn AuthDatabase>>,
    /// `g_settings->get("name")` — the admin shortcut.
    pub admin: Option<String>,
    /// `default_privs` snapshot.
    pub default_privs: String,
    /// Online player names (upstream `env->getPlayer(name)`).
    pub online: RefCell<Vec<String>>,
    /// Recorded `core.add_item` calls (documented omission).
    pub add_items: RefCell<Vec<(f64, f64, f64, String)>>,
    /// Outbox for the chat senders.
    pub chat_outbox: RefCell<Vec<ChatOutboxEntry>>,
    /// The shared ObjectRef backing map (l_object.rs); get_player_by_name
    /// hands out refs over it.
    pub objects: luanti_script::cpp_api::l_object::ObjectStore,
    /// The ban manager (`Server::m_banmanager`).
    pub ban: Rc<RefCell<luanti_map::ban::BanManager>>,
    /// Online player -> (peer id, address string) for `core.ban_player`.
    pub players_info: RefCell<HashMap<String, (u16, String)>>,
    /// Ban disconnect requests (`peer, addr`) the engine drains and answers
    /// with the upstream deny packet (`Server::denyIfBanned` after
    /// `setIpBanned`).
    pub kick_requests: RefCell<Vec<(u16, String)>>,
    /// `singleplayer` (upstream Server::isSingleplayer; /ban refuses).
    pub singleplayer: bool,
    /// `m_gamespec` (title if set, else id) for `getStatusString`.
    pub status_game: RefCell<String>,
    /// `m_uptime_counter` (seconds; the server syncs it each step).
    pub uptime_secs: RefCell<u64>,
    /// `g_settings->get("motd")` for `getStatusString`.
    pub motd: RefCell<String>,
    /// `env->getMaxLagEstimate()` for `getStatusString`.
    pub max_lag: RefCell<f32>,
}

impl LuaServerBridge {
    /// `Server::getStatusString()` (server.cpp): the `# Server: ...` line
    /// `builtin/game/misc.lua` sends to joining players. Upstream appends a
    /// map-saving-disabled notice; the port's map layer always saves, so
    /// that branch is never taken here.
    pub fn get_status_string(&self) -> String {
        let mut os = String::from("# Server: ");
        os.push_str(&format!("version: {SERVER_VERSION_STRING}"));
        os.push_str(&format!(" | game: {}", self.status_game.borrow()));
        // duration_to_string(numeric.cpp): `h:mm:ss` (hours omitted when 0).
        let secs = *self.uptime_secs.borrow();
        let h = secs / 3600;
        let m = (secs % 3600) / 60;
        let s = secs % 60;
        let dur = if h > 0 {
            format!("{h}:{m:02}:{s:02}")
        } else {
            format!("{m}:{s:02}")
        };
        os.push_str(&format!(" | uptime: {dur}"));
        os.push_str(&format!(" | max lag: {:.3}s", *self.max_lag.borrow()));
        let mut names = self.online.borrow().clone();
        names.sort();
        os.push_str(" | clients: ");
        os.push_str(&names.join(", "));
        let motd = self.motd.borrow().clone();
        if !motd.is_empty() {
            os.push_str(&format!("\n# Server: {motd}"));
        }
        os
    }
    /// Upstream `Server::checkPriv` semantics as ported in `server.rs`:
    /// the admin has everything; otherwise the auth row's privileges (or
    /// `default_privs` for unknown players) must contain the privilege or
    /// the `server` shortcut.
    fn check_priv(&self, name: &str, priv_name: &str) -> bool {
        if self.admin.as_deref() == Some(name) {
            return true;
        }
        let privs = self.effective_privs(name);
        privs.iter().any(|p| p == priv_name || p == "server")
    }

    /// `getPlayerEffectivePrivs` (the ported Rust path: auth row or
    /// `default_privs`; admin handled above).
    pub fn effective_privs(&self, name: &str) -> Vec<String> {
        let mut auth_db = self.auth_db.borrow_mut();
        if let Some(entry) = auth_db.get_auth(name) {
            return entry.privileges;
        }
        self.default_privs
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect()
    }
}

/// The outbox as a [`ChatSenderTrait`] sink (upstream
/// `Server::notifyPlayers` / `notifyPlayer`).
pub struct ChatOutbox(pub Rc<RefCell<LuaServerBridge>>);

impl ChatSenderTrait for ChatOutbox {
    fn send_chat_all(&mut self, message: &str) {
        self.0.borrow_mut().chat_outbox.borrow_mut().push((None, message.to_string()));
    }

    fn send_chat_player(&mut self, name: &str, message: &str) {
        self.0
            .borrow_mut()
            .chat_outbox
            .borrow_mut()
            .push((Some(name.to_string()), message.to_string()));
    }
}

/// The `core_auth` table (l_auth.cpp `core_auth`): read / create / save /
/// delete / reload / record_login over the auth database. Installed BEFORE
/// the builtin boot, because `builtin/game/auth.lua` captures
/// `local core_auth = core.auth` at load time (upstream registers the Lua
/// API before the builtin scripts run).
pub fn install_auth(
    base: &luanti_script::cpp_api::s_base::ScriptApiBase,
    bridge: Rc<RefCell<LuaServerBridge>>,
) -> luanti_script::ScriptResult<()> {
    let lua = base.lua();
    let core: mlua::Table = lua.globals().get("core")?;
    // The core_auth table (l_auth.cpp `core_auth`): read / create / save /
    // delete / reload / record_login over the auth database.
    {
        let auth_table = lua.create_table()?;
        let b = bridge.clone();

        auth_table.set(
            "read",
            lua.create_function(move |lua, name: mlua::String| -> mlua::Result<mlua::Value> {
                let name = name.to_str()?.to_string();
                let entry = b.borrow_mut().auth_db.borrow_mut().get_auth(&name);
                Ok(match entry {
                    None => mlua::Value::Nil,
                    Some(entry) => entry_to_lua(lua, &entry)?,
                })
            })?,
        )?;

        let b2 = bridge.clone();
        auth_table.set(
            "create",
            lua.create_function(move |_, table: mlua::Table| -> mlua::Result<bool> {
                let mut entry = entry_from_lua(&table)?;
                let ok = b2.borrow_mut().auth_db.borrow_mut().create_auth(&mut entry);
                Ok(ok)
            })?,
        )?;

        let b3 = bridge.clone();
        auth_table.set(
            "save",
            lua.create_function(move |_, table: mlua::Table| -> mlua::Result<bool> {
                let entry = entry_from_lua(&table)?;
                let ok = b3.borrow_mut().auth_db.borrow_mut().save_auth(&entry);
                Ok(ok)
            })?,
        )?;

        let b4 = bridge.clone();
        auth_table.set(
            "delete",
            lua.create_function(move |_, name: mlua::String| -> mlua::Result<bool> {
                let name = name.to_str()?.to_string();
                let ok = b4.borrow_mut().auth_db.borrow_mut().delete_auth(&name);
                Ok(ok)
            })?,
        )?;

        let b5 = bridge.clone();
        auth_table.set(
            "reload",
            lua.create_function(move |_, ()| -> mlua::Result<()> {
                b5.borrow_mut().auth_db.borrow_mut().reload();
                Ok(())
            })?,
        )?;

        let b6 = bridge.clone();
        auth_table.set(
            "record_login",
            lua.create_function(move |_, name: mlua::String| -> mlua::Result<()> {
                let name = name.to_str()?.to_string();
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs() as i64)
                    .unwrap_or(0);
                let guard = b6.borrow_mut();
                let mut db = guard.auth_db.borrow_mut();
                if let Some(mut entry) = db.get_auth(&name) {
                    entry.last_login = now;
                    db.save_auth(&entry);
                }
                Ok(())
            })?,
        )?;

        core.set("auth", auth_table.clone())?;
        // `core_auth` is a Lua global (builtin/game/auth.lua).
        lua.globals().set("core_auth", auth_table)?;
    }

    Ok(())
}

/// Install the server API surface onto the booted builtin state.
pub fn install(base: &luanti_script::cpp_api::s_base::ScriptApiBase, bridge: Rc<RefCell<LuaServerBridge>>) -> luanti_script::ScriptResult<()> {
    let lua = base.lua();
    let core: mlua::Table = lua.globals().get("core")?;

    // core.chat_send_all / core.chat_send_player (script/chat.rs).
    luanti_script::script::chat::install(
        base,
        Rc::new(RefCell::new(ChatOutbox(bridge.clone()))) as Rc<RefCell<dyn ChatSenderTrait>>,
    )?;

    // get_player_privs(name) — upstream l_get_player_privs: a table of the
    // effective privileges.
    {
        let b = bridge.clone();
        core.set(
            "get_player_privs",
            lua.create_function(move |lua, name: mlua::String| -> mlua::Result<mlua::Table> {
                let name = name.to_str()?.to_string();
                let privs = b.borrow().effective_privs(&name);
                let table = lua.create_table()?;
                for p in privs {
                    table.raw_set(p.as_str(), true)?;
                }
                Ok(table)
            })?,
        )?;
    }

    // player_exists(name) — upstream l_player_exists: the environment's
    // online players.
    {
        let b = bridge.clone();
        core.set(
            "player_exists",
            lua.create_function(move |_, name: mlua::String| {
                let name = name.to_str()?.to_string();
                Ok(b.borrow().online.borrow().contains(&name))
            })?,
        )?;
    }

    // get_player_by_name(name) — upstream l_object.cpp: the ObjectRef of the
    // online player, nil otherwise (a real l_object.rs ref over the shared
    // ObjectStore; unknown names return nil exactly like upstream).
    {
        let b = bridge.clone();
        core.set(
            "get_player_by_name",
            lua.create_function(move |lua, name: mlua::String| -> mlua::Result<mlua::Value> {
                let name = name.to_str()?.to_string();
                if !b.borrow().online.borrow().contains(&name) {
                    return Ok(mlua::Value::Nil);
                }
                // Backing seed (the engine re-syncs the SAO slice before the
                // next dispatch); players without a known peer start at the
                // origin like an unpositioned SAO.
                {
                    let bb = b.borrow();
                    let mut store = bb.objects.borrow_mut();
                    store
                        .entry(0)
                        .or_insert(luanti_script::cpp_api::l_object::ObjectBacking::player(0, &name));
                }
                // name -> peer resolution for the id; unknown peers fall back
                // to a per-name slot above 10000 (chatcommands only need the
                // ref surface, not the wire id).
                let peer = b
                    .borrow()
                    .players_info
                    .borrow()
                    .get(&name)
                    .map(|(p, _)| *p)
                    .unwrap_or(10000u16 + (name.bytes().map(|c| c as u32).sum::<u32>() % 5000) as u16);
                {
                    let bb = b.borrow();
                    let mut store = bb.objects.borrow_mut();
                    let b2 = store.entry(peer).or_insert_with(|| {
                        luanti_script::cpp_api::l_object::ObjectBacking::player(peer, &name)
                    });
                    b2.kind = luanti_script::cpp_api::l_object::ObjectKind::Player {
                        peer_id: peer,
                        name: name.clone(),
                    };
                }
                let store = b.borrow().objects.clone();
                let t = luanti_script::cpp_api::l_object::make_ref(lua, &store, peer)?;
                Ok(mlua::Value::Table(t))
            })?,
        )?;
    }

    // --- ban surface (l_server.cpp get_ban_list / get_ban_description /
    // ban_player / unban_player_or_ip; the builtin chat.lua /ban /unban
    // commands are built on exactly these) ---
    {
        let b = bridge.clone();
        core.set(
            "get_ban_list",
            lua.create_function(move |_, ()| -> mlua::Result<String> {
                let list = b.borrow().ban.borrow().get_ban_description("");
                Ok(list)
            })?,
        )?;
    }
    {
        let b = bridge.clone();
        core.set(
            "get_ban_description",
            lua.create_function(move |_, ip_or_name: mlua::String| -> mlua::Result<String> {
                let desc = b.borrow().ban.borrow().get_ban_description(ip_or_name.to_str()?.as_ref());
                Ok(desc)
            })?,
        )?;
    }
    {
        let b = bridge.clone();
        core.set(
            "ban_player",
            lua.create_function(move |_, name: mlua::String| -> mlua::Result<bool> {
                let name = name.to_str()?.to_string();
                let info = b.borrow().players_info.borrow().get(&name).cloned();
                let Some((_peer, addr)) = info else {
                    return Ok(false); // no such player
                };
                let bb = b.borrow();
                let mut ban = bb.ban.borrow_mut();
                ban.add(&addr, &name);
                let _ = ban.save();
                // setIpBanned then deny the banned peer(s) — the disconnect
                // rides the engine's next deny check; record the request.
                b.borrow().kick_requests.borrow_mut().push((_peer, addr));
                Ok(true)
            })?,
        )?;
    }
    {
        let b = bridge.clone();
        core.set(
            "unban_player_or_ip",
            lua.create_function(move |_, ip_or_name: mlua::String| -> mlua::Result<bool> {
                let bb = b.borrow();
                let mut ban = bb.ban.borrow_mut();
                ban.remove(ip_or_name.to_str()?.as_ref());
                let _ = ban.save();
                Ok(true)
            })?,
        )?;
    }

    // is_singleplayer() — l_server.cpp: `getServer(L)->isSingleplayer()`.
    {
        let b = bridge.clone();
        core.set(
            "is_singleplayer",
            lua.create_function(move |_, ()| -> mlua::Result<bool> {
                Ok(b.borrow().singleplayer)
            })?,
        )?;
    }

    // get_server_status(...) — l_server.cpp: `getServer(L)->getStatusString()`
    // (`builtin/game/misc.lua` calls it with (player_name, hydrated); the
    // upstream Lua binding reads no parameters, so both are ignored here too).
    {
        let b = bridge.clone();
        core.set(
            "get_server_status",
            lua.create_function(move |_, _args: mlua::MultiValue| -> mlua::Result<String> {
                Ok(b.borrow().get_status_string())
            })?,
        )?;
    }

    // get_password_hash(name, password) — l_util.cpp: SRP verifier with a
    // fresh salt.
    {
        core.set(
            "get_password_hash",
            lua.create_function(move |_, (name, password): (mlua::String, mlua::String)| -> mlua::Result<String> {
                let name = name.to_str()?;
                if name.is_empty() {
                    return Err(mlua::Error::external(luanti_script::ScriptError::new(
                        "User name must be non-empty, use core.sha1 or core.sha256 if you need a generic hash function.\nSee documentation for more details on how to migrate legacy code.",
                    )));
                }
                let mut salt = [0u8; 16];
                OsSecureRand.fill_buf(&mut salt);
                let (_, verifier) = create_salted_verification_key(
                    ALG,
                    NG,
                    name.as_bytes(),
                    password.to_str()?.as_bytes(),
                    Some(&salt),
                    &mut OsSecureRand,
                )
                .map_err(|e| mlua::Error::external(luanti_script::ScriptError::new(format!("{e:?}"))))?;
                Ok(encode_srp_verifier(&verifier, &salt))
            })?,
        )?;
    }

    // core.add_item(pos, item) — recorded omission (item entities are a
    // later wave; the builtin node_dig path must not crash on drops).
    {
        let b = bridge.clone();
        core.set(
            "add_item",
            lua.create_function(move |_, (pos, item): (mlua::Table, mlua::Value)| -> mlua::Result<()> {
                let x = pos.get::<f64>("x").unwrap_or(0.0);
                let y = pos.get::<f64>("y").unwrap_or(0.0);
                let z = pos.get::<f64>("z").unwrap_or(0.0);
                let itemstring = match item {
                    mlua::Value::String(s) => s.to_str()?.to_string(),
                    mlua::Value::Table(t) => {
                        let name = t.get::<String>("name").unwrap_or_default();
                        let count = t.get::<u16>("count").unwrap_or(1);
                        format!("{name} {count}")
                    }
                    _ => String::new(),
                };
                b.borrow_mut().add_items.borrow_mut().push((x, y, z, itemstring));
                Ok(())
            })?,
        )?;
    }

    Ok(())
}

/// Shared check used by the `Server` (`Server::checkPriv`) so the bridge
/// and the packet handlers cannot drift.
pub fn check_priv_in(bridge: &LuaServerBridge, name: &str, priv_name: &str) -> bool {
    bridge.check_priv(name, priv_name)
}

fn entry_to_lua(lua: &mlua::Lua, entry: &AuthEntry) -> mlua::Result<mlua::Value> {
    let table = lua.create_table()?;
    table.raw_set("name", entry.name.as_str())?;
    table.raw_set("password", entry.password.as_str())?;
    let privs = lua.create_table()?;
    for p in &entry.privileges {
        privs.raw_set(p.as_str(), true)?;
    }
    table.raw_set("privileges", privs)?;
    table.raw_set("last_login", entry.last_login)?;
    Ok(mlua::Value::Table(table))
}

/// The inverse of the upstream `readParam<AuthEntry>` table read: the
/// builtin handler passes `{name=, password=, privileges=, last_login=}`.
fn entry_from_lua(table: &mlua::Table) -> mlua::Result<AuthEntry> {
    let mut entry = AuthEntry::default();
    entry.name = table.get::<String>("name").unwrap_or_default();
    entry.password = table.get::<String>("password").unwrap_or_default();
    entry.last_login = table.get::<i64>("last_login").unwrap_or(-1);
    if let Ok(privs) = table.get::<mlua::Table>("privileges") {
        for pair in privs.pairs::<String, bool>() {
            let (name, granted) = pair?;
            if granted {
                entry.privileges.push(name);
            }
        }
        entry.privileges.sort();
    }
    Ok(entry)
}
