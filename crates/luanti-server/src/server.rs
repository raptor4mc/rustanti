// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2013 celeron55, Perttu Ahola <celeron55@gmail.com>
// Copyright (C) 2015 nerzhul, Loic Blot <loic.blot@unix-experience.fr>
//
//! Port of the dedicated `Server` (`src/server.{h,cpp}`): the assembly of
//! the script engine, content registries, server environment, map/auth/
//! player databases, the MTP connection and the packet-handler bridge.
//!
//! The upstream `Server` is single-threaded around `Server::step(dtime)`;
//! this port keeps exactly that shape. All effects the ported
//! TOSERVER_* handlers need are delegated through
//! [`luanti_net::serverhandler::ServerPacketHandlerEnv`] implemented on
//! [`Server`]. Game effects not yet covered by the ported core (outgoing
//! block streaming, media, mod channels, inventory actions over the wire,
//! Lua node/item interact callbacks) are recorded via
//! [`Server::unported`] and documented in `README.md`.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;

use luanti_map::auth_db::{AuthDatabase, AuthDatabaseFiles, AuthDatabaseSqlite3, AuthEntry};
use luanti_map::database::{DatabaseDummy, DatabaseFiles, DatabaseSqlite3, MapDatabase};
use luanti_map::inventory::Inventory;
use luanti_map::map::Map;
use luanti_map::mapblock::GameDef;
use luanti_map::metadata::InventoryHandle;
use luanti_map::nodedef::NodeDefManager;
use luanti_map::player_db::sqlite::PlayerDatabaseSqlite3;
use luanti_map::player_db::{PlayerDatabase, PlayerDatabaseFiles};
use luanti_map::remoteplayer::{RemotePlayer, RemotePlayerChatResult};
use luanti_map::serverenvironment::ServerEnvironment;
use luanti_map::shutdown_state::{ShutdownMessenger, ShutdownState};
use luanti_net::chat::{ChatMessage, ChatMessageType};
use luanti_util::string::{utf8_to_wide, wide_to_utf8};
use luanti_net::connection::{Connection, ConnectionEventType, PEER_ID_INEXISTENT};
use luanti_net::serverhandler::{
    process_data, AuthMechanism, ClientState, ClientStateEvent,
    ActiveObjectView, InventoryAction, InventoryLocation, NodeView, PlayerControlUpdate,
    PointedThing, PointedThingType, SaoUpdate, SaoView, ServerPacketHandlerEnv, SER_FMT_VER_INVALID,
};
use luanti_net::serverpackets::{
    NetworkPacket, ToClientAnnounceMedia, ToClientAuthAccept, ToClientCsmRestrictionFlags,
    ToClientDefBlob, ToClientInventory, ToClientMovement, ToClientMovePlayer,
};
use luanti_script::cpp_api::l_object::{make_ref as make_object_ref, ObjectBacking, ObjectKind};
use luanti_net::socket::Transport;
use luanti_net::auth::encode_srp_verifier;
use luanti_script::builtin_boot::{boot_builtin, BuiltinMode};
use crate::chatcommands;
use crate::interact::NoCheatDig;
use crate::lua_api::{self, LuaServerBridge};
use luanti_script::cpp_api::l_env::EnvScriptIface;
use luanti_script::cpp_api::l_item::ContentRegistries;
use luanti_script::cpp_api::s_base::ScriptApiBase;
use luanti_script::cpp_api::l_inventory::InventoryMgrs;
use luanti_script::script::async_engine::AsyncEngine;
use luanti_script::server::mod_storage::{
    ModStorageDatabaseFiles, ModStorageDatabaseHandle,
};
use luanti_script::server::mods::{install_mod_storage_api, GameSpec, ServerModManager};
use luanti_util::settings::Settings as UtilSettings;
use luanti_util::srp::{
    create_salted_verification_key, OsSecureRand, SrpHashAlgorithm, SrpNgType, SrpVerifier,
    SecureRand as _,
};
use luanti_map::inventory::ItemStack as InvItemStack;
use luanti_map::tool::{get_dig_params, get_tool_range};
use luanti_map::irr_math::{V3f as IrrV3f, V3s16 as IrrV3s16};
use luanti_map::emerge::EmergeManager;
use luanti_map::serveractiveobject::InventoryLocation as MapInventoryLocation;
use luanti_map::serialization::Writer as SerWriter;
use luanti_map::wire::Writer as InvWriter;
use luanti_map::itemdef::ItemDefManagerLike;
use luanti_util::vector::{V3f as NetV3f, V3s16 as NetV3s16};
use std::collections::BTreeSet;

const ALG: SrpHashAlgorithm = SrpHashAlgorithm::Sha256;
const NG: SrpNgType = SrpNgType::Ng2048;

/// `TOCLIENT_CHAT_MESSAGE` (networkprotocol.h; not in the ported
/// ToClientCommand subset).
pub const TOCLIENT_CHAT_MESSAGE: u16 = 0x0D;

/// `TOCLIENT_UPDATE_PLAYER_LIST` (0x56) + `PLAYER_LIST_INIT`.
pub const TOCLIENT_UPDATE_PLAYER_LIST: u16 = 0x56;
pub const PLAYER_LIST_INIT: u8 = 0;

/// `TOCLIENT_ADDNODE` (networkprotocol.h): the prediction-fixup / node
/// update packet (`SendAddNode`).
pub const TOCLIENT_ADDNODE: u16 = 0x21;

/// Assembly failure (message mirrors the upstream abort() messages where
/// applicable).
#[derive(Debug, Clone)]
pub struct ServerError(pub String);

/* ---------------------------------------------------------------------- */
/* GameDef + ContentRegistries over one shared manager set                 */
/* ---------------------------------------------------------------------- */

/// The real content registries of the server (`IWritableItemDefManager` +
/// `IWritableNodeDefManager` + `IWritableCraftDefManager`), implementing
/// both the script-side [`ContentRegistries`] and the map-side
/// [`GameDef`] so the Lua registrations and the Map share one set of
/// managers (upstream: one `Server` implements both via `ServerEnvironment`).
#[derive(Default)]
pub struct ServerGameDef {
    pub itemdef: luanti_map::itemdef::ItemDefManager,
    pub nodedef: NodeDefManager,
    pub craftdef: luanti_map::craftdef::CraftDefManager,
}

impl ContentRegistries for ServerGameDef {
    fn register_item(&mut self, def: &luanti_map::itemdef::ItemDefinition) {
        self.itemdef.register_item(def);
    }

    fn register_node(
        &mut self,
        features: &luanti_map::nodedef::ContentFeatures,
    ) -> luanti_script::ScriptResult<luanti_map::mapnode::ContentT> {
        let id = self.nodedef.set(&features.name, features.clone());
        Ok(id)
    }

    fn unregister_item(&mut self, name: &str) {
        if self.itemdef.get(name).type_ == luanti_map::itemdef::ItemType::Node {
            self.nodedef.remove_node(name);
        }
        self.itemdef.unregister_item(name);
    }

    fn register_alias(&mut self, name: &str, convert_to: &str) {
        self.itemdef.register_alias(name, convert_to);
    }

    fn register_craft(&mut self, def: luanti_map::craftdef::CraftDefinition) {
        self.craftdef.register_craft(def, &self.itemdef);
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }

    fn item_def(&self) -> Option<&luanti_map::itemdef::ItemDefManager> {
        Some(&self.itemdef)
    }

    fn node_id(&self, name: &str) -> Option<luanti_map::mapnode::ContentT> {
        // NodeDefManager is not alias-aware until mod-load time (upstream
        // get_content_id quirk); the reserved contents may never have been
        // set() through the writable API, so resolve them like upstream.
        let alias = self.itemdef.get_alias(name);
        for candidate in [name, alias.as_str()] {
            if let Some(id) = self.nodedef.get_id(candidate) {
                return Some(id);
            }
            match candidate {
                "ignore" => return Some(luanti_map::mapnode::CONTENT_IGNORE),
                "air" => return Some(luanti_map::mapnode::CONTENT_AIR),
                "unknown" => return Some(luanti_map::mapnode::CONTENT_UNKNOWN),
                _ => {}
            }
        }
        None
    }

    fn node_name(&self, id: luanti_map::mapnode::ContentT) -> Option<String> {
        Some(self.nodedef.get(id).name.clone())
    }
}

impl GameDef for ServerGameDef {
    fn ndef(&self) -> &NodeDefManager {
        &self.nodedef
    }

    fn ndef_mut(&mut self) -> &mut NodeDefManager {
        &mut self.nodedef
    }

    fn new_inventory(&self) -> Box<dyn InventoryHandle> {
        Box::new(Inventory::new())
    }

    fn is_client(&self) -> bool {
        false
    }
}

/* ---------------------------------------------------------------------- */
/* Script <-> environment bridges                                          */
/* ---------------------------------------------------------------------- */

/// `EnvScriptIface` impl connecting the Lua surface (`core.set_node`,
/// `core.get_node`, `core.get_time_of_day`, ...) to the real
/// [`ServerEnvironment`], exactly the upstream `ScriptApiEnv` -> `Server` ->
/// `ServerEnvironment` path.
pub struct EnvBridge {
    pub env: Rc<RefCell<ServerEnvironment>>,
}

impl EnvScriptIface for EnvBridge {
    fn set_node(&mut self, pos: IrrV3s16, n: luanti_map::mapnode::MapNode) -> bool {
        let mut env = self.env.borrow_mut();
        env.get_map().set_node(pos, n).is_ok()
    }

    /// Upstream `swapNode` skips the light update; the ported Map has one
    /// write path, so swap and set share `Map::set_node` (documented).
    fn swap_node(&mut self, pos: IrrV3s16, n: luanti_map::mapnode::MapNode) -> bool {
        let mut env = self.env.borrow_mut();
        env.get_map().set_node(pos, n).is_ok()
    }

    fn remove_node(&mut self, pos: IrrV3s16) -> bool {
        let mut env = self.env.borrow_mut();
        let mut updated: BTreeSet<IrrV3s16> = BTreeSet::new();
        env.get_map().remove_node_and_update(pos, &mut updated).is_ok()
    }

    fn get_node(&mut self, pos: IrrV3s16) -> (luanti_map::mapnode::MapNode, bool) {
        let mut env = self.env.borrow_mut();
        env.get_map().get_node(pos)
    }

    fn get_time_of_day(&self) -> u32 {
        self.env.borrow().get_time_of_day()
    }
}

/// `ServerEnvironmentScript` hooks the environment calls back into
/// (`luaentity_*`, object references). The Lua dispatch runs through a
/// [`ScriptCtx`] injected once the script engine exists (upstream: the
/// `ScriptApiBase::getServer(L)` back-pointer); without one the hooks are
/// recorded so tests can observe the environment's calls.
#[derive(Default, Clone)]
pub struct ScriptBridge {
    pub recorded: std::cell::RefCell<Vec<String>>,
    /// Lua callback errors are surfaced here (upstream: `ModError` /
    /// `scriptError` logging through the server error stream); the server
    /// drains them into its warning list each step.
    pub warnings: Rc<std::cell::RefCell<Vec<String>>>,
    pub ctx: Rc<RefCell<Option<ScriptCtx>>>,
}

/// The Lua half of the script hooks (`ctx` above).
#[derive(Clone)]
pub struct ScriptCtx {
    /// Handle to the booted builtin state.
    pub lua: mlua::Lua,
    /// The ObjectRef backing map shared with every ref table.
    pub store: luanti_script::cpp_api::l_object::ObjectStore,
}

impl ScriptBridge {
    /// Surface a Lua callback error (upstream: `scriptError` logging); the
    /// server drains these into its warning list each step.
    fn warn_lua(&self, message: &str) {
        self.warnings.borrow_mut().push(message.to_string());
    }
}

impl ScriptCtx {
    /// `_G.__luanti_entity_instances[id]` — the per-object luaentity table
    /// installed by `luaentity_Add`.
    fn entity_instance(&self, id: u16) -> Option<mlua::Table> {
        let instances: Option<mlua::Table> = self
            .lua
            .globals()
            .raw_get("__luanti_entity_instances")
            .ok();
        let instances = instances?;
        instances.raw_get::<mlua::Table>(id as i64).ok()
    }

    fn object_ref(&self, id: u16) -> mlua::Value {
        match luanti_script::cpp_api::l_object::make_ref(&self.lua, &self.store, id) {
            Ok(t) => mlua::Value::Table(t),
            Err(_) => mlua::Value::Nil,
        }
    }
}

fn toolcaps_value(lua: &mlua::Lua, tc: &luanti_map::tool::ToolCapabilities) -> mlua::Result<mlua::Table> {
    let t = lua.create_table()?;
    t.raw_set("full_punch_interval", tc.full_punch_interval as f64)?;
    t.raw_set("max_drop_level", tc.max_drop_level)?;
    let dg = lua.create_table()?;
    for (name, rating) in &tc.damage_groups {
        dg.raw_set(name.clone(), *rating as i64)?;
    }
    t.raw_set("damage_groups", dg)?;
    Ok(t)
}

impl luanti_map::serveractiveobject::ServerEnvironmentScript for ScriptBridge {
    fn add_object_reference(&mut self, id: u16) {
        self.recorded.borrow_mut().push(format!("add_object_reference({id})"));
    }
    fn remove_object_reference(&mut self, id: u16) {
        self.recorded.borrow_mut().push(format!("remove_object_reference({id})"));
    }

    /// `luaentity_Add` (ScriptApiEntity): resolve
    /// `core.registered_entities[name]`, install the per-object luaentity
    /// instance table and the ObjectStore backing; `false` = unregistered
    /// (upstream leaves `m_registered = false`, and the SAO deletes such
    /// entities on punch).
    fn luaentity_add(&mut self, id: u16, name: &str) -> bool {
        self.recorded.borrow_mut().push(format!("luaentity_add({id},{name})"));
        let Some(ctx) = self.ctx.borrow().as_ref().cloned() else {
            return false;
        };
        let def: Option<mlua::Table> = {
            let core: Option<mlua::Table> = ctx.lua.globals().raw_get("core").ok();
            let reg: Option<mlua::Table> = core.and_then(|c| c.raw_get("registered_entities").ok());
            reg.and_then(|r| r.raw_get(name).ok())
        };
        let Some(def) = def else {
            return false;
        };
        // Per-object instance table delegating to the definition (upstream:
        // a copy of the definition table per entity object).
        let inst = match ctx.lua.create_table() {
            Ok(t) => t,
            Err(_) => return false,
        };
        let mt = match ctx.lua.create_table() {
            Ok(mt) => mt,
            Err(_) => return false,
        };
        if mt.raw_set("__index", def).is_err() {
            return false;
        }
        inst.set_metatable(Some(mt));
        let instances: Option<mlua::Table> = ctx
            .lua
            .globals()
            .raw_get("__luanti_entity_instances")
            .ok()
            .or_else(|| ctx.lua.create_table().ok());
        if let Some(instances) = instances {
            let _ = ctx.lua.globals().raw_set("__luanti_entity_instances", instances.clone());
            let _ = instances.raw_set(id as i64, inst);
        }
        ctx.store
            .borrow_mut()
            .insert(id, luanti_script::cpp_api::l_object::ObjectBacking::entity(id, name, true));
        true
    }

    /// `luaentity_GetProperties` — properties readback from Lua is not
    /// ported yet; the SAO stack falls back to the upstream defaults.
    fn luaentity_get_properties(
        &mut self,
        id: u16,
        name: &str,
    ) -> Option<luanti_map::object_properties::ObjectProperties> {
        self.recorded.borrow_mut().push(format!("luaentity_get_properties({id},{name})"));
        None
    }

