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
use luanti_map::remoteplayer::RemotePlayer;
use luanti_map::serverenvironment::ServerEnvironment;
use luanti_map::shutdown_state::{ShutdownMessenger, ShutdownState};
use luanti_net::chat::{ChatMessage, ChatMessageType};
use luanti_util::string::{utf8_to_wide, wide_to_utf8};
use luanti_net::connection::{Connection, ConnectionEventType, PEER_ID_INEXISTENT};
use luanti_net::serverhandler::{
    process_data, AuthMechanism, ClientState, ClientStateEvent,
    ActiveObjectView, InventoryAction, InventoryLocation, NodeView, PlayerControlUpdate,
    PointedThing, SaoUpdate, SaoView, ServerPacketHandlerEnv, SER_FMT_VER_INVALID,
};
use luanti_net::serverpackets::{NetworkPacket, ToClientAuthAccept};
use luanti_net::socket::Transport;
use luanti_net::auth::encode_srp_verifier;
use luanti_script::builtin_boot::{boot_builtin, BuiltinMode};
use luanti_script::cpp_api::l_env::EnvScriptIface;
use luanti_script::cpp_api::l_item::ContentRegistries;
use luanti_script::cpp_api::s_base::ScriptApiBase;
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
use luanti_map::irr_math::{V3f as IrrV3f, V3s16 as IrrV3s16};
use luanti_map::itemdef::ItemDefManagerLike;
use luanti_util::vector::{V3f as NetV3f, V3s16 as NetV3s16};
use std::collections::BTreeSet;

const ALG: SrpHashAlgorithm = SrpHashAlgorithm::Sha256;
const NG: SrpNgType = SrpNgType::Ng2048;

/// `TOCLIENT_CHAT_MESSAGE` (networkprotocol.h; not in the ported
/// ToClientCommand subset).
pub const TOCLIENT_CHAT_MESSAGE: u16 = 0x0D;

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
/// (`luaentity_*`, object references). The Lua entity scripting surface
/// is a later wave; the hooks are recorded so tests can observe the
/// environment's calls without a stub pretending to work.
#[derive(Default)]
pub struct ScriptBridge {
    pub recorded: std::cell::RefCell<Vec<String>>,
}

impl luanti_map::serveractiveobject::ServerEnvironmentScript for ScriptBridge {
    fn add_object_reference(&mut self, id: u16) {
        self.recorded.borrow_mut().push(format!("add_object_reference({id})"));
    }
    fn remove_object_reference(&mut self, id: u16) {
        self.recorded.borrow_mut().push(format!("remove_object_reference({id})"));
    }
    fn luaentity_add(&mut self, id: u16, name: &str) -> bool {
        self.recorded.borrow_mut().push(format!("luaentity_add({id},{name})"));
        false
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

        // Map + environment (script hooks record-only until the entity wave).
        let gamedef: Rc<RefCell<dyn GameDef>> = registries.clone();
        let map = Map::new(gamedef);
        let active_block_mgmt = settings.get_float_no_ex("active_block_mgmt_interval").unwrap_or(2.0);
        let abm_interval = settings.get_float_no_ex("abm_interval").unwrap_or(1.0);
        let nodetimer_interval = settings.get_float_no_ex("nodetimer_interval").unwrap_or(0.2);
        let env = Rc::new(RefCell::new(ServerEnvironment::new(
            map,
            Box::new(ScriptBridge::default()),
            active_block_mgmt,
            abm_interval,
            nodetimer_interval,
        )));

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

        // Boot builtin (INIT = "game").
        boot_builtin(&base, &builtin, BuiltinMode::Game)
            .map_err(|e| ServerError(format!("builtin boot failed: {}", e.message)))?;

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

        // Auth + player backends (auth_backend / player_backend settings).
        let auth_backend = settings.get_no_ex("auth_backend").unwrap_or_else(|| "files".into());
        let auth_db: Rc<RefCell<dyn AuthDatabase>> = match auth_backend.as_str() {
            "sqlite3" => {
                let db = AuthDatabaseSqlite3::new(&world)
                    .map_err(|e| ServerError(format!("auth db open failed: {e}")))?;
                Rc::new(RefCell::new(db))
            }
            _ => Rc::new(RefCell::new(AuthDatabaseFiles::new(&world))),
        };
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
        };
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

        // Script globalsteps (upstream ScriptApiEnv::environment_step).
        self.run_globalsteps(dtime)?;

        // Environment step (ABMs, LBMs, timers, active blocks).
        self.env.borrow_mut().step(dtime);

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

    /// Record a not-yet-ported upstream path (see README omissions).
    pub fn record_unported(&mut self, what: &str) {
        let key = what.to_string();
        if !self.unported.iter().any(|s| *s == key) {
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
            self.send_chat_packet(peer_id, message);
        }
    }