    /// `luaentity_Activate`: `entity:on_activate(staticdata, dtime_s)`.
    fn luaentity_activate(&mut self, id: u16, staticdata: &str, dtime_s: u32) {
        let Some(ctx) = self.ctx.borrow().as_ref().cloned() else { return };
        let Some(inst) = ctx.entity_instance(id) else { return };
        let cb: Option<mlua::Function> = inst.get("on_activate").ok();
        let Some(cb) = cb else { return };
        let ref_value = ctx.object_ref(id);
        let res: mlua::Result<()> = cb.call((
            mlua::Value::Table(inst),
            ref_value,
            staticdata.to_string(),
            dtime_s as f64,
        ));
        if let Err(e) = res {
            self.warn_lua(&format!("luaentity on_activate callback failed: {e}"));
        }
    }

    /// `luaentity_GetStaticdata`: `entity:get_staticdata()`.
    fn luaentity_get_staticdata(&mut self, id: u16) -> Option<String> {
        let ctx = self.ctx.borrow().as_ref().cloned()?;
        let inst = ctx.entity_instance(id)?;
        let cb: mlua::Function = inst.get("get_staticdata").ok()?;
        let ref_value = ctx.object_ref(id);
        let ret: mlua::Result<Option<mlua::String>> = cb.call((mlua::Value::Table(inst), ref_value));
        match ret {
            Ok(Some(s)) => Some(s.to_str().map(|s| s.to_string()).unwrap_or_default()),
            _ => None,
        }
    }

    /// `luaentity_Step`: `entity:on_step(dtime)`; the collision-move result
    /// path is not ported yet, so always `false`.
    fn luaentity_step(&mut self, id: u16, dtime: f32) -> bool {
        let Some(ctx) = self.ctx.borrow().as_ref().cloned() else { return false };
        let Some(inst) = ctx.entity_instance(id) else { return false };
        let cb: Option<mlua::Function> = inst.get("on_step").ok();
        if let Some(cb) = cb {
            let ref_value = ctx.object_ref(id);
            let res: mlua::Result<()> =
                cb.call((mlua::Value::Table(inst), ref_value, dtime as f64));
            if let Err(e) = res {
                self.warn_lua(&format!("luaentity on_step callback failed: {e}"));
            }
        }
        false
    }

    /// `luaentity_Punch`: `entity:on_punch(puncher, time_from_last_punch,
    /// tool_capabilities, dir, damage)`; returns whether Lua handled the
    /// damage (`damage_handled`).
    fn luaentity_punch(
        &mut self,
        id: u16,
        puncher: Option<u16>,
        time_from_last_punch: f32,
        toolcap: &luanti_map::tool::ToolCapabilities,
        dir: luanti_map::irr_math::V3f,
        damage: i32,
    ) -> bool {
        let Some(ctx) = self.ctx.borrow().as_ref().cloned() else { return false };
        let Some(inst) = ctx.entity_instance(id) else { return false };
        let cb: Option<mlua::Function> = inst.get("on_punch").ok();
        let Some(cb) = cb else { return false };
        let Ok(toolcaps) = toolcaps_value(&ctx.lua, toolcap) else { return false };
        let dir_t: mlua::Table = match (|| -> mlua::Result<mlua::Table> {
            let t = ctx.lua.create_table()?;
            t.raw_set("x", dir.x as f64)?;
            t.raw_set("y", dir.y as f64)?;
            t.raw_set("z", dir.z as f64)?;
            Ok(t)
        })() {
            Ok(t) => t,
            Err(_) => return false,
        };
        let puncher_ref = puncher.map(|p| ctx.object_ref(p)).unwrap_or(mlua::Value::Nil);
        let ret: mlua::Result<bool> = cb.call((
            mlua::Value::Table(inst),
            puncher_ref,
            time_from_last_punch as f64,
            mlua::Value::Table(toolcaps),
            mlua::Value::Table(dir_t),
            damage,
        ));
        match ret {
            Ok(v) => v,
            Err(e) => {
                self.warn_lua(&format!("luaentity on_punch callback failed: {e}"));
                false
            }
        }
    }

    /// `luaentity_Rightclick`: `entity:on_rightclick(clicker)`.
    fn luaentity_rightclick(&mut self, id: u16, clicker: Option<u16>) {
        let Some(ctx) = self.ctx.borrow().as_ref().cloned() else { return };
        let Some(inst) = ctx.entity_instance(id) else { return };
        let cb: Option<mlua::Function> = inst.get("on_rightclick").ok();
        let Some(cb) = cb else { return };
        let clicker_ref = clicker.map(|c| ctx.object_ref(c)).unwrap_or(mlua::Value::Nil);
        let res: mlua::Result<()> = cb.call((mlua::Value::Table(inst), clicker_ref));
        if let Err(e) = res {
            self.warn_lua(&format!("luaentity on_rightclick callback failed: {e}"));
        }
    }

    /// `luaentity_OnDeath`: `entity:on_death(killer)`.
    fn luaentity_on_death(&mut self, id: u16, killer: Option<u16>) {
        let Some(ctx) = self.ctx.borrow().as_ref().cloned() else { return };
        let Some(inst) = ctx.entity_instance(id) else { return };
        let cb: Option<mlua::Function> = inst.get("on_death").ok();
        let Some(cb) = cb else { return };
        let killer_ref = killer.map(|k| ctx.object_ref(k)).unwrap_or(mlua::Value::Nil);
        let res: mlua::Result<()> = cb.call((mlua::Value::Table(inst), killer_ref));
        if let Err(e) = res {
            self.warn_lua(&format!("luaentity on_death callback failed: {e}"));
        }
    }

    /// `luaentity_Remove`: drop the instance table and backing.
    fn luaentity_remove(&mut self, id: u16) {
        self.recorded.borrow_mut().push(format!("luaentity_remove({id})"));
        let Some(ctx) = self.ctx.borrow().as_ref().cloned() else { return };
        if let Some(instances) = ctx
            .lua
            .globals()
            .raw_get::<Option<mlua::Table>>("__luanti_entity_instances")
            .ok()
            .flatten()
        {
            let _ = instances.raw_set(id as i64, mlua::Value::Nil);
        }
        ctx.store.borrow_mut().remove(&id);
    }
}

/* ---------------------------------------------------------------------- */
/* RemoteClient (clientiface.h, the fields the handlers need)              */
/* ---------------------------------------------------------------------- */

/// `RemoteClient` (server/clientiface.h), the slice of state the ported
/// packet handlers touch.
#[derive(Debug, Clone)]
pub struct RemoteClient {
    pub name: String,
    pub state: ClientState,
    /// `serialization_version` (invalid until Hello negotiation)
    pub ser_ver: u8,
    /// `pending_serialization_version`
    pub pending_ser_ver: u8,
    pub net_proto: u16,
    pub allowed_auth_mechs: u32,
    pub chosen_mech: u32,
    pub enc_pwd: String,
    pub create_player_on_auth_success: bool,
    pub addr_s: String,
    pub lang: String,
    pub srp_auth: Option<SrpVerifier>,
    pub time_from_building: f32,
    /// Block-send bookkeeping (upstream `RemoteClient` `m_blocks_sent` /
    /// `m_blocks_sending` / scan state; see `emerge_client.rs`).
    pub block_send: crate::emerge_client::BlockSendState,
    /// client version info (set on TOSERVER_CLIENT_READY)
    pub version_major: u8,
    pub version_minor: u8,
    pub version_patch: u8,
    pub full_version: String,
}

impl RemoteClient {
    pub fn new(addr_s: &str) -> Self {
        RemoteClient {
            name: String::new(),
            state: ClientState::Created,
            ser_ver: SER_FMT_VER_INVALID,
            pending_ser_ver: SER_FMT_VER_INVALID,
            net_proto: 0,
            allowed_auth_mechs: 0,
            chosen_mech: 0,
            enc_pwd: String::new(),
            create_player_on_auth_success: false,
            addr_s: addr_s.to_string(),
            lang: String::new(),
            srp_auth: None,
            time_from_building: 0.0,
            block_send: crate::emerge_client::BlockSendState::new(),
            version_major: 0,
            version_minor: 0,
            version_patch: 0,
            full_version: String::new(),
        }
    }
}

/* ---------------------------------------------------------------------- */
/* Server                                                                  */
/* ---------------------------------------------------------------------- */

/// The assembled dedicated server over a [`Transport`] (real UDP in the
/// binary, loopback in tests).
pub struct Server<T: Transport> {
    pub config: crate::config::ServerConfig,
    /// Merged settings: defaults + minetest.conf + world.mt.
    pub settings: UtilSettings,
    /// Booted builtin state (`INIT = "game"`) with mods loaded.
    pub base: ScriptApiBase,
    /// `ServerModManager` over the world's game + world + addon mods.
    pub manager: ServerModManager,
    /// The shared content registries.
    pub registries: Rc<RefCell<ServerGameDef>>,
    /// The dedicated server environment over the map.
    pub env: Rc<RefCell<ServerEnvironment>>,
    /// The MTP connection (server side).
    pub conn: Connection<T>,
    /// Map database backend selected from `world.mt backend`.
    pub map_db: Box<dyn MapDatabase>,
    /// Auth database backend (`auth_backend` setting).
    pub auth_db: Rc<RefCell<dyn AuthDatabase>>,
    /// Player database backend (`player_backend` setting).
    pub player_db: Rc<RefCell<dyn PlayerDatabase>>,
    /// Mod storage files backend (`mod_storage_backend` setting).
    pub mod_storage: ModStorageDatabaseHandle,
    /// Connected clients by peer id.
    pub clients: HashMap<u16, RemoteClient>,
    /// In-game players by name.
    pub players: HashMap<String, RemotePlayer>,
    /// Shutdown state machine.
    pub shutdown: ShutdownState,
    /// Non-fatal warnings (also printed).
    pub warnings: Vec<String>,
    /// Upstream paths not ported in this wave (see README).
    pub unported: Vec<String>,
    /// Accumulated uptime (seconds, from `step` dtime sums).
    pub uptime: f32,
    /// Async job engine (builtin/async workers).
    pub async_engine: Rc<RefCell<AsyncEngine>>,
    /// The emerge queue (upstream `m_emerge`; block streaming requests
    /// absent blocks into it and `step` drives the single-threaded
    /// emerge pipeline).
    pub emerge: EmergeManager,
    /// `m_time_of_day_send_timer` (TOCLIENT_TIME_OF_DAY every 5s).
    pub time_of_day_send_timer: f32,
    /// Log of block sends ((peer_id, block pos)) for tests/inspection.
    pub sent_block_log: Vec<(u16, NetV3s16)>,
    /// The `getServer(L)` bridge for the installed server Lua API
    /// (auth, chat sinks, effective privs; see `lua_api.rs`).
    pub bridge: Rc<RefCell<LuaServerBridge>>,
    /// Peer ids whose TOSERVER_CLIENT_READY was handled (state → Active).
    pub clients_ready: Vec<u16>,
    /// Media names requested by clients (unknown with the empty media set).
    pub media_unknown_requests: Vec<String>,
    /// Player names whose join fired (upstream `on_joinplayer`; the script
    /// callback fires from `on_client_ready` with the player ObjectRef and
    /// the stored last-login timestamp).
    pub on_joinplayer_log: Vec<String>,
    /// Per-player dig-anticheat state (upstream `PlayerSAO` `LagPool` +
    /// `m_nocheat_dig_*`; see `interact.rs`).
    pub nocheat: HashMap<String, NoCheatDig>,
    /// Per-player wielded hotbar index (upstream `RemotePlayer::setWieldIndex`).
    pub wield_index: HashMap<String, u16>,
    /// The ObjectRef backing map shared with the Lua refs (`l_object.rs`).
    pub objects: luanti_script::cpp_api::l_object::ObjectStore,
    /// Script-context handle injected into the environment's
    /// [`ScriptBridge`] once the builtin state exists.
    pub script_ctx: Rc<RefCell<Option<ScriptCtx>>>,
    /// Shared sink the script bridge records callback errors into (drained
    /// into `warnings` each step).
    pub script_warnings: Rc<std::cell::RefCell<Vec<String>>>,
    /// The ban manager (`Server::m_banmanager`, `ipban.txt`).
    pub ban: Rc<RefCell<luanti_map::ban::BanManager>>,
    /// `PlayerSAO::m_time_from_last_punch` slice: seconds since the last
    /// punch per player (reset to 0 by `punch_object`).
    pub time_from_last_punch: HashMap<String, f32>,
    /// Applied ObjectRef events (set_hp / velocity / wielded writes) for
    /// tests and logging.
    pub ref_events: Vec<(u16, String)>,
    /// The env-registered `PlayerSAO` per peer (active object id == peer
    /// id); Lua refs write through these (upstream the ref holds the SAO).
    pub player_saos: HashMap<u16, Rc<RefCell<crate::player::PlayerSaoObject>>>,
}

/// `ItemStack::getItemString` (inventory.cpp): `name [count [wear]]`,
/// count/wear parts only when they differ from the defaults.
pub(crate) fn itemstack_itemstring(stack: &InvItemStack) -> String {
    let mut s = stack.name.clone();
    if stack.wear != 0 || stack.count != 1 {
        s.push_str(&format!(" {}", stack.count));
    }
    if stack.wear != 0 {
        s.push_str(&format!(" {}", stack.wear));
    }
    s
}

impl<T: Transport> Server<T> {
    /// `Server::Server`: boot the script engine, load the world's mods,
    /// create the environment over the configured map backend and open
    /// the connection.
    pub fn new(
        config: crate::config::ServerConfig,
        transport: T,
    ) -> Result<Server<T>, ServerError> {
        let world = config.world_path.clone();
        let settings = config.build_settings();
        let builtin = config.builtin_dir();
        if !builtin.is_dir() {
            return Err(ServerError(format!(
                "builtin directory not found at {} (use --builtin-path or LUANTI_BUILTIN_DIR)",
                builtin.display()
            )));
        }

        // Shared registries (script + map).
        let registries: Rc<RefCell<ServerGameDef>> = Rc::default();

        // ObjectRef backing map + script-hook context (injected once the
        // Lua state exists below) and the ban manager (`Server::m_banmanager`).
        let objects = Rc::new(RefCell::new(std::collections::BTreeMap::new()));
        let script_ctx: Rc<RefCell<Option<ScriptCtx>>> = Rc::new(RefCell::new(None));
        let script_warnings: Rc<std::cell::RefCell<Vec<String>>> = Rc::default();
        let ban_path = world.join("ipban.txt");
        let ban = Rc::new(RefCell::new(luanti_map::ban::BanManager::new(
            &ban_path.to_string_lossy(),
        )));

        // Map + environment (script hooks record-only until the entity wave).
        let gamedef: Rc<RefCell<dyn GameDef>> = registries.clone();
        let map = Map::new(gamedef);
        let active_block_mgmt = settings.get_float_no_ex("active_block_mgmt_interval").unwrap_or(2.0);
        let abm_interval = settings.get_float_no_ex("abm_interval").unwrap_or(1.0);
        let nodetimer_interval = settings.get_float_no_ex("nodetimer_interval").unwrap_or(0.2);
        let env = Rc::new(RefCell::new(ServerEnvironment::new(
            map,
            Box::new(ScriptBridge {
                recorded: RefCell::default(),
                warnings: script_warnings.clone(),
                ctx: script_ctx.clone(),
            }),
            active_block_mgmt,
            abm_interval,
            nodetimer_interval,
        )));

        // Auth backend early: the Lua server API installed below resolves
        // privileges through it (`getServer(L)` bridge).
        let auth_backend = settings.get_no_ex("auth_backend").unwrap_or_else(|| "files".into());
        let auth_db: Rc<RefCell<dyn AuthDatabase>> = match auth_backend.as_str() {
            "sqlite3" => {
                let db = AuthDatabaseSqlite3::new(&world)
                    .map_err(|e| ServerError(format!("auth db open failed: {e}")))?;
                Rc::new(RefCell::new(db))
            }
            _ => Rc::new(RefCell::new(AuthDatabaseFiles::new(&world))),
        };

        // The engine-side Lua API bridge (chat sink, privs, core_auth).
        let bridge = Rc::new(RefCell::new(LuaServerBridge {
            auth_db: auth_db.clone(),
            admin: settings.get_no_ex("name"),
            default_privs: settings
                .get_no_ex("default_privs")
                .unwrap_or_else(|| "interact, shout".to_string()),
            online: RefCell::new(Vec::new()),
            add_items: RefCell::new(Vec::new()),
            chat_outbox: RefCell::new(Vec::new()),
            objects: objects.clone(),
            ban: ban.clone(),
            players_info: RefCell::new(HashMap::new()),
            kick_requests: RefCell::new(Vec::new()),
            singleplayer: settings
                .get_no_ex("singleplayer")
                .map(|s| s == "true" || s == "1")
                .unwrap_or(false),
            status_game: RefCell::new(String::new()),
            uptime_secs: RefCell::new(0),
            motd: RefCell::new(settings.get_no_ex("motd").unwrap_or_default()),
            max_lag: RefCell::new(0.1),
        }));

        // Script engine.
        let base = ScriptApiBase::new_with_registries(
            builtin.clone(),
            world.clone(),
            registries.clone(),
        )
        .map_err(|e| ServerError(format!("script engine init failed: {}", e.message)))?;
        base.set_env_iface(Rc::new(RefCell::new(EnvBridge { env: env.clone() })));

        // Mod storage backend (world.mt mod_storage_backend; files ported,
        // sqlite3 falls back to files with a warning).
        let storage_backend = settings.get_no_ex("mod_storage_backend").unwrap_or_default();
        if storage_backend == "sqlite3" {
            // documented below via warnings
        }
        let mod_storage: ModStorageDatabaseHandle =
            Rc::new(RefCell::new(ModStorageDatabaseFiles::new(&world)));

        // Mod storage API must exist before builtin boot wraps it.
        install_mod_storage_api(&base, mod_storage.clone())
            .map_err(|e| ServerError(format!("mod storage install failed: {}", e.message)))?;

        // core_auth must exist before boot: `builtin/game/auth.lua` captures
        // `local core_auth = core.auth` at load time and the builtin
        // on_joinplayer chain records the last login through it (upstream
        // registers the Lua API before the builtin scripts run).
        lua_api::install_auth(&base, bridge.clone())
            .map_err(|e| ServerError(format!("auth lua api install failed: {}", e.message)))?;

        // Boot builtin (INIT = "game").
        boot_builtin(&base, &builtin, BuiltinMode::Game)
            .map_err(|e| ServerError(format!("builtin boot failed: {}", e.message)))?;

        // Engine-side server API (chat sinks, effective privs, core_auth,
        // get_password_hash, add_item recording). Installed after the game
        // chain so the builtin overrides of the register_* surface are in
        // place, like upstream's ModApiServer registration order.
        lua_api::install(&base, bridge.clone())
            .map_err(|e| ServerError(format!("server lua api install failed: {}", e.message)))?;

        // Async engine (builtin/async workers).
        let async_engine = Rc::new(RefCell::new(AsyncEngine::new(&builtin)));
        luanti_script::script::async_engine::install(async_engine.clone(), &base)
            .map_err(|e| ServerError(format!("async engine install failed: {}", e.message)))?;

        // Game spec + mod loading (world/../games/<id>/mods, then the
        // share dir games/).
        let gameid = config.effective_gameid(&settings);
        let games_root = resolve_games_root(&world, &builtin);
        let mut gamespec = GameSpec::default();
        gamespec.id = gameid;
        gamespec.gamemods_path = games_root
            .join(&gamespec.id)
            .join("mods")
            .to_string_lossy()
            .to_string();
        let mut addon_paths: Vec<(String, String)> = Vec::new();
        let addons = world.parent().map(|p| p.join("mods"));
        if let Some(addons) = addons {
            if addons.is_dir() {
                addon_paths.push(("mods".to_string(), addons.to_string_lossy().to_string()));
            }
        }
        gamespec.addon_mods_paths = addon_paths;

        // Status-line game name (upstream: `m_gamespec.title` if set, else
        // the id; the port's GameSpec carries the id) for
        // `core.get_server_status` / `getStatusString`.
        bridge.borrow_mut().status_game.replace(gamespec.id.clone());

        if !Path::new(&gamespec.gamemods_path).is_dir() {
            return Err(ServerError(format!(
                "game \"{}\" not found: no mods directory at {}",
                gamespec.id, gamespec.gamemods_path
            )));
        }
        let manager = ServerModManager::new(&world, &gamespec)
            .map_err(|e| ServerError(format!("mod configuration failed: {}", e.0)))?;
        manager
            .load_mods(&base, &settings)
            .map_err(|e| ServerError(format!("mod load failed: {}", e.message)))?;

        // Map database backend (world.mt backend).
        let backend = crate::config::map_backend_from_settings(&settings);
        let map_db: Box<dyn MapDatabase> = match backend {
            crate::config::MapBackend::Sqlite3 => Box::new(DatabaseSqlite3::new(&world)),
            crate::config::MapBackend::Dummy => Box::new(DatabaseDummy::default()),
            crate::config::MapBackend::Files => Box::new(DatabaseFiles::new(&world)),
        };

        // Player + auth backends (player_backend setting; auth moved above).
        let player_backend = settings.get_no_ex("player_backend").unwrap_or_else(|| "files".into());
        let player_db: Rc<RefCell<dyn PlayerDatabase>> = match player_backend.as_str() {
            "sqlite3" => {
                let db = PlayerDatabaseSqlite3::new(&world)
                    .map_err(|e| ServerError(format!("player db open failed: {e}")))?;
                Rc::new(RefCell::new(db))
            }
            _ => Rc::new(RefCell::new(PlayerDatabaseFiles::new(&world))),
        };

        // Initial time of day (world_start_time).
        let tod = settings.get_u16_no_ex("world_start_time").unwrap_or(6125) as u32;
        env.borrow_mut().set_time_of_day(tod);

        let conn = Connection::new(transport, 1500, 30.0, true);

        let emerge = {
            let ql_total = settings.get_u32_no_ex("emerge_queue_limit_total").unwrap_or(1440);
            let ql_disk = settings.get_u32_no_ex("emerge_queue_limit_diskonly").unwrap_or(1440);
            let ql_gen = settings.get_u32_no_ex("emerge_queue_limit_generate").unwrap_or(250);
            EmergeManager::new(ql_total, ql_disk, ql_gen)
        };
        let mut server = Server {
            config,
            settings,
            base,
            manager,
            registries,
            env,
            conn,
            map_db,
            auth_db,
            player_db,
            mod_storage,
            clients: HashMap::new(),
            players: HashMap::new(),
            shutdown: ShutdownState::new(),
            warnings: Vec::new(),
            unported: Vec::new(),
            uptime: 0.0,
            async_engine,
            emerge,
            time_of_day_send_timer: 0.0,
            sent_block_log: Vec::new(),
            bridge,
            nocheat: HashMap::new(),
            wield_index: HashMap::new(),
            objects,
            script_ctx: script_ctx.clone(),
            script_warnings: script_warnings.clone(),
            ban,
            time_from_last_punch: HashMap::new(),
            ref_events: Vec::new(),
            player_saos: HashMap::new(),
            clients_ready: Vec::new(),
            media_unknown_requests: Vec::new(),
            on_joinplayer_log: Vec::new(),
        };
        // Inject the script-hook context (upstream: the getServer(L)
        // back-pointer resolves once ScriptApiBase owns the Lua state).
        {
            let ctx = ScriptCtx {
                lua: server.base.lua().clone(),
                store: server.objects.clone(),
            };
            *script_ctx.borrow_mut() = Some(ctx);
        }
        if storage_backend == "sqlite3" {
            server.warn(
                "mod_storage_backend sqlite3 is not ported yet; falling back to files",
            );
        }
        Ok(server)
    }

    /// `Server::step(dtime)`: connection receive -> dispatch, script
    /// globalsteps, environment step, async jobs, shutdown tick.
    pub fn step(&mut self, dtime: f32) -> Result<(), ServerError> {
        self.base.clock().borrow_mut().step(dtime as f64);
        self.uptime += dtime;

        // Connection: pump the MTP state machine and drain events.
        self.conn.step(dtime);
        let mut events = Vec::new();
        while let Some(ev) = self.conn.wait_event() {
            events.push(ev);
        }
        for ev in events {
            match ev.type_ {
                ConnectionEventType::PeerAdded => {
                    let addr_s = address_string(&ev.address);
                    self.clients.insert(ev.peer_id, RemoteClient::new(&addr_s));
                }
                ConnectionEventType::DataReceived => {
                    let pkt = NetworkPacket::put_raw_packet(&ev.data, ev.peer_id)
                        .map_err(|e| ServerError(format!("bad packet: {e}")))?;
                    // Command 0 is the connection dummy packet: ignored
                    // at the application layer like upstream servers.
                    if pkt.get_command() == 0 {
                        continue;
                    }
                    if let Err(e) = process_data(self, &pkt) {
                        self.warn(&format!("packet handling failed: {e}"));
                    }
                }
                ConnectionEventType::PeerRemoved => {
                    self.on_peer_removed(ev.peer_id);
                }
                _ => {}
            }
        }

        // setIpBanned -> denyIfBanned on the banned peers
        // (upstream Server::setIpBanned loops the clients).
        let kicks: Vec<(u16, String)> =
            std::mem::take(&mut self.bridge.borrow_mut().kick_requests.borrow_mut());
        for (peer, _addr) in kicks {
            if self.clients.contains_key(&peer) {
                // `denyIfBanned` supplies the upstream ban message ("Your IP
                // is banned. Banned name was <name>") for the kicked peer.
                let ban_msg = self.deny_if_banned(peer);
                let _ = luanti_net::serverhandler::deny_access(
                    self,
                    peer,
                    luanti_net::serverhandler::AccessDeniedCode::CustomString,
                    ban_msg.as_deref(),
                );
            }
        }

        // PlayerSAO::step: `m_time_from_last_punch += dtime` (slice).
        for (name, t) in self.time_from_last_punch.iter_mut() {
            if let Some(player) = self.players.get(name) {
                if let Some(sao) = &player.sao {
                    if sao.hp > 0 {
                        *t += dtime;
                    }
                }
            }
        }

        // Script globalsteps (upstream ScriptApiEnv::environment_step).
        self.run_globalsteps(dtime)?;

        // Environment step (ABMs, LBMs, timers, active blocks).
        self.env.borrow_mut().step(dtime);

        // Emerge pipeline (upstream EmergeThread::run — single-threaded
        // here): drain pending queue items, loading blocks from the map
        // database. Loaded blocks are picked up by SendBlocks next step.
        while self.emerge.get_queue_size() > 0 {
            let map_db = &mut self.map_db;
            let mut env_ref = self.env.borrow_mut();
            let map = env_ref.get_map();
            let mut load = |pos: IrrV3s16, buf: &mut Vec<u8>| {
                map_db.load_block(pos, buf);
            };
            crate::emerge_client::process_emerge_one(&mut self.emerge, map, &mut load);
            drop(env_ref);
        }

        // `Server::SendBlocks(dtime)` (upstream Server::step line ~680).
        self.send_blocks(dtime);

        // `Server::SendTimeOfDay` every `time_send_interval` (5.0s) to all
        // clients (upstream Server::step).
        self.time_of_day_send_timer -= dtime;
        if self.time_of_day_send_timer < 0.0 {
            self.time_of_day_send_timer = 5.0;
            let tod = self.env.borrow().get_time_of_day() as u16;
            let time_speed = self.settings.get_float_no_ex("time_speed").unwrap_or(72.0);
            self.send_time_of_day_packet(PEER_ID_INEXISTENT, tod, time_speed);
        }

        // PlayerSAO::step anticheat timers (nocheat dig time + dig pool).
        let names: Vec<String> = self.players.keys().cloned().collect();
        for name in names {
            self.nocheat.entry(name).or_default().step(dtime);
        }

        // Drain the Lua chat sink outbox (core.chat_send_all /
        // core.chat_send_player queued during script execution).
        let outbox: Vec<(Option<String>, String)> =
            std::mem::take(&mut self.bridge.borrow_mut().chat_outbox.borrow_mut());
        for (target, text) in outbox {
            match target {
                None => self.broadcast_chat_normal(&text),
                Some(name) => {
                    let peer = self
                        .clients
                        .iter()
                        .find(|(_, c)| c.name == name)
                        .map(|(id, _)| *id);
                    if let Some(peer) = peer {
                        self.send_chat_packet(peer, ChatMessageType::Normal, "", &text);
                    }
                }
            }
        }

        // Surface script callback errors recorded by the bridge (upstream:
        // scriptError() logs through the server error stream).
        let script_warnings = std::mem::take(&mut *self.script_warnings.borrow_mut());
        for w in script_warnings {
            self.warn(&w);
        }

        // Async jobs.
        let clock = self.base.clock();
        self.async_engine
            .borrow_mut()
            .step(&self.base, &clock)
            .map_err(|e| ServerError(format!("async engine step failed: {}", e.message)))?;

        // Shutdown countdown (announcements broadcast as system chat).
        // The state is moved out first so the messenger can broadcast
        // through `&mut self`.
        let mut state = std::mem::take(&mut self.shutdown);
        state.tick(dtime, self);
        self.shutdown = state;

        Ok(())
    }

    /// Fire the Lua `registered_globalsteps` with `dtime`.
    pub fn run_globalsteps(&mut self, dtime: f32) -> Result<(), ServerError> {
        let lua = self.base.lua();
        let chunk = format!(
            "local dtime = {dtime}\n\
             local steps = core.registered_globalsteps or {{}}\n\
             for _, f in ipairs(steps) do f(dtime) end\n"
        );
        lua.load(chunk)
            .set_name("=globalstep")
            .exec()
            .map_err(|e| ServerError(format!("globalstep callback failed: {e}")))?;
        Ok(())
    }

    // --- interact script-hook helpers (ScriptApiNode / ScriptApiItem) ---

    /// The full `MapNode` at `pos` (the handler `NodeView` carries only the
    /// content; the callbacks get name/param1/param2 like `pushnode`).
    pub(crate) fn node_at(&self, pos: NetV3s16) -> Option<luanti_map::mapnode::MapNode> {
        let mut env = self.env.borrow_mut();
        let (node, ok) = env
            .get_map()
            .get_node(IrrV3s16::new(pos.x, pos.y, pos.z));
        if ok {
            Some(node)
        } else {
            None
        }
    }

    /// The node definition name for a content id.
    pub(crate) fn node_def_name(&self, content: u16) -> String {
        self.registries.borrow().nodedef.get(content).name.clone()
    }

    /// The wielded stack: `main` list at the client's wield index
    /// (upstream `PlayerSAO::getWieldedItem`).
    pub(crate) fn wielded_item(&self, peer_id: u16) -> Option<(usize, InvItemStack)> {
        let name = self.get_player_name(peer_id)?;
        let idx = *self.wield_index.get(&name).unwrap_or(&0) as u32;
        let player = self.players.get(&name)?;
        let list = player.inventory.get_list("main")?;
        let stack = list.get_item(idx).ok()?.clone();
        Some((idx as usize, stack))
    }

    fn wielded_and_hand(
        &self,
        peer_id: u16,
        itemdef: &luanti_map::itemdef::ItemDefManager,
    ) -> (InvItemStack, InvItemStack) {
        let hand = InvItemStack::new("", 0, 0, itemdef);
        match self.wielded_item(peer_id) {
            Some((_, stack)) => (stack, hand),
            None => (InvItemStack::new("", 0, 0, itemdef), hand),
        }
    }