    fn send_chat_packet(&mut self, peer_id: u16, message: &str) {
        let mut pkt = NetworkPacket::new(TOCLIENT_CHAT_MESSAGE);
        let msg = ChatMessage::with_type(
            ChatMessageType::System,
            utf8_to_wide(message),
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

    /// Player creation on successful auth (`Server::addPlayer` +
    /// `ServerEnvironment::loadPlayer`).
    fn ensure_player(&mut self, name: &str) {
        if self.players.contains_key(name) {
            return;
        }
        let mut player = RemotePlayer::new(name);
        if !self.player_db.borrow_mut().load_player(&mut player) {
            // New player: a default PlayerSAO is required by the player
            // persistence layer (upstream spawns one in addPlayer).
            player.set_player_sao(Default::default());
        }
        self.players.insert(name.to_string(), player);
    }

    pub fn on_peer_removed(&mut self, peer_id: u16) {
        if let Some(client) = self.clients.remove(&peer_id) {
            if !client.name.is_empty() {
                if let Some(mut player) = self.players.remove(&client.name) {
                    self.player_db.borrow_mut().save_player(&mut player);
                }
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
                        self.players.insert(name, player);
                    }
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

    fn deny_if_banned(&self, peer_id: u16) -> bool {
        // ban.{h,cpp} is not ported in this wave: no bans exist, so no
        // client is ever denied. (Documented omission.)
        let _ = peer_id;
        false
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
        // TOCLIENT_ITEM_DEF wire format is not ported yet (see README).
        let _ = peer_id;
        self.record_unported("TOCLIENT_ITEM_DEF");
    }

    fn send_node_def(&mut self, peer_id: u16) {
        // TOCLIENT_NODE_DEF wire format is not ported yet (see README).
        let _ = peer_id;
        self.record_unported("TOCLIENT_NODE_DEF");
    }

    fn send_media_announcement(&mut self, peer_id: u16, lang: &str) {
        // Media file list + TOSERVER_REQUEST_MEDIA are not ported.
        if let Some(c) = self.clients.get_mut(&peer_id) {
            c.lang = lang.to_string();
        }
        self.record_unported("TOCLIENT_ANNOUNCE_MEDIA");
    }

    fn set_client_lang_code(&mut self, peer_id: u16, lang: &str) {
        if let Some(c) = self.clients.get_mut(&peer_id) {
            c.lang = lang.to_string();
        }
    }

    fn send_movement(&mut self, peer_id: u16) {
        let _ = peer_id;
        self.record_unported("TOCLIENT_MOVE");
    }

    fn send_time_of_day(&mut self, peer_id: u16) {
        // TOCLIENT_TIME_OF_DAY is a flat u16/u1000 pair; not ported yet.
        let _ = peer_id;
        self.record_unported("TOCLIENT_TIME_OF_DAY");
    }

    fn send_csm_restriction_flags(&mut self, peer_id: u16) {
        let _ = peer_id;
        self.record_unported("TOCLIENT_CSM_RESTRICTION_FLAGS");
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
        let _ = (peer_id, index);
        self.record_unported("wield index update");
    }

    fn check_priv(&self, name: &str, priv_name: &str) -> bool {
        // Admin (`name` setting) has everything, like upstream
        // `checkPriv` with the "server" privilege shortcut.
        if let Some(admin) = self.settings.get_no_ex("name") {
            if admin == name {
                return true;
            }
        }
        let mut privs: Vec<String> = Vec::new();
        if let Some(entry) = self.auth_db.borrow_mut().get_auth(name) {
            privs.extend(entry.privileges);
        } else {
            let defaults = self
                .settings
                .get_no_ex("default_privs")
                .unwrap_or_else(|| "interact, shout".to_string());
            privs.extend(
                defaults
                    .split(',')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty()),
            );
        }
        privs.iter().any(|p| p == priv_name || p == "server")
    }

    fn handle_chat(&mut self, name: &str, message: &[u16]) -> Option<String> {
        // Chat commands (`/...`) are not ported: no chatcommand registry.
        let units: Vec<u32> = message.iter().map(|&c| c as u32).collect();
        let text = wide_to_utf8(&units);
        if text.starts_with('/') {
            self.record_unported("chat commands");
        }
        let _ = name;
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
        if let Some(mut sao) = self
            .players
            .get(&name)
            .and_then(|p| p.get_player_sao().cloned())
        {
            if let Some(pos) = update.base_position {
                sao.base_position = IrrV3f::new(pos.x, pos.y, pos.z);
            }
            if let Some(pitch) = update.look_pitch {
                sao.look_pitch = pitch;
            }
            if let Some(yaw) = update.player_yaw {
                sao.yaw = yaw;
            }
            if let Some(player) = self.players.get_mut(&name) {
                player.set_player_sao(sao);
            }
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
        let _ = peer_id;
        self.record_unported("TOCLIENT_MOVE_PLAYER");
    }

    fn set_hp(&mut self, peer_id: u16, hp: i32, reason: &str) {
        let Some(name) = self.get_player_name(peer_id) else {
            return;
        };
        let _ = reason;
        if let Some(mut sao) = self
            .players
            .get(&name)
            .and_then(|p| p.get_player_sao().cloned())
        {
            sao.set_hp_raw(hp.clamp(0, u16::MAX as i32) as u16);
            if let Some(player) = self.players.get_mut(&name) {
                player.set_player_sao(sao);
            }
        }
    }

    fn got_block(&mut self, peer_id: u16, pos: NetV3s16) {
        let _ = (peer_id, pos);
        // Outgoing block streaming (block send queue) is not ported.
    }

    fn set_block_not_sent(&mut self, peer_id: u16, pos: NetV3s16) {
        let _ = (peer_id, pos);
    }

    fn is_block_on_wire(&self, peer_id: u16, blockpos: NetV3s16) -> bool {
        let _ = (peer_id, blockpos);
        false
    }

    fn enqueue_block_emerge(&mut self, peer_id: u16, blockpos: NetV3s16, generate: bool) {
        let _ = (peer_id, blockpos, generate);
        self.record_unported("block emerge queue -> client streaming");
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
        let _ = (peer_id, pos);
        self.record_unported("TOCLIENT_ADD_NODE");
    }

    fn set_inventory_modified(&mut self, loc: &InventoryLocation) {
        let _ = loc;
        self.record_unported("inventory wire sync");
    }

    fn set_inventory_list_modified(&mut self, loc: &InventoryLocation, list: &str) {
        let _ = (loc, list);
        self.record_unported("inventory wire sync");
    }

    fn check_detached_inventory_access(&self, loc: &InventoryLocation, name: &str) -> bool {
        let _ = (loc, name);
        false
    }

    fn apply_inventory_action(&mut self, peer_id: u16, player_name: &str, action: &InventoryAction) {
        let _ = (peer_id, player_name, action);
        self.record_unported("inventory actions over the wire");
    }

    fn check_interact_distance(&mut self, peer_id: u16, d: f32, what: &str) -> bool {
        // Upstream compares against reach * BS with the anticheat
        // callback; the reach computation needs PlayerSAO properties.
        let _ = (peer_id, d, what);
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
        // Lua node callbacks (on_punch / on_dig) are not wired yet.
        let _ = (peer_id, pos, node, pointed);
        self.record_unported("node punch/dig Lua callbacks");
    }

    fn node_on_dig(&mut self, peer_id: u16, pos: NetV3s16, node: NodeView) {
        let _ = (peer_id, pos, node);
        self.record_unported("node punch/dig Lua callbacks");
    }

    fn no_cheat_dig_start(&mut self, peer_id: u16, pos: NetV3s16) {
        let _ = (peer_id, pos);
    }

    fn check_dig_anticheat(
        &mut self,
        peer_id: u16,
        pos: NetV3s16,
        node: NodeView,
    ) -> bool {
        let _ = (peer_id, pos, node);
        false
    }

    fn item_node_placement_prediction(&mut self, peer_id: u16) -> bool {
        let _ = peer_id;
        false
    }

    fn item_on_place(&mut self, peer_id: u16, pointed: &PointedThing) -> bool {
        let _ = (peer_id, pointed);
        self.record_unported("item OnPlace Lua callbacks");
        false
    }

    fn item_on_use(&mut self, peer_id: u16, pointed: &PointedThing) -> bool {
        let _ = (peer_id, pointed);
        self.record_unported("item OnUse Lua callbacks");
        false
    }

    fn item_on_secondary_use(&mut self, peer_id: u16, pointed: &PointedThing) -> bool {
        let _ = (peer_id, pointed);
        self.record_unported("item OnSecondaryUse Lua callbacks");
        false
    }

    fn right_click_object(&mut self, peer_id: u16, object_id: u16) {
        let _ = (peer_id, object_id);
        self.record_unported("entity right-click Lua callbacks");
    }

    fn punch_object(&mut self, peer_id: u16, object_id: u16, pointed: &PointedThing) {
        let _ = (peer_id, object_id, pointed);
        self.record_unported("entity punch Lua callbacks");
    }

    fn set_time_from_building(&mut self, peer_id: u16, value: f32) {
        if let Some(c) = self.clients.get_mut(&peer_id) {
            c.time_from_building = value;
        }
    }

    fn send_inventory(&mut self, peer_id: u16) {
        let _ = peer_id;
        self.record_unported("TOCLIENT_INVENTORY");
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