    /// `ScriptApiItem::getItemCallback`: resolve `registered_items[name]`
    /// (falling back to `core.nodedef_default`) and return the callback.
    /// `Ok(None)` = no callback; `Ok(Some(ret))` = called, with the return
    /// value (possibly Nil).
    fn call_item_callback(
        &self,
        nodename: &str,
        cbname: &str,
        args: Vec<mlua::Value>,
    ) -> luanti_script::ScriptResult<Option<mlua::Value>> {
        let lua = self.base.lua();
        let get_cb: mlua::Function = lua
            .load(
                r#"
                local nodename, cbname = ...
                local def = core.registered_items[nodename]
                if type(def) ~= 'table' then def = core.nodedef_default end
                local cb = def[cbname]
                if type(cb) ~= 'function' then return nil end
                return cb
                "#,
            )
            .set_name("=get_item_callback")
            .into_function()
            .map_err(|e| {
                luanti_script::ScriptError::new(
                    luanti_script::common::c_internal::lua_error_to_string(e),
                )
            })?;
        let cb: Option<mlua::Function> = get_cb
            .call((nodename, cbname))
            .map_err(|e| {
                luanti_script::ScriptError::new(
                    luanti_script::common::c_internal::lua_error_to_string(e),
                )
            })?;
        let Some(cb) = cb else {
            return Ok(None);
        };
        let ret: mlua::Value = cb
            .call(mlua::MultiValue::from_vec(args))
            .map_err(|e| {
                luanti_script::ScriptError::new(
                    luanti_script::common::c_internal::lua_error_to_string(e),
                )
            })?;
        Ok(Some(ret))
    }

    /// Sync one player's SAO slice into the ObjectStore (upstream: the ref
    /// userdata points straight at the live `PlayerSAO`; the port snapshots
    /// before each dispatch and applies writes back afterwards). Returns the
    /// object id (= peer id) on success.
    fn sync_player_object(&self, peer_id: u16) -> Option<u16> {
        let name = self.get_player_name(peer_id)?;
        // Upstream: an ObjectRef over a player wraps the PlayerSAO, whose
        // id is the active-object id (not the peer id). The store is keyed
        // by that id; the backing keeps the peer id for engine-side calls
        // (`get_player_control`, velocity packets, kick/ban).
        let view = self.player_sao_view(peer_id)?;
        let itemstring = self
            .wielded_item(peer_id)
            .map(|(_, st)| st.name.clone())
            .unwrap_or_default();
        let mut store = self.objects.borrow_mut();
        let b = store.entry(peer_id).or_insert_with(|| ObjectBacking::player(peer_id, &name));
        b.kind = ObjectKind::Player { peer_id, name: name.clone() };
        b.pos = [view.base_position.x, view.base_position.y, view.base_position.z];
        b.hp = view.hp;
        b.pitch = 0.0;
        b.wielded_now = itemstring;
        Some(peer_id)
    }

    /// The ObjectRef value for a synced player (nil when not online).
    fn player_ref_value(&self, peer_id: u16) -> mlua::Value {
        if self.sync_player_object(peer_id).is_none() {
            return mlua::Value::Nil;
        }
        match make_object_ref(self.base.lua(), &self.objects, peer_id) {
            Ok(t) => mlua::Value::Table(t),
            Err(_) => mlua::Value::Nil,
        }
    }

    /// Apply the ObjectStore writes a callback made against `object_id`
    /// (upstream: the ref methods write straight through the SAO pointer).
    /// `set_hp` goes through `PlayerSAO::setHPRaw` semantics; the
    /// `add_player_velocity` event maps to `Server::SendPlayerSpeed`'
    /// TOCLIENT_PLAYER_SPEED packet; wielded writes land in the inventory.
    /// Public wrapper so tests (and future dispatch paths) can flush
    /// ObjectRef writes into the player registry.
    pub fn apply_object_changes(&mut self, peer_id: u16) {
        self.apply_object_changes_inner(peer_id)
    }

    fn apply_object_changes_inner(&mut self, object_id: u16) {
        let events: Vec<String> = match self.objects.borrow_mut().get_mut(&object_id) {
            Some(b) => std::mem::take(&mut b.events),
            None => return,
        };
        for e in events {
            if let Some(hp_s) = e.strip_prefix("set_hp:") {
                let hp = hp_s.parse::<i32>().ok();
                if let Some(hp) = hp {
                    let name = self.get_player_name(object_id);
                    if let Some(name) = name {
                        // The env PlayerSAO copy (active object id == peer id)
                        // and the RemotePlayer snapshot both take the write
                        // (upstream writes straight through the SAO pointer).
                        if let Some(rc) = self.player_saos.get(&object_id) {
                            rc.borrow_mut()
                                .data
                                .set_hp_raw(hp.clamp(0, u16::MAX as i32) as u16);
                        }
                        if let Some(player) = self.players.get_mut(&name) {
                            if let Some(sao) = player.sao.as_mut() {
                                sao.set_hp_raw(hp.clamp(0, u16::MAX as i32) as u16);
                            }
                        }
                    }
                }
                self.ref_events.push((object_id, e.clone()));
            } else if e == "set_pos" || e == "move_to" {
                // Position writes: pull the store pos into the SAO.
                let pos = self.objects.borrow().get(&object_id).map(|b| b.pos);
                if let Some(pos) = pos {
                    let name = self.get_player_name(object_id);
                    if let Some(name) = name {
                        if let Some(rc) = self.player_saos.get(&object_id) {
                            rc.borrow_mut().data.base_position =
                                luanti_map::irr_math::V3f::new(pos[0], pos[1], pos[2]);
                            rc.borrow_mut().common.m_base_position =
                                luanti_map::irr_math::V3f::new(pos[0], pos[1], pos[2]);
                        }
                        if let Some(player) = self.players.get_mut(&name) {
                            if let Some(sao) = player.sao.as_mut() {
                                sao.set_base_position(luanti_map::irr_math::V3f::new(
                                    pos[0], pos[1], pos[2],
                                ));
                            }
                        }
                    }
                }
                self.ref_events.push((object_id, e.clone()));
            } else if e.starts_with("add_player_velocity:") {
                // TOCLIENT_PLAYER_SPEED (0x2B): v3f added_vel.
                let vals: Vec<f32> = e
                    .split(':')
                    .nth(1)
                    .unwrap_or("")
                    .split(',')
                    .filter_map(|v| v.trim().parse::<f32>().ok())
                    .collect();
                if vals.len() == 3 {
                    let mut pkt = NetworkPacket::new(0x2B);
                    pkt.put_v3f32(NetV3f::new(vals[0], vals[1], vals[2]));
                    let data = pkt.old_forge_packet();
                    self.send_packet(object_id, &data);
                }
                self.ref_events.push((object_id, e.clone()));
            } else {
                self.ref_events.push((object_id, e.clone()));
            }
        }
        // Wielded write (upstream `setWieldedItem` on the SAO).
        let wielded = self.objects.borrow_mut().get_mut(&object_id).and_then(|b| b.wielded.take());
        if let Some(itemstring) = wielded {
            self.set_wielded_itemstring(object_id, &itemstring);
        }
    }

    /// `ObjectRef::set_wielded_item` backend: parse the itemstring into the
    /// wielded slot (the same inventory path `apply_returned_stack` uses).
    fn set_wielded_itemstring(&mut self, peer_id: u16, itemstring: &str) {
        let Some((idx, _)) = self.wielded_item(peer_id) else {
            return;
        };
        let bad = {
            let itemdef = self.registries.borrow();
            let mut stack = InvItemStack::new("", 0, 0, &itemdef.itemdef);
            let ok = stack
                .de_serialize_str(itemstring, Some(&itemdef.itemdef))
                .is_ok();
            (ok, stack)
        };
        if !bad.0 {
            self.warn(&format!("set_wielded_item: bad item string {itemstring:?}"));
            return;
        }
        let stack = bad.1;
        let name = self.get_player_name(peer_id);
        if let Some(name) = name {
            if let Some(player) = self.players.get_mut(&name) {
                if let Some(list) = player.inventory.get_list_mut("main") {
                    if (idx as u32) < list.get_size() {
                        list.change_item(idx as u32, &stack);
                    }
                }
                player.m_dirty = true;
            }
        }
        self.send_player_inventory(peer_id, true, false);
    }

    fn player_sao_view(&self, peer_id: u16) -> Option<SaoView> {
        ServerPacketHandlerEnv::player_sao(self, peer_id)
    }

    /// Apply an `item_On*` return value to the wielded slot (upstream
    /// `setWieldedItem`): nil = unchanged, otherwise an ItemStack whose
    /// `to_string()` re-enters the inventory.
    fn apply_returned_stack(&mut self, peer_id: u16, idx: usize, ret: mlua::Value) {
        if ret == mlua::Value::Nil {
            return;
        }
        let lua = self.base.lua();
        let to_string: mlua::Function = match lua
            .load("return (...):to_string()")
            .set_name("=itemstack_to_string")
            .into_function()
        {
            Ok(f) => f,
            Err(e) => {
                self.warn(&format!("apply_returned_stack: {e}"));
                return;
            }
        };
        let itemstring: String = match to_string.call(ret) {
            Ok(s) => s,
            Err(e) => {
                self.warn(&format!("apply_returned_stack: {e}"));
                return;
            }
        };
        let parsed = {
            let itemdef = self.registries.borrow();
            let mut stack = InvItemStack::new("", 0, 0, &itemdef.itemdef);
            let ok = stack.de_serialize_str(&itemstring, Some(&itemdef.itemdef)).is_ok();
            (ok, stack)
        };
        if !parsed.0 {
            self.warn(&format!("apply_returned_stack: bad item string {itemstring:?}"));
            return;
        }
        let stack = parsed.1;
        let Some(name) = self.get_player_name(peer_id) else {
            return;
        };
        if let Some(player) = self.players.get_mut(&name) {
            if let Some(list) = player.inventory.get_list_mut("main") {
                if (idx as u32) < list.get_size() {
                    list.change_item(idx as u32, &stack);
                }
            }
            player.m_dirty = true;
        }
    }

    /// `m_script->on_cheat` — the ObjectRef-less anticheat notice (the
    /// `registered_on_cheat` Lua callbacks need an ObjectRef; a later wave).
    fn cheat_fired(&mut self, peer_id: u16, what: &str) {
        ServerPacketHandlerEnv::on_cheat(self, peer_id, what);
    }

    /// Clean shutdown persistence (`Server::~Server` + shutdown path):
    /// save every modified player, mark the environment shutting down and
    /// end the map save session.
    pub fn shutdown_state_save(&mut self) {
        let names: Vec<String> = self.players.keys().cloned().collect();
        for name in names {
            if let Some(mut player) = self.players.remove(&name) {
                self.player_db.borrow_mut().save_player(&mut player);
            }
        }
        // (upstream sets m_shutting_down; the field is private in the
        // ported ServerEnvironment, so it stays unset here.)
        self.map_db.end_save();
    }

    /// `Server::requestShutdown`: schedule the shutdown countdown.
    pub fn request_shutdown(&mut self, delay: f32, message: &str, reconnect: bool) {
        self.shutdown.trigger(delay, message, reconnect);
    }

    /// Immediate shutdown request (SIGINT path in main.rs).
    pub fn request_immediate_shutdown(&mut self) {
        let msg = self
            .settings
            .get_no_ex("kick_msg_shutdown")
            .unwrap_or_else(|| "Server shutting down.".to_string());
        self.request_shutdown(0.0, &msg, false);
        // A delay-0 trigger never crosses the tick countdown, so mark the
        // request directly (upstream sets the state via ShutdownState::trigger
        // with the message and lets the loop observe it at once).
        self.shutdown.is_requested = true;
    }

    /// Record a warning (and print it, like the upstream action log).
    pub fn warn(&mut self, message: &str) {
        println!("WARNING: {message}");
        self.warnings.push(message.to_string());
    }

    /* ------------------------------------------------------------------ */
    /* Block streaming (src/server.cpp SendBlock* + clientiface GetNext) */
    /* ------------------------------------------------------------------ */

    /// `Server::SendBlockNoLock`: serialize a block in the client's
    /// serialization format and push it on the wire as TOCLIENT_BLOCKDATA
    /// (compression level from `map_compression_level_net`, default -1).
    pub fn send_block_no_lock(&mut self, peer_id: u16, blockpos: IrrV3s16) -> bool {
        let ser_ver = self
            .clients
            .get(&peer_id)
            .map(|c| c.ser_ver)
            .unwrap_or(SER_FMT_VER_INVALID);
        if ser_ver == SER_FMT_VER_INVALID {
            return false;
        }
        let compression_level =
            self.settings.get_s16_no_ex("map_compression_level_net").unwrap_or(-1) as i32;
        let mut env_ref = self.env.borrow_mut();
        let Some(block) = env_ref.get_map().get_block_no_create_no_ex(blockpos) else {
            return false;
        };
        let mut writer = SerWriter::new();
        if block.serialize(&mut writer, ser_ver, false, compression_level).is_err() {
            return false;
        }
        let data = writer.buf;
        drop(env_ref);

        let pos = NetV3s16::new(blockpos.x, blockpos.y, blockpos.z);
        let wire = luanti_net::serverpackets::ToClientBlockData { pos, mapblock: data }.serialize();
        self.conn.send(peer_id, 0, &wire, true);
        self.sent_block_log.push((peer_id, pos));
        true
    }

    /// `Server::SendBlocks(dtime)`: collect each active client's
    /// next-block list (which also enqueues emerge requests), sort by
    /// priority and send up to the per-client budget.
    pub fn send_blocks(&mut self, dtime: f32) {
        // Collect list (upstream: client->GetNextBlocks per active client).
        let mut queue: Vec<crate::emerge_client::PrioritySortedBlockTransfer> = Vec::new();
        let snapshots: Vec<(u16, String, IrrV3f, IrrV3f, f32)> = self
            .clients
            .iter()
            .filter(|(_, c)| c.state == ClientState::Active)
            .filter_map(|(peer, c)| {
                let player = self.players.get(&c.name)?;
                let sao = player.get_player_sao()?;
                Some((
                    *peer,
                    c.name.clone(),
                    sao.base_position,
                    IrrV3f::new(0.0, 0.0, 0.0),
                    c.time_from_building,
                ))
            })
            .collect();
        for (peer_id, name, pos, _speed, time_from_building) in snapshots {
            let Some(client) = self.clients.get_mut(&peer_id) else {
                continue;
            };
            let wanted_range = 15i16; // upstream default wanted range + 1
            let ctx = crate::emerge_client::GetNextBlocksCtx {
                player_pos: pos,
                player_speed: IrrV3f::new(0.0, 0.0, 0.0),
                wanted_range,
                time_from_building,
            };
            let _ = name;
            let mut env_ref = self.env.borrow_mut();
            let _ = crate::emerge_client::get_next_blocks(
                &mut client.block_send,
                peer_id,
                &name,
                dtime,
                &mut self.emerge,
                env_ref.get_map(),
                &ctx,
                &mut queue,
            );
        }

        // Sort (lowest priority number first).
        queue.sort();

        // Maximal total count (upstream formula).
        let max_users = self.settings.get_u32_no_ex("max_users").unwrap_or(15);
        let per_client = self
            .settings
            .get_u32_no_ex("max_simultaneous_block_sends_per_client")
            .unwrap_or(50);
        let max_blocks_to_send =
            (self.players.len() as u32 + max_users) * per_client / 4 + 1;

        for transfer in queue {
            if self
                .clients
                .get(&transfer.peer_id)
                .map(|c| c.block_send.get_sending_count())
                .unwrap_or(0)
                >= max_blocks_to_send
            {
                break;
            }
            let pos = IrrV3s16::new(transfer.pos.x, transfer.pos.y, transfer.pos.z);
            if !self.send_block_no_lock(transfer.peer_id, pos) {
                continue;
            }
            if let Some(client) = self.clients.get_mut(&transfer.peer_id) {
                client.block_send.sent_block(transfer.pos);
            }
        }
    }

    /// `Server::SendTimeOfDay` — flat u16 (time /1000) + f32 time_speed,
    /// TOCLIENT_TIME_OF_DAY (0x29). `peer_id == PEER_ID_INEXISTENT`
    /// broadcasts to every client in the INGAME state and up.
    pub fn send_time_of_day_packet(&mut self, peer_id: u16, time: u16, time_speed: f32) {
        // Local wire const (the net crate has no TimeOfDay packet struct
        // yet; upstream TOCLIENT_TIME_OF_DAY = 0x29).
        const TOCLIENT_TIME_OF_DAY: u16 = 0x29;
        let mut pkt = NetworkPacket::new(TOCLIENT_TIME_OF_DAY);
        pkt.put_u16(time);
        pkt.put_f32(time_speed);
        let wire = pkt.old_forge_packet();
        if peer_id == PEER_ID_INEXISTENT {
            let targets: Vec<u16> = self
                .clients
                .iter()
                .filter(|(_, c)| c.state >= ClientState::HelloSent)
                .map(|(id, _)| *id)
                .collect();
            for id in targets {
                self.conn.send(id, 0, &wire, true);
            }
        } else {
            self.conn.send(peer_id, 0, &wire, true);
        }
    }

    /* ------------------------------------------------------------------ */
    /* Inventory sync (serverinventorymgr + inventorymanager.cpp)        */
    /* ------------------------------------------------------------------ */

    /// `Server::SendInventory` over a live player inventory (protocol >= 52
    /// long string + `skip_wield_anim`).
    pub fn send_player_inventory(&mut self, peer_id: u16, incremental: bool, skip_wield_anim: bool) {
        let Some(name) = self.clients.get(&peer_id).map(|c| c.name.clone()) else {
            return;
        };
        let Some(player) = self.players.get_mut(&name) else {
            return;
        };
        let proto = self.clients.get(&peer_id).map(|c| c.net_proto).unwrap_or(0);
        let incremental = incremental && proto >= 38;
        let mut os = InvWriter::new();
        player.inventory.serialize(&mut os, incremental);
        player.inventory.set_modified(false);
        let inv = ToClientInventory {
            inventory: os.0.clone(),
            skip_wield_anim,
        };
        if let Ok(data) = inv.serialize() {
            self.conn.send(peer_id, 0, &data, true);
        }
    }

    /// `ServerInventoryManager::setInventoryModified` for one list (the
    /// player-level dirty flag covers the whole inventory either way).
    pub fn set_inventory_location_modified(&mut self, loc: &InventoryLocation) {
        let map_loc = net_loc_to_map_loc(loc);
        match &map_loc {
            MapInventoryLocation::Player(name) => {
                if let Some(player) = self.players.get_mut(name) {
                    player.set_modified(true);
                    player.inventory.set_modified(true);
                }
            }
            MapInventoryLocation::Detached(_) => {
                // Updates are re-sent by the script side on next sync.
                let invs = self.base.inventories();
                let mut invs = invs.borrow_mut();
                invs.set_inventory_modified(&map_loc);
            }
            _ => {
                self.record_unported("node metadata inventory wire sync");
            }
        }
    }

    /// Record a not-yet-ported upstream path (see README omissions).
    pub fn record_unported(&mut self, what: &str) {
        let key = what.to_string();
        if !self.unported.contains(&key) {
            self.unported.push(key);
        }
    }

    /// `Server::SendChatMessage(PEER_ID_INEXISTENT, msg)` — broadcast to
    /// every client in `>= HelloSent` state.
    pub fn broadcast_chat(&mut self, message: &str) {
        let peers: Vec<u16> = self
            .clients
            .iter()
            .filter(|(_, c)| c.state >= ClientState::HelloSent)
            .map(|(id, _)| *id)
            .collect();
        for peer_id in peers {
            self.send_chat_packet(peer_id, ChatMessageType::Normal, "", message);
        }
    }

    /// Normal-type broadcast (upstream `SendChatMessage(PEER_ID_INEXISTENT,
    /// ChatMessage(line))` for routed player chat).
    pub fn broadcast_chat_normal(&mut self, message: &str) {
        self.broadcast_chat(message);
    }

    fn send_chat_packet(&mut self, peer_id: u16, type_: ChatMessageType, sender: &str, message: &str) {
        let mut pkt = NetworkPacket::new(TOCLIENT_CHAT_MESSAGE);
        let msg = ChatMessage::with_type(
            type_,
            utf8_to_wide(message),
            utf8_to_wide(sender),
            self.base.clock().borrow().now_epoch_secs() as u64,
        );
        if msg.serialize(&mut pkt).is_err() {
            self.warn("failed to serialize chat message");
            return;
        }
        let wire = pkt.old_forge_packet();
        self.conn.send(peer_id, 0, &wire, true);
    }

    /// Player creation on successful auth (`Server::addPlayer` +
    /// `ServerEnvironment::loadPlayer`).
    /// `ServerEnvironment::addActiveObject` for the joining player's
    /// `PlayerSAO` (upstream `emergePlayer`): the SAO is registered on the
    /// env's active-object stack with the peer id as its active object id
    /// (the store/refs key on it), seeded from the persisted player state.
    fn register_player_sao(&mut self, peer_id: u16) {
        let Some(name) = self.get_player_name(peer_id) else {
            return;
        };
        if self.player_saos.contains_key(&peer_id) {
            return;
        }
        let snapshot = self.players.get(&name).and_then(|p| p.sao.clone());
        let (start, hp) = snapshot
            .as_ref()
            .map(|s| {
                (
                    luanti_map::irr_math::V3f::new(
                        s.base_position.x, s.base_position.y, s.base_position.z,
                    ),
                    s.hp,
                )
            })
            .unwrap_or((luanti_map::irr_math::V3f::new(8.0, 552.0, 8.0), 1));
        let sao = Rc::new(RefCell::new(crate::player::PlayerSaoObject::new(
            start, &name, peer_id, false,
        )));
        {
            let mut s = sao.borrow_mut();
            s.common.m_id = peer_id;
            if let Some(snap) = &snapshot {
                s.data = snap.clone();
            } else {
                s.data.set_hp_raw(hp);
            }
        }
        let id = self.env.borrow_mut().add_active_object(sao.clone());
        if id == peer_id {
            self.player_saos.insert(peer_id, sao);
            // Seed the ObjectRef backing (upstream: the ref wraps the live
            // PlayerSAO) so luaentity callbacks that receive the player's
            // ref resolve it (`ObjectRef::get_player_name` etc.).
            self.sync_player_object(peer_id);
        }
    }

    fn ensure_player(&mut self, name: &str) {
        if self.players.contains_key(name) {
            return;
        }
        let mut player = RemotePlayer::new(name);
        if !self.player_db.borrow_mut().load_player(&mut player) {
            // New player: a default PlayerSAO is required by the player
            // persistence layer (upstream spawns one in addPlayer). The
            // PlayerSAO constructor seeds `m_hp = m_prop.hp_max` (the
            // ObjectProperties default is 1), not 0.
            let mut sao = luanti_map::remoteplayer::PlayerSao::default();
            sao.set_hp_raw(1);
            player.set_player_sao(sao);
        }
        // Upstream `Player` constructor: the default inventory lists (only
        // for players that don't carry them from the database).
        if player.inventory.get_list("main").is_none() {
            player.inventory.add_list("main", 32);
            player.inventory.add_list("craft", 9);
            player.inventory.add_list("craftresult", 1);
            player.inventory.add_list("craftpreview", 1);
        }
        self.players.insert(name.to_string(), player);
    }

    pub fn on_peer_removed(&mut self, peer_id: u16) {
        if let Some(client) = self.clients.remove(&peer_id) {
            if !client.name.is_empty() {
                if let Some(mut player) = self.players.remove(&client.name) {
                    self.player_db.borrow_mut().save_player(&mut player);
                }
                self.bridge
                    .borrow_mut()
                    .online
                    .borrow_mut()
                    .retain(|n| *n != client.name);
                self.bridge.borrow_mut().players_info.borrow_mut().remove(&client.name);
                self.objects.borrow_mut().remove(&peer_id);
                self.player_saos.remove(&peer_id);
            }
        }
    }
}

fn resolve_games_root(world: &Path, builtin: &Path) -> std::path::PathBuf {
    // Worlds in the port's test fixtures embed games/ directly; upstream
    // keeps games/ next to the world (data dir) and in the share dir.
    let in_world = world.join("games");
    if in_world.is_dir() {
        return in_world;
    }
    if let Some(parent) = world.parent() {
        let candidate = parent.join("games");
        if candidate.is_dir() {
            return candidate;
        }
    }
    // builtin/ lives in the source checkout or the share dir; games/ is
    // its sibling in both upstream layouts.
    builtin
        .parent()
        .map(|p| p.join("games"))
        .unwrap_or_else(|| std::path::PathBuf::from("games"))
}

fn address_string(addr: &luanti_net::Address) -> String {
    match addr {
        luanti_net::Address::Ipv4 { address, port } => {
            format!("{}.{}.{}.{}:{}", address[0], address[1], address[2], address[3], port)
        }
        luanti_net::Address::Ipv6 { address, port } => {
            let groups: Vec<String> = address.iter().map(|g| format!("{g:x}")).collect();
            format!("[{}]:{}", groups.join(":"), port)
        }
    }
}

/// `ShutdownMessenger` on the server: countdown messages broadcast as
/// system chat (upstream `SendChatMessage(PEER_ID_INEXISTENT, ...)`).
impl<T: Transport> ShutdownMessenger for Server<T> {
    fn send_chat_message(&mut self, message: &str) {
        self.broadcast_chat(message);
    }
}

impl<T: Transport> Server<T> {
    /// `compressZstd` / `compressZlib` of SendItemDef/SendNodeDef. Upstream
    /// zstd level 0 means the zstd default level; the luanti-map helper maps
    /// levels [0, 9] onto zstd [1, 10], so 0 maps to zstd level 1 (a
    /// documented compression-level quirk; any zstd stream decompresses).
    pub(crate) fn compress_def_blob(
        &mut self,
        data: &[u8],
        proto: u16,
        what: &str,
    ) -> Option<Vec<u8>> {
        let res = if proto >= 48 {
            luanti_map::serialization::compress_zstd(data, 0)
        } else {
            // compressZlib default level (-1) is zlib level 6
            luanti_map::serialization::compress_zlib(data, 6)
        };
        match res {
            Ok(blob) => Some(blob),
            Err(e) => {
                self.warn(&format!("failed to compress {what}: {e}"));
                None
            }
        }
    }
}

/* ---------------------------------------------------------------------- */
/* ServerPacketHandlerEnv (serverpackethandler.cpp effects)                */
/* ---------------------------------------------------------------------- */

impl<T: Transport> ServerPacketHandlerEnv for Server<T> {
    fn peer_exists(&self, peer_id: u16) -> bool {
        self.clients.contains_key(&peer_id)
    }

    fn peer_address_string(&self, peer_id: u16) -> Option<String> {
        self.clients.get(&peer_id).map(|c| c.addr_s.clone())
    }

    fn client_state(&self, peer_id: u16) -> ClientState {
        self.clients
            .get(&peer_id)
            .map(|c| c.state)
            .unwrap_or(ClientState::Invalid)
    }

    /// `ClientInterface::event` state machine (clientiface.cpp), mirroring
    /// the transition map of the ported crate's tests.
    fn client_event(&mut self, peer_id: u16, event: ClientStateEvent) {
        let Some(client) = self.clients.get_mut(&peer_id) else {
            return;
        };
        client.state = match event {
            ClientStateEvent::Hello => {
                // The negotiated serialization version becomes effective.
                client.ser_ver = client.pending_ser_ver;
                ClientState::HelloSent
            }
            ClientStateEvent::AuthAccept => {
                let name = client.name.clone();
                let client_addr = client.addr_s.clone();
                if !name.is_empty() {
                    let peer = peer_id;
                    let mut new_player: Option<RemotePlayer> = None;
                    if let Some(player) = self.players.get_mut(&name) {
                        player.set_peer_id(peer);
                    } else {
                        let mut player = RemotePlayer::new(&name);
                        self.player_db.borrow_mut().load_player(&mut player);
                        player.set_peer_id(peer);
                        new_player = Some(player);
                    }
                    if let Some(player) = new_player {
                        // Upstream `Player` constructor: the default lists.
                        let mut p = player;
                        p.inventory.add_list("main", 32);
                        p.inventory.add_list("craft", 9);
                        p.inventory.add_list("craftresult", 1);
                        p.inventory.add_list("craftpreview", 1);
                        self.players.insert(name.clone(), p);
                    }
                    // Online set for core.player_exists (env->getPlayer)
                    // and the peer/address map for core.ban_player.
                    let addr = client_addr;
                    let bridge = self.bridge.borrow_mut();
                    let mut online = bridge.online.borrow_mut();
                    if !online.contains(&name) {
                        online.push(name.clone());
                    }
                    // Status-line sync (uptime + max lag estimate).
                    *bridge.uptime_secs.borrow_mut() = self.uptime as u64;
                    *bridge.max_lag.borrow_mut() = self.env.borrow().get_max_lag_estimate();
                    bridge
                        .players_info
                        .borrow_mut()
                        .insert(name.clone(), (peer_id, addr));
                }
                // Upstream clientiface: AuthAccept moves the client to
                // CS_AwaitingInit2 (it becomes Active only on ClientReady).
                ClientState::AwaitingInit2
            }
            ClientStateEvent::GotInit2 => ClientState::InitDone,
            ClientStateEvent::SetDenied => ClientState::Denied,
            ClientStateEvent::SetDefinitionsSent => ClientState::DefinitionsSent,
            ClientStateEvent::SetClientReady => ClientState::Active,
            ClientStateEvent::SudoSuccess => ClientState::SudoMode,
            ClientStateEvent::SudoLeave => ClientState::Active,
            ClientStateEvent::Disconnect => ClientState::Disconnecting,
        };
    }

    fn client_serialization_version(&self, peer_id: u16) -> u8 {
        self.clients
            .get(&peer_id)
            .map(|c| c.ser_ver)
            .unwrap_or(SER_FMT_VER_INVALID)
    }

    fn client_net_proto_version(&self, peer_id: u16) -> u16 {
        self.clients.get(&peer_id).map(|c| c.net_proto).unwrap_or(0)
    }

    fn deny_if_banned(&mut self, peer_id: u16) -> Option<String> {
        // `Server::denyIfBanned` (server.cpp): the cached client address
        // against the ban manager; the deny packet + disconnect ride the
        // caller's `deny_access`.
        let addr = self.clients.get(&peer_id)?.addr_s.clone();
        use luanti_map::ban::BanDatabase as _;
        let (banned, ban_name) = {
            let mut ban = self.ban.borrow_mut();
            (ban.is_ip_banned(&addr), ban.get_ban_name(&addr))
        };
        if !banned {
            return None;
        }
        let ban_name = ban_name.unwrap_or_default();
        self.warn(&format!(
            "Server: A banned client tried to connect from {addr}; banned name was {ban_name}"
        ));
        Some(format!("Your IP is banned. Banned name was {ban_name}"))
    }

    fn set_client_cached_address(&mut self, peer_id: u16, addr_s: &str) {
        if let Some(c) = self.clients.get_mut(&peer_id) {
            c.addr_s = addr_s.to_string();
        }
    }

    fn set_client_pending_serialization_version(&mut self, peer_id: u16, ver: u8) {
        if let Some(c) = self.clients.get_mut(&peer_id) {
            c.pending_ser_ver = ver;
        }
    }

    fn set_client_name(&mut self, peer_id: u16, name: &str) {
        if let Some(c) = self.clients.get_mut(&peer_id) {
            c.name = name.to_string();
        }
    }

    fn set_client_allowed_auth_mechs(&mut self, peer_id: u16, mechs: u32) {
        if let Some(c) = self.clients.get_mut(&peer_id) {
            c.allowed_auth_mechs = mechs;
        }
    }

    fn set_client_net_proto_version(&mut self, peer_id: u16, ver: u16) {
        if let Some(c) = self.clients.get_mut(&peer_id) {
            c.net_proto = ver;
        }
    }

    fn set_client_encrypted_password(&mut self, peer_id: u16, enc_pwd: &str, create_player: bool) {
        if let Some(c) = self.clients.get_mut(&peer_id) {
            c.enc_pwd = enc_pwd.to_string();
            c.create_player_on_auth_success = create_player;
        }
    }

    fn is_singleplayer(&self) -> bool {
        false
    }

    fn any_client_in_state(&self, state: ClientState) -> bool {
        self.clients.values().any(|c| c.state == state)
    }

    fn player_connected(&self, name: &str) -> bool {
        self.clients.values().any(|c| c.name == name)
    }

    fn protocol_version_min(&self) -> u16 {
        // `SERVER_PROTOCOL_VERSION_MIN` (37); strict checking setting is
        // not wired (see README).
        luanti_net::serverhandler::SERVER_PROTOCOL_VERSION_MIN
    }

    fn on_prejoinplayer(&mut self, name: &str, addr_s: &str) -> Option<String> {
        // The `on_prejoinplayer` script callback is not wired to Lua yet.
        let _ = (name, addr_s);
        None
    }

    fn check_user_limit(&self, name: &str, addr_s: &str) -> bool {
        let _ = (name, addr_s);
        let max_users = self.settings.get_u16_no_ex("max_users").unwrap_or(15);
        let connecting = self
            .clients
            .values()
            .filter(|c| c.state >= ClientState::HelloSent)
            .count() as u16;
        connecting >= max_users
    }

    fn get_auth(&self, name: &str) -> Option<String> {
        self.auth_db
            .borrow_mut()
            .get_auth(name)
            .map(|entry| entry.password)
    }

    fn default_password(&self) -> Option<String> {
        let pwd = self.settings.get_no_ex("default_password").unwrap_or_default();
        if pwd.is_empty() {
            None
        } else {
            Some(pwd)
        }
    }

    fn get_encoded_srp_verifier(&mut self, name: &str, password: &str) -> String {
        // Upstream: script-side default get_encoded_srp_verifier (the
        // engine hashes password with a fresh salt).
        let mut salt = [0u8; 16];
        let mut rng = OsSecureRand;
        rng.fill_buf(&mut salt);
        let (_, verifier) = create_salted_verification_key(
            ALG,
            NG,
            name.as_bytes(),
            password.as_bytes(),
            Some(&salt),
            &mut OsSecureRand,
        )
        .unwrap_or_else(|_| panic!("SRP key derivation failed"));
        encode_srp_verifier(&verifier, &salt)
    }

    fn send_packet(&mut self, peer_id: u16, data: &[u8]) {
        self.conn.send(peer_id, 0, data, true);
    }

    fn disconnect_peer(&mut self, peer_id: u16) {
        if let Some(c) = self.clients.get_mut(&peer_id) {
            c.state = ClientState::Disconnecting;
        }
        self.conn.disconnect_peer(peer_id);
    }

    fn send_item_def(&mut self, peer_id: u16) {
        // `Server::SendItemDef`: the serialized ItemDefManager blob, zlib
        // (proto < 48) or zstd (proto >= 48) compressed, as one long string.
        let proto = self.client_net_proto_version(peer_id);
        let mut os = luanti_map::wire::Writer::new();
        self.registries.borrow().itemdef.serialize(&mut os, proto);
        let Some(blob) = self.compress_def_blob(os.as_slice(), proto, "item definitions")
        else {
            return;
        };
        let pkt = ToClientDefBlob::item_def(blob).serialize();
        match pkt {
            Ok(data) => self.send_packet(peer_id, &data),
            Err(e) => self.warn(&format!("failed to serialize TOCLIENT_ITEM_DEF: {e}")),
        }
    }

    fn send_node_def(&mut self, peer_id: u16) {
        // `Server::SendNodeDef`: same compression scheme over the
        // NodeDefManager serialize blob (u16 ids + string16-wrapped
        // ContentFeatures inside a string32 wrapper).
        let proto = self.client_net_proto_version(peer_id);
        let mut os = luanti_map::serialization::Writer::new();
        self.registries.borrow().nodedef.serialize(&mut os, proto);
        let Some(blob) = self.compress_def_blob(&os.buf, proto, "node definitions") else {
            return;
        };
        let pkt = ToClientDefBlob::node_def(blob).serialize();
        match pkt {
            Ok(data) => self.send_packet(peer_id, &data),
            Err(e) => self.warn(&format!("failed to serialize TOCLIENT_NODEDEF: {e}")),
        }
    }

    fn send_media_announcement(&mut self, peer_id: u16, lang: &str) {
        // `Server::sendMediaAnnouncement` with the documented empty media
        // set: zero names, zero digests, only the remote-media setting.
        if let Some(c) = self.clients.get_mut(&peer_id) {
            c.lang = lang.to_string();
        }
        let proto = self.client_net_proto_version(peer_id);
        let remote = self.settings.get_no_ex("remote_media").unwrap_or_default();
        let remote = remote.into_bytes();
        if proto >= 48 {
            let names: Vec<String> = Vec::new();
            let table = luanti_net::serverpackets::serialize_string16_array(&names);
            let Some(names_blob) = self.compress_def_blob(&table, proto, "media announcement")
            else {
                return;
            };
            let pkt = ToClientAnnounceMedia {
                names_blob,
                sha1_digests: Vec::new(),
                remote_servers: remote,
            }
            .serialize();
            match pkt {
                Ok(data) => self.send_packet(peer_id, &data),
                Err(e) => self.warn(&format!("failed to serialize TOCLIENT_ANNOUNCE_MEDIA: {e}")),
            }
        } else {
            let pkt = ToClientAnnounceMedia {
                names_blob: Vec::new(),
                sha1_digests: Vec::new(),
                remote_servers: remote,
            }
            .serialize_legacy(&[]);
            match pkt {
                Ok(data) => self.send_packet(peer_id, &data),
                Err(e) => self.warn(&format!("failed to serialize TOCLIENT_ANNOUNCE_MEDIA: {e}")),
            }
        }
    }

    fn set_client_lang_code(&mut self, peer_id: u16, lang: &str) {
        if let Some(c) = self.clients.get_mut(&peer_id) {
            c.lang = lang.to_string();
        }
    }

    fn send_movement(&mut self, peer_id: u16) {
        // `Server::SendMovement` (server.cpp): twelve plain f32 values from
        // the movement settings (upstream defaultsettings.cpp defaults).
        let get = |s: &UtilSettings, k: &str, d: f32| s.get_float_no_ex(k).unwrap_or(d);
        let st = &self.settings;
        let pkt = ToClientMovement {
            values: [
                get(st, "movement_acceleration_default", 3.0),
                get(st, "movement_acceleration_air", 2.0),
                get(st, "movement_acceleration_fast", 10.0),
                get(st, "movement_speed_walk", 4.0),
                get(st, "movement_speed_crouch", 1.65),
                get(st, "movement_speed_fast", 7.5),
                get(st, "movement_speed_climb", 3.0),
                get(st, "movement_speed_jump", 6.5),
                get(st, "movement_liquid_fluidity", 1.0),
                get(st, "movement_liquid_fluidity_smooth", 0.5),
                get(st, "movement_liquid_sink", 2.5),
                get(st, "movement_gravity", 9.81),
            ],
        };
        self.send_packet(peer_id, &pkt.serialize());
    }

    fn send_time_of_day(&mut self, peer_id: u16) {
        // `Server::SendTimeOfDay(peer_id)` (the on-join / handler-triggered
        // variant of the 5s broadcast).
        let tod = self.env.borrow().get_time_of_day() as u16;
        let time_speed = self.settings.get_float_no_ex("time_speed").unwrap_or(72.0);
        self.send_time_of_day_packet(peer_id, tod, time_speed);
    }

    fn send_csm_restriction_flags(&mut self, peer_id: u16) {
        // `Server::SendCSMRestrictionFlags` (server.cpp): `m_csm_restriction_flags`
        // (u64) + `m_csm_restriction_noderange` (u32) from the settings
        // (upstream defaults: flags 62, noderange 0).
        let flags = self
            .settings
            .get_no_ex("csm_restriction_flags")
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(62);
        let noderange = self
            .settings
            .get_no_ex("csm_restriction_noderange")
            .and_then(|s| s.parse::<u32>().ok())
            .unwrap_or(0);
        let pkt = ToClientCsmRestrictionFlags { flags, noderange };
        self.send_packet(peer_id, &pkt.serialize());
    }

    fn get_player_name(&self, peer_id: u16) -> Option<String> {
        self.clients.get(&peer_id).map(|c| c.name.clone())
    }

    fn player_sao(&self, peer_id: u16) -> Option<SaoView> {
        let name = self.get_player_name(peer_id)?;
        let player = self.players.get(&name)?;
        let sao = player.get_player_sao()?;
        let pos = NetV3f::new(sao.base_position.x, sao.base_position.y, sao.base_position.z);
        Some(SaoView {
            dead: false,
            immortal: false,
            attached: false,
            base_position: pos,
            eye_position: pos,
            last_good_position: pos,
            hp: sao.hp as i32,
            id: 0,
        })
    }

    fn max_hotbar_itemcount(&self, peer_id: u16) -> u32 {
        let _ = peer_id;
        8 // hotbar_itemcount default (builtin/game/constants.lua expectation)
    }

    fn set_wield_index(&mut self, peer_id: u16, index: u16) {
        // `player->setWieldIndex(item_i)` — the port keeps the index on the
        // server state keyed by name (the PlayerSAO wield cache is a later
        // wave, see README).
        if let Some(name) = self.get_player_name(peer_id) {
            self.wield_index.insert(name, index);
        }
    }

    fn check_priv(&self, name: &str, priv_name: &str) -> bool {
        lua_api::check_priv_in(&self.bridge.borrow(), name, priv_name)
    }

    fn handle_chat(&mut self, name: &str, message: &[u16]) -> Option<String> {
        // `Server::handleChat` (src/server.cpp): flood control, then the
        // on-chat-message script hook (which owns the chat-command
        // dispatch, see chatcommands.rs), then the shout check and the
        // broadcast formatted by core.format_chat_message.
        let Some(player) = self.players.get_mut(name) else {
            return None; // player is null
        };
        let limit = player.chat_message_limit_per_10sec;
        let result = player.can_send_chat_message();
        match result {
            RemotePlayerChatResult::Flooding => {
                return Some(format!(
                    "You cannot send more messages. You are limited to {limit} messages per 10 seconds."
                ));
            }
            RemotePlayerChatResult::Kick => {
                let peer = player.m_peer_id;
                self.warn(&format!("chat flooding: {name}"));
                self.disconnect_peer(peer);
                return None;
            }
            RemotePlayerChatResult::Ok => {}
        }

        let units: Vec<u32> = message.iter().map(|&c| c as u32).collect();
        let text = wide_to_utf8(&units);
        if text.is_empty() {
            return None;
        }
        if text.contains('\r') || text.contains('\n') {
            return Some("Newlines are not permitted in chat messages".to_string());
        }

        // Run script hook, exit if script ate the chat message.
        let lua = self.base.lua();
        let hook = chatcommands::on_chat_message_hook(lua, name, &text);
        let (eaten, hook_err) = match hook {
            Ok(eaten) => (eaten, None),
            Err(e) => (false, Some(e.message)),
        };
        if eaten {
            return None;
        }

        if !self.check_priv(name, "shout") {
            return Some("-!- You don't have permission to shout.".to_string());
        }

        // Format via the builtin core.format_chat_message (chat_message_format).
        let formatted = lua
            .load("return core.format_chat_message(...)".to_string())
            .set_name("=format_chat_message")
            .call::<String>((name, text.as_str()));
        let line = match formatted {
            Ok(line) => line,
            Err(_) => format!("<{name}> {text}"),
        };

        // Lua borrow ends here; the mutable side effects follow.
        if let Some(msg) = hook_err {
            self.warn(&format!("chat hook failed: {msg}"));
        }
        self.broadcast_chat_normal(&line);
        None
    }

    fn send_chat_message(&mut self, peer_id: u16, message_type: u8, text: &str) {
        if peer_id == PEER_ID_INEXISTENT {
            self.broadcast_chat(text);
            return;
        }
        let type_ = match message_type {
            1 => ChatMessageType::Normal,
            2 => ChatMessageType::Announce,
            3 => ChatMessageType::System,
            _ => ChatMessageType::Raw,
        };
        let mut pkt = NetworkPacket::new(TOCLIENT_CHAT_MESSAGE);
        let msg = ChatMessage::with_type(
            type_,
            utf8_to_wide(text),
            utf8_to_wide("Server"),
            self.base.clock().borrow().now_epoch_secs() as u64,
        );
        if msg.serialize(&mut pkt).is_err() {
            self.warn("failed to serialize chat message");
            return;
        }
        let wire = pkt.old_forge_packet();
        self.conn.send(peer_id, 0, &wire, true);
    }

    fn set_control(&mut self, peer_id: u16, update: PlayerControlUpdate) {
        let Some(name) = self.get_player_name(peer_id) else {
            return;
        };
        if let Some(player) = self.players.get_mut(&name) {
            let _ = (player, update);
            // RemotePlayer control state is not ported yet.
        }
    }

    fn sao_update(&mut self, peer_id: u16, update: SaoUpdate) {
        let Some(name) = self.get_player_name(peer_id) else {
            return;
        };
        let Some(player) = self.players.get_mut(&name) else {
            return;
        };
        let Some(sao) = player.get_player_sao_mut() else {
            return;
        };
        // In-place SAO mutation (upstream mutates the attached PlayerSAO).
        if let Some(pos) = update.base_position {
            sao.base_position = IrrV3f::new(pos.x, pos.y, pos.z);
        }
        if let Some(pitch) = update.look_pitch {
            sao.look_pitch = pitch;
        }
        if let Some(yaw) = update.player_yaw {
            sao.yaw = yaw;
        }
    }

    fn check_movement_cheat(&mut self, peer_id: u16) -> bool {
        let _ = peer_id;
        false // movement anticheat is not ported (see README)
    }

    fn on_cheat(&mut self, peer_id: u16, what: &str) {
        let _ = peer_id;
        self.warn(&format!("anticheat: {what}"));
    }

    fn send_move_player(&mut self, peer_id: u16) {
        // `Server::SendMovePlayer`: TOCLIENT_MOVE_PLAYER (0x34) with the
        // SAO position / pitch / yaw (plain f32s on the wire).
        let Some(name) = self.get_player_name(peer_id) else {
            return;
        };
        let Some(player) = self.players.get(&name) else {
            return;
        };
        let Some(sao) = player.get_player_sao() else {
            return;
        };
        let data = ToClientMovePlayer {
            position: NetV3f::new(sao.base_position.x, sao.base_position.y, sao.base_position.z),
            pitch: sao.look_pitch,
            yaw: sao.yaw,
        }
        .serialize();
        self.conn.send(peer_id, 0, &data, true);
    }

    fn set_hp(&mut self, peer_id: u16, hp: i32, reason: &str) {
        let Some(name) = self.get_player_name(peer_id) else {
            return;
        };
        let _ = reason;
        let Some(player) = self.players.get_mut(&name) else {
            return;
        };
        let Some(sao) = player.get_player_sao_mut() else {
            return;
        };
        sao.set_hp_raw(hp.clamp(0, u16::MAX as i32) as u16);
    }

    fn got_block(&mut self, peer_id: u16, pos: NetV3s16) {
        // `RemoteClient::GotBlock` (the block transfer completed)
        if let Some(client) = self.clients.get_mut(&peer_id) {
            client.block_send.got_block(IrrV3s16::new(pos.x, pos.y, pos.z));
        }
    }

    fn set_block_not_sent(&mut self, peer_id: u16, pos: NetV3s16) {
        // `RemoteClient::SetBlockNotSent` (DeletedBlocks handling)
        if let Some(client) = self.clients.get_mut(&peer_id) {
            client.block_send.set_block_not_sent(IrrV3s16::new(pos.x, pos.y, pos.z));
        }
    }

    fn is_block_on_wire(&self, peer_id: u16, blockpos: NetV3s16) -> bool {
        self.clients
            .get(&peer_id)
            .map(|c| {
                c.block_send
                    .is_block_on_wire(IrrV3s16::new(blockpos.x, blockpos.y, blockpos.z))
            })
            .unwrap_or(false)
    }

    fn enqueue_block_emerge(&mut self, peer_id: u16, blockpos: NetV3s16, generate: bool) {
        // `m_emerge->enqueueBlockEmerge` — the emerge queue lives on the
        // server now and `step` drives the pipeline.
        self.emerge.enqueue_block_emerge(
            peer_id,
            IrrV3s16::new(blockpos.x, blockpos.y, blockpos.z),
            generate,
        );
    }

    fn get_node(&self, pos: NetV3s16) -> Option<NodeView> {
        let mut env = self.env.borrow_mut();
        let ipos = IrrV3s16::new(pos.x, pos.y, pos.z);
        let (node, ok) = env.get_map().get_node(ipos);
        if ok {
            Some(NodeView { content: node.get_content() })
        } else {
            None
        }
    }

    fn send_addnode(&mut self, peer_id: u16, pos: NetV3s16) {
        // `fixupNodePrediction`'s SendAddNode: `TOCLIENT_ADDNODE` (0x21)
        // with the node's current state and the clear-metadata flag.
        let node = self.node_at(pos).unwrap_or_default();
        let mut pkt = NetworkPacket::new(TOCLIENT_ADDNODE);
        pkt.put_v3s16(pos);
        pkt.put_u16(node.param0);
        pkt.put_u8(node.get_param1());
        pkt.put_u8(node.get_param2());
        pkt.put_u8(0); // clear metadata
        let wire = pkt.old_forge_packet();
        self.conn.send(peer_id, 0, &wire, true);
    }

    fn set_inventory_modified(&mut self, loc: &InventoryLocation) {
        self.set_inventory_location_modified(loc);
    }

    fn set_inventory_list_modified(&mut self, loc: &InventoryLocation, _list: &str) {
        self.set_inventory_location_modified(loc);
    }

    fn check_detached_inventory_access(&self, loc: &InventoryLocation, name: &str) -> bool {
        let _ = (loc, name);
        // Upstream checks the detached inventory's owner ("only the owner
        // can access a player-specific detached inventory"); detached
        // inventory ownership metadata is not ported yet.
        true
    }

    fn apply_inventory_action(&mut self, peer_id: u16, player_name: &str, action: &InventoryAction) {
        // `Server::handleCommand_InventoryAction` -> `mgr->applyAction`:
        // apply the action over the live inventories through the
        // `player_inventory` port, then re-send the player inventory.
        match action {
            InventoryAction::Move {
                move_somewhere,
                count,
                from_inv,
                from_list,
                from_i,
                to_inv,
                to_list,
                to_i,
            } => {
                let from = net_loc_to_map_loc(from_inv);
                let to = net_loc_to_map_loc(to_inv);
                crate::player_inventory::apply_move_action(
                    self,
                    player_name,
                    *move_somewhere,
                    *count,
                    &from,
                    from_list,
                    *from_i,
                    &to,
                    to_list,
                    *to_i,
                );
            }
            InventoryAction::Drop {
                count,
                from_inv,
                from_list,
                from_i,
            } => {
                let from = net_loc_to_map_loc(from_inv);
                crate::player_inventory::apply_drop_action(self, *count, &from, from_list, *from_i);
            }
            InventoryAction::Craft { count, craft_inv } => {
                let inv = net_loc_to_map_loc(craft_inv);
                crate::player_inventory::apply_craft_action(self, player_name, *count, &inv);
            }
        }
        // Upstream sends the (incremental) inventory after each action.
        self.send_player_inventory(peer_id, true, true);
    }

    fn check_interact_distance(&mut self, peer_id: u16, d: f32, what: &str) -> bool {
        // `Server::checkInteractDistance`: the wielded item's reach * BS,
        // plus the maximal supported node extents (sqrt(3) * 1.5 ≅ 2.6 * BS).
        const BS: f32 = 10.0;
        let max_d = {
            let itemdef = &self.registries.borrow().itemdef;
            let hand = InvItemStack::new("", 0, 0, itemdef);
            let wielded = match self.wielded_item(peer_id) {
                Some((_, stack)) => stack,
                None => InvItemStack::new("", 0, 0, itemdef),
            };
            BS * get_tool_range(&wielded, &hand, itemdef)
        };
        if d > max_d + 2.6 * BS {
            self.warn(&format!(
                "Player {} tried to access {what} from too far: d={d}, max_d={max_d}; ignoring.",
                self.get_player_name(peer_id).unwrap_or_default()
            ));
            self.cheat_fired(peer_id, "interacted_too_far");
            return false;
        }
        true
    }

    fn anticheat_interaction_enabled(&self) -> bool {
        true // upstream default: AC_INTERACTION on
    }

    fn anticheat_digging_enabled(&self) -> bool {
        true // upstream default: AC_DIGGING on
    }

    fn get_active_object(&self, object_id: u16) -> Option<ActiveObjectView> {
        let mut env = self.env.borrow_mut();
        env.get_active_object_rc(object_id).map(|obj| {
            let o = obj.borrow();
            let p = o.get_base_position();
            ActiveObjectView { id: object_id, base_position: NetV3f::new(p.x, p.y, p.z) }
        })
    }

    fn node_on_punch(
        &mut self,
        peer_id: u16,
        pos: NetV3s16,
        node: NodeView,
        pointed: &PointedThing,
    ) {
        // `ScriptApiNode::node_on_punch`: registered_items[name].on_punch
        // (default: core.node_punch → registered_on_punchnodes), with an
        // ObjectRef-less puncher (nil; the ObjectRef class is a later wave,
        // see README).
        let _ = peer_id;
        let Some(full) = self.node_at(pos) else { return };
        let name = self.node_def_name(node.content);
        let lua = self.base.lua();
        let built = (
            table3(lua, pos.x, pos.y, pos.z),
            node_table(lua, &name, &full),
            pointed_table(lua, pointed),
        );
        let puncher = self.player_ref_value(peer_id);
        let args: Vec<mlua::Value> = match built {
            (Ok(p), Ok(n), Ok(pt)) => vec![mlua::Value::Table(p), mlua::Value::Table(n), puncher, mlua::Value::Table(pt)],
            (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => {
                self.warn(&format!("node_on_punch: arg build failed: {e}"));
                return;
            }
        };
        if let Err(e) = self.call_item_callback(&name, "on_punch", args) {
            self.warn(&format!("node_on_punch: {}", e.message));
        }
        self.apply_object_changes(peer_id);
    }

    fn node_on_dig(&mut self, peer_id: u16, pos: NetV3s16, node: NodeView) {
        // `ScriptApiNode::node_on_dig`: registered_items[name].on_dig
        // (default: core.node_dig) with an ObjectRef-less digger (nil).
        // The callback removes the node via core.remove_node and fires
        // on_dignode in Lua.
        let _ = peer_id;
        let Some(full) = self.node_at(pos) else { return };
        let name = self.node_def_name(node.content);
        let lua = self.base.lua();
        let built = (
            table3(lua, pos.x, pos.y, pos.z),
            node_table(lua, &name, &full),
        );
        let digger = self.player_ref_value(peer_id);
        let args: Vec<mlua::Value> = match built {
            (Ok(p), Ok(n)) => vec![mlua::Value::Table(p), mlua::Value::Table(n), digger],
            (Err(e), _) | (_, Err(e)) => {
                self.warn(&format!("node_on_dig: arg build failed: {e}"));
                return;
            }
        };
        if let Err(e) = self.call_item_callback(&name, "on_dig", args) {
            self.warn(&format!("node_on_dig: {}", e.message));
        }
        self.apply_object_changes(peer_id);
    }

    fn no_cheat_dig_start(&mut self, peer_id: u16, pos: NetV3s16) {
        // `PlayerSAO::noCheatDigStart`.
        if let Some(name) = self.get_player_name(peer_id) {
            self.nocheat
                .entry(name)
                .or_default()
                .start(IrrV3s16::new(pos.x, pos.y, pos.z));
        }
    }

    fn check_dig_anticheat(
        &mut self,
        peer_id: u16,
        pos: NetV3s16,
        node: NodeView,
    ) -> bool {
        // The INTERACT_DIGGING_COMPLETED anticheat body (upstream
        // handleCommand_Interact): nocheat position match, diggability with
        // the wielded tool (hand fallback) and the dig lag pool.
        let Some(name) = self.get_player_name(peer_id) else {
            return false;
        };
        let p_under = IrrV3s16::new(pos.x, pos.y, pos.z);
        let mut cheats: Vec<&str> = Vec::new();
        let mut notices: Vec<String> = Vec::new();

        // Diggability with the wielded tool (hand fallback), before the
        // nocheat-state borrow.
        let params = {
            let groups = self.registries.borrow().nodedef.get(node.content).groups.clone();
            let itemdef = &self.registries.borrow().itemdef;
            let (wielded, hand) = self.wielded_and_hand(peer_id, itemdef);
            let tp = wielded.get_tool_capabilities(itemdef, Some(&hand));
            let mut params = get_dig_params(&groups, &tp, wielded.wear);
            if !params.diggable {
                let hand_tp = hand.get_tool_capabilities(itemdef, None);
                params = get_dig_params(&groups, &hand_tp, hand.wear);
            }
            params
        };

        let mut is_valid = true;
        {
            let st = self.nocheat.entry(name.clone()).or_default();
            let nocheat_p = st.pos;
            let nocheat_t = st.time;
            st.end();
            if nocheat_p != p_under {
                notices.push(format!(
                    "Server: {name} started digging {nocheat_p:?} and completed digging {p_under:?}; not digging."
                ));
                cheats.push("finished_unknown_dig");
                is_valid = false;
            } else if !params.diggable {
                notices.push(format!(
                    "Server: {name} completed digging {p_under:?}, which is not diggable with tool; not digging."
                ));
                cheats.push("dug_unbreakable");
                is_valid = false;
            } else if params.time > 2.0 && nocheat_t * 1.2 > params.time {
                // Clean and long dig: grab time from pool, result ignored.
                st.dig_pool.grab(params.time);
            } else if st.dig_pool.grab(params.time) {
                // All is good.
            } else {
                notices.push(format!(
                    "Server: {name} completed digging {p_under:?} too fast; not digging."
                ));
                cheats.push("dug_too_fast");
                is_valid = false;
            }
        }
        for notice in notices {
            self.warn(&notice);
        }
        for cheat in cheats {
            self.cheat_fired(peer_id, cheat);
        }
        is_valid
    }

    fn item_node_placement_prediction(&mut self, peer_id: u16) -> bool {
        // `had_prediction = !wielded itemdef.node_placement_prediction.empty()`
        let Some((_, stack)) = self.wielded_item(peer_id) else {
            return false;
        };
        !self.registries.borrow().itemdef.get(&stack.name).node_placement_prediction.is_empty()
    }

    fn item_on_place(&mut self, peer_id: u16, pointed: &PointedThing) -> bool {
        // `ScriptApiItem::item_OnPlace`: registered_items[name].on_place
        // (default: core.item_place) with an ObjectRef-less placer shim
        // (get_player_name / get_player_control / get_pos) so the builtin
        // node-metatable path — including the pointed node's
        // on_rightclick — runs unchanged.
        let Some((idx, stack)) = self.wielded_item(peer_id) else {
            return false;
        };
        let itemname = stack.name.clone();
        let lua = self.base.lua();
        let placer = self.player_ref_value(peer_id);
        let Ok(stack_value) = itemstack_table(lua, &stack) else {
            self.warn("item_on_place: stack build failed");
            return false;
        };
        let Ok(pointed_value) = pointed_table(lua, pointed) else {
            return false;
        };
        let args: Vec<mlua::Value> = vec![
            mlua::Value::Table(stack_value),
            placer,
            mlua::Value::Table(pointed_value),
        ];
        let ret = match self.call_item_callback(&itemname, "on_place", args) {
            Ok(Some(ret)) => ret,
            Ok(None) => return false, // no callback
            Err(e) => {
                self.warn(&format!("item_on_place: {}", e.message));
                return false;
            }
        };
        self.apply_returned_stack(peer_id, idx, ret);
        self.apply_object_changes(peer_id);
        true
    }

    fn item_on_use(&mut self, peer_id: u16, pointed: &PointedThing) -> bool {
        // `ScriptApiItem::item_OnUse` with a real player ObjectRef.
        let Some((idx, stack)) = self.wielded_item(peer_id) else {
            return false;
        };
        let itemname = stack.name.clone();
        let lua = self.base.lua();
        let Ok(stack_value) = itemstack_table(lua, &stack) else {
            return false;
        };
        let Ok(pointed_value) = pointed_table(lua, pointed) else {
            return false;
        };
        let user = self.player_ref_value(peer_id);
        let args: Vec<mlua::Value> = vec![
            mlua::Value::Table(stack_value),
            user,
            mlua::Value::Table(pointed_value),
        ];
        let ret = match self.call_item_callback(&itemname, "on_use", args) {
            Ok(Some(ret)) => ret,
            Ok(None) => return false,
            Err(e) => {
                self.warn(&format!("item_on_use: {}", e.message));
                return false;
            }
        };
        self.apply_returned_stack(peer_id, idx, ret);
        self.apply_object_changes(peer_id);
        true
    }

    fn item_on_secondary_use(&mut self, peer_id: u16, pointed: &PointedThing) -> bool {
        // `ScriptApiItem::item_OnSecondaryUse` with a real player ObjectRef.
        let Some((idx, stack)) = self.wielded_item(peer_id) else {
            return false;
        };
        let itemname = stack.name.clone();
        let lua = self.base.lua();
        let Ok(stack_value) = itemstack_table(lua, &stack) else {
            return false;
        };
        let Ok(pointed_value) = pointed_table(lua, pointed) else {
            return false;
        };
        let user = self.player_ref_value(peer_id);
        let args: Vec<mlua::Value> = vec![
            mlua::Value::Table(stack_value),
            user,
            mlua::Value::Table(pointed_value),
        ];
        let ret = match self.call_item_callback(&itemname, "on_secondary_use", args) {
            Ok(Some(ret)) => ret,
            Ok(None) => return false,
            Err(e) => {
                self.warn(&format!("item_on_secondary_use: {}", e.message));
                return false;
            }
        };
        self.apply_returned_stack(peer_id, idx, ret);
        self.apply_object_changes(peer_id);
        true
    }

    fn right_click_object(&mut self, peer_id: u16, object_id: u16) {
        // `pointed_object->rightClick(playersao)` (serverpackethandler.cpp
        // INTERACT_PLACE over a pointed object): the LuaEntitySAO dispatches
        // `entity:on_rightclick(clicker)` through the script hooks.
        self.sync_player_object(peer_id);
        let mut env = self.env.borrow_mut();
        let Some(sao) = env.get_active_object_rc(object_id) else {
            return;
        };
        let clicker = env.get_active_object_rc(peer_id);
        let mut env_ref = &mut *env;
        sao.borrow_mut().right_click(env_ref, clicker.as_ref());
    }

    fn punch_object(&mut self, peer_id: u16, object_id: u16, _pointed: &PointedThing) {
        // `Server::handleCommand_Interact` INTERACT_START_DIGGING over a
        // pointed object (serverpackethandler.cpp): tool caps from the
        // wielded item, direction from the puncher's eye to the object,
        // `pointed_object->punch(dir, toolcap, playersao, time, wear)`, then
        // the returned wear onto the wielded slot.
        self.sync_player_object(peer_id);
        let (tool, hand) = {
            let itemdef = self.registries.borrow();
            let (tool, hand) = self.wielded_and_hand(peer_id, &itemdef.itemdef);
            (tool.clone(), hand.clone())
        };
        let toolcap = {
            let itemdef = self.registries.borrow();
            tool.get_tool_capabilities(&itemdef.itemdef, Some(&hand))
        };
        let initial_wear = tool.wear;
        let name = self.get_player_name(peer_id);
        let tflp = name
            .as_ref()
            .and_then(|n| self.time_from_last_punch.get(n).copied())
            .unwrap_or(0.0);

        let mut env = self.env.borrow_mut();
        let Some(sao) = env.get_active_object_rc(object_id) else {
            return;
        };
        let puncher = env.get_active_object_rc(peer_id);
        let dir = {
            let obj_pos = sao.borrow().get_base_position();
            let eye = self
                .player_sao_view(peer_id)
                .map(|v| v.eye_position)
                .unwrap_or(NetV3f::new(obj_pos.x, obj_pos.y, obj_pos.z));
            let dx = obj_pos.x - eye.x;
            let dy = obj_pos.y - eye.y;
            let dz = obj_pos.z - eye.z;
            let len = (dx * dx + dy * dy + dz * dz).sqrt();
            if len > 0.0001 {
                luanti_map::irr_math::V3f::new(dx / len, dy / len, dz / len)
            } else {
                luanti_map::irr_math::V3f::new(0.0, 0.0, 1.0)
            }
        };
        let wear = {
            let mut env_ref = &mut *env;
            let mut sao_ref = sao.borrow_mut();
            sao_ref.punch(env_ref, dir, &toolcap, puncher.as_ref(), tflp, initial_wear)
        };
        // PlayerSAO::resetTimeFromLastPunch
        if let Some(n) = name {
            self.time_from_last_punch.insert(n, 0.0);
        }
        drop(env);
        // Callback may have changed the item: re-read and add the wear
        // (upstream `selected_item.addWear(wear, m_itemdef)`).
        if let Some((_, mut stack)) = self.wielded_item(peer_id) {
            let changed = {
                let itemdef = self.registries.borrow();
                stack.add_wear(wear as i32, &itemdef.itemdef)
            };
            if changed {
                let itemstring = itemstack_itemstring(&stack);
                self.set_wielded_itemstring(peer_id, &itemstring);
            }
        }
        self.apply_object_changes(peer_id);
    }

    fn set_time_from_building(&mut self, peer_id: u16, value: f32) {
        if let Some(c) = self.clients.get_mut(&peer_id) {
            c.time_from_building = value;
        }
    }

    fn send_inventory(&mut self, peer_id: u16) {
        // `Server::SendInventory` (incremental; skip_wield_anim false).
        self.send_player_inventory(peer_id, true, false);
    }

    // --- auth / SRP state ---

    fn client_enc_pwd(&self, peer_id: u16) -> String {
        self.clients.get(&peer_id).map(|c| c.enc_pwd.clone()).unwrap_or_default()
    }

    fn client_allowed_auth_mechs(&self, peer_id: u16) -> u32 {
        self.clients.get(&peer_id).map(|c| c.allowed_auth_mechs).unwrap_or(0)
    }

    fn client_chosen_mech(&self, peer_id: u16) -> u32 {
        self.clients.get(&peer_id).map(|c| c.chosen_mech).unwrap_or(0)
    }

    fn set_client_chosen_mech(&mut self, peer_id: u16, mech: u32) {
        if let Some(c) = self.clients.get_mut(&peer_id) {
            c.chosen_mech = mech;
        }
    }

    fn reset_client_chosen_mech(&mut self, peer_id: u16) {
        if let Some(c) = self.clients.get_mut(&peer_id) {
            c.chosen_mech = 0;
        }
    }

    fn client_create_player_on_auth_success(&self, peer_id: u16) -> bool {
        self.clients
            .get(&peer_id)
            .map(|c| c.create_player_on_auth_success)
            .unwrap_or(false)
    }

    fn set_client_create_player_on_auth_success(&mut self, peer_id: u16, value: bool) {
        if let Some(c) = self.clients.get_mut(&peer_id) {
            c.create_player_on_auth_success = value;
        }
    }

    /// `m_script->createAuth` — the default handler writes the entry into
    /// the auth database with the `default_privs`.
    fn create_auth(&mut self, name: &str, encpwd: &str) {
        let mut entry = AuthEntry::default();
        entry.name = name.to_string();
        entry.password = encpwd.to_string();
        let defaults = self
            .settings
            .get_no_ex("default_privs")
            .unwrap_or_else(|| "interact, shout".to_string());
        entry.privileges = defaults
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        entry.last_login = self.base.clock().borrow().now_epoch_secs();
        self.auth_db.borrow_mut().create_auth(&mut entry);
    }

    fn on_authplayer(&mut self, name: &str, _addr_s: &str, success: bool) {
        if success {
            self.ensure_player(name);
            // on_authplayer Lua callback is not wired yet.
            self.record_unported("on_authplayer Lua callback");
        }
    }

    fn set_password(&mut self, name: &str, encpwd: &str) -> bool {
        let entry = self.auth_db.borrow_mut().get_auth(name);
        if let Some(mut entry) = entry {
            entry.password = encpwd.to_string();
            self.auth_db.borrow_mut().save_auth(&entry)
        } else {
            false
        }
    }

    fn disallow_empty_password(&self) -> bool {
        self.settings.get_bool_no_ex("disallow_empty_password")
    }

    fn set_client_srp_auth_data(&mut self, peer_id: u16, data: Option<SrpVerifier>) {
        if let Some(c) = self.clients.get_mut(&peer_id) {
            c.srp_auth = data;
        }
    }

    fn client_srp_auth_data(&self, peer_id: u16) -> Option<SrpVerifier> {
        self.clients.get(&peer_id).and_then(|c| c.srp_auth.clone())
    }

    /// `Server::acceptAuth`: send TOCLIENT_AUTH_ACCEPT + client event.
    fn accept_auth(&mut self, peer_id: u16, for_sudo: bool) {
        if for_sudo {
            // TOCLIENT_ACCEPT_SUDO_MODE is not ported as a packet struct.
            self.record_unported("TOCLIENT_ACCEPT_SUDO_MODE");
            return;
        }
        let map_seed = self
            .settings
            .get_no_ex("fixed_map_seed")
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0);
        let send_interval = self
            .settings
            .get_float_no_ex("dedicated_server_step")
            .unwrap_or(0.09);
        let sudo_mechs = AuthMechanism::SRP.bits() | AuthMechanism::LEGACY_PASSWORD.bits();
        let resp = ToClientAuthAccept {
            unused_pos: NetV3f::new(0.0, 0.0, 0.0),
            map_seed,
            recommended_send_interval: send_interval,
            auth_mechs_sudo: sudo_mechs,
        }
        .serialize();
        self.send_packet(peer_id, &resp);
        self.client_event(peer_id, ClientStateEvent::AuthAccept);
    }

    fn deny_sudo_access(&mut self, peer_id: u16) {
        let _ = peer_id;
        self.record_unported("TOCLIENT_DENY_SUDO_MODE");
    }

    fn warn(&mut self, message: &str) {
        Server::warn(self, message);
    }

    fn unported_command(&mut self, peer_id: u16, name: &str) {
        let _ = peer_id;
        self.record_unported(&format!("command {name}"));
    }

    fn set_client_version_info(
        &mut self,
        peer_id: u16,
        major: u8,
        minor: u8,
        patch: u8,
        full_ver: &str,
        formspec_version: u16,
    ) {
        let name = self.clients.get(&peer_id).map(|c| c.name.clone());
        if let Some(c) = self.clients.get_mut(&peer_id) {
            let full = format!("{full_ver}\x01{major}.{minor}.{patch}");
            c.version_major = major;
            c.version_minor = minor;
            c.version_patch = patch;
            c.full_version = full;
        }
        if let Some(name) = name {
            if let Some(player) = self.players.get_mut(&name) {
                player.formspec_version = formspec_version;
            }
        }
    }

    /// `Server::handleCommand_ClientReady` after the version parse: the
    /// stage-two init (the player + PlayerSAO already exist from
    /// AuthAccept), `CSE_SetClientReady` (state → Active) and the
    /// player-list init packet.
    fn on_client_ready(&mut self, peer_id: u16) {
        let Some(name) = self.get_player_name(peer_id) else {
            return;
        };
        self.ensure_player(&name);
        self.register_player_sao(peer_id);
        self.client_event(peer_id, ClientStateEvent::SetClientReady);
        self.clients_ready.push(peer_id);

        // Player list init to the joining client (upstream sends
        // TOCLIENT_UPDATE_PLAYER_LIST with PLAYER_LIST_INIT).
        let players: Vec<String> = self.clients.values().map(|c| c.name.clone()).filter(|n| !n.is_empty()).collect();
        let mut pkt = NetworkPacket::new(TOCLIENT_UPDATE_PLAYER_LIST);
        pkt.put_u8(PLAYER_LIST_INIT);
        pkt.put_u16(players.len() as u16);
        for name in &players {
            let _ = pkt.put_string16(name.as_bytes());
        }
        self.send_packet(peer_id, &pkt.old_forge_packet());

        // `on_joinplayer` script callback (upstream
        // `ScriptApiServer::on_joinplayer(playersao, last_login)`): fire the
        // registered callbacks with the player ObjectRef and the stored
        // last-login timestamp (0 when the account has never logged in).
        let last_login = self
            .auth_db
            .borrow_mut()
            .get_auth(&name)
            .map(|e| e.last_login)
            .unwrap_or(0);
        // Status-line inputs the builtin join callback reads.
        {
            let bridge = self.bridge.borrow_mut();
            *bridge.uptime_secs.borrow_mut() = self.uptime as u64;
            *bridge.max_lag.borrow_mut() = self.env.borrow().get_max_lag_estimate();
        }
        let player_ref = self.player_ref_value(peer_id);
        let lua = self.base.lua();
        let hook = lua
            .load(
                r#"
                local player, last_login = ...
                if core.registered_on_joinplayers then
                    core.run_callbacks(core.registered_on_joinplayers, 0, player, last_login)
                end
                "#,
            )
            .set_name("=on_joinplayer");
        if let Err(e) = hook.call::<()>((player_ref, mlua::Value::Integer(last_login))) {
            self.warn(&format!(
                "on_joinplayer: {}",
                luanti_script::common::c_internal::lua_error_to_string(e)
            ));
        }
        // Record the join for observability.
        self.on_joinplayer_log.push(name);
    }

    fn on_request_media(&mut self, peer_id: u16, names: &[String]) {
        // `Server::handleCommand_RequestMedia` with the empty media set:
        // every requested name is unknown, so nothing is ever sent back and
        // the client's media downloader finishes on the empty announcement.
        if self.client_state(peer_id) < ClientState::DefinitionsSent {
            return;
        }
        for name in names {
            self.media_unknown_requests.push(name.clone());
        }
    }
}

/// `push_v3s16` (c_converter.cpp): `{x=, y=, z=}`.
fn table3(
    lua: &mlua::Lua,
    x: i16,
    y: i16,
    z: i16,
) -> mlua::Result<mlua::Table> {
    let t = lua.create_table()?;
    t.raw_set("x", x)?;
    t.raw_set("y", y)?;
    t.raw_set("z", z)?;
    Ok(t)
}

/// `pushnode` (c_content.cpp): `{name=, param1=, param2=}`.
fn node_table(
    lua: &mlua::Lua,
    nodename: &str,
    node: &luanti_map::mapnode::MapNode,
) -> mlua::Result<mlua::Table> {
    let t = lua.create_table()?;
    t.raw_set("name", nodename)?;
    t.raw_set("param1", node.get_param1())?;
    t.raw_set("param2", node.get_param2())?;
    Ok(t)
}

/// `push_pointed_thing` (c_content.cpp, csm=false): node →
/// `{type="node", under=, above=}`; object → `{type="object"}` with the
/// `ref` field omitted (ObjectRef-less dispatch, documented); otherwise
/// `{type="nothing"}`.
fn pointed_table(lua: &mlua::Lua, pointed: &PointedThing) -> mlua::Result<mlua::Table> {
    let t = lua.create_table()?;
    match pointed.typ {
        PointedThingType::Node => {
            t.raw_set("type", "node")?;
            t.raw_set("under", table3(lua, pointed.node_undersurface.x, pointed.node_undersurface.y, pointed.node_undersurface.z)?)?;
            t.raw_set("above", table3(lua, pointed.node_abovesurface.x, pointed.node_abovesurface.y, pointed.node_abovesurface.z)?)?;
        }
        PointedThingType::Object => {
            t.raw_set("type", "object")?;
        }
        PointedThingType::Nothing => {
            t.raw_set("type", "nothing")?;
        }
    }
    Ok(t)
}

/// `LuaItemStack::create` equivalent: the builtin `ItemStack` constructor
/// accepts a table `{name=, count=, wear=}` (metadata is not carried across
/// the ObjectRef-less boundary; documented).
fn itemstack_table(
    lua: &mlua::Lua,
    stack: &InvItemStack,
) -> mlua::Result<mlua::Table> {
    let t = lua.create_table()?;
    t.raw_set("name", stack.name.as_str())?;
    t.raw_set("count", stack.count)?;
    t.raw_set("wear", stack.wear)?;
    Ok(t)
}

/// `Settings::get_bool_no_ex` convenience (upstream `Settings::getBool`).
trait SettingsBool {
    fn get_bool_no_ex(&self, name: &str) -> bool;
}

impl SettingsBool for UtilSettings {
    fn get_bool_no_ex(&self, name: &str) -> bool {
        self.get_bool(name).unwrap_or(false)
    }
}




/* ---------------------------------------------------------------------- */
/* Inventory host + location conversion (serverinventorymgr port)          */
/* ---------------------------------------------------------------------- */

/// `InventoryLocation` conversion: the net crate's handler type to the
/// map crate's canonical one.
fn net_loc_to_map_loc(loc: &InventoryLocation) -> MapInventoryLocation {
    match loc {
        InventoryLocation::Undefined => MapInventoryLocation::Invalid,
        InventoryLocation::CurrentPlayer => MapInventoryLocation::CurrentPlayer,
        InventoryLocation::Player(name) => MapInventoryLocation::Player(name.clone()),
        InventoryLocation::NodeMeta(p) => MapInventoryLocation::NodeMeta {
            p: IrrV3s16::new(p.x, p.y, p.z),
        },
        InventoryLocation::Detached(name) => MapInventoryLocation::Detached(name.clone()),
    }
}

/// `ServerInventoryManager::getInventory` over the live server: players'
/// inventories live in [`Server::players`], detached inventories in the
/// script engine's `ServerInventoryMgr` (the same store InvRef writes to).
/// `NodeMeta` locations do not resolve (node metadata inventories are
/// string-backed in the port; recorded as a gap by the callers).
impl<T: Transport> crate::player_inventory::InventoryHost for Server<T> {
    fn with_inventory<R>(
        &mut self,
        loc: &MapInventoryLocation,
        f: impl FnOnce(&mut luanti_map::inventory::Inventory) -> R,
    ) -> Option<R> {
        match loc {
            MapInventoryLocation::Player(name) => self
                .players
                .get_mut(name)
                .map(|player| f(&mut player.inventory)),
            MapInventoryLocation::Detached(_) => {
                let invs = self.base.inventories();
                let mut invs = invs.borrow_mut();
                invs.inventory_mut(loc).map(f)
            }
            _ => None,
        }
    }

    fn itemdef(&self) -> luanti_map::itemdef::ItemDefManager {
        self.registries.borrow().itemdef.clone()
    }

    fn craft_result(
        &mut self,
        input: &mut luanti_map::craftdef::CraftInput,
        output: &mut luanti_map::craftdef::CraftOutput,
        replacements: &mut Vec<luanti_map::inventory::ItemStack>,
        decrement_input: bool,
    ) -> bool {
        let registries = self.registries.borrow();
        registries.craftdef.get_craft_result(
            input,
            output,
            replacements,
            decrement_input,
            &registries.itemdef,
        )
    }

    fn set_inventory_modified(&mut self, loc: &MapInventoryLocation) {
        match loc {
            MapInventoryLocation::Player(name) => {
                if let Some(player) = self.players.get_mut(name) {
                    player.set_modified(true);
                    player.inventory.set_modified(true);
                }
            }
            MapInventoryLocation::Detached(_) => {
                let invs = self.base.inventories();
                invs.borrow_mut().set_inventory_modified(loc);
            }
            _ => {
                self.record_unported("node metadata inventory modified dispatch");
            }
        }
    }

    fn record_gap(&mut self, what: &str) {
        self.record_unported(&format!("inventory: {what}"));
    }
}
