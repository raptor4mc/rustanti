// Luanti client session slice (upstream: src/client/client.cpp — the
// connection/login/state layer: Client::connect, the auth handshake of
// client.cpp + GameFormSpec…, handleCommand_* via the ported
// clientpackets parser, block ingestion, chat/inventory state, and the
// periodic TOSERVER_PLAYERPOS sender).
//
// SPDX-License-Identifier: LGPL-2.1-or-later
#![forbid(unsafe_code)]
#![deny(clippy::unwrap_used, clippy::expect_used)]
#![allow(clippy::too_many_arguments, clippy::manual_range_contains)]

//! [`ClientSession`] drives the client half of the wire protocol against a
//! real server over any [`Transport`] (`UdpTransport` in production, the
//! loopback harness in tests):
//!
//! ```text
//! connect → TOSERVER_INIT → TOCLIENT_HELLO → (FIRST_SRP | SRP_BYTES_A)
//!   → (SRP_BYTES_S_B → SRP_BYTES_M | FIRST_SRP) → TOCLIENT_AUTH_ACCEPT
//!   → TOSERVER_INIT2 → ITEMDEF/NODEDEF/ANNOUNCE_MEDIA
//!   → TOSERVER_REQUEST_MEDIA → TOSERVER_CLIENT_READY → Active
//! ```
//!
//! Once active, the session applies received state: blocks
//! (`TOCLIENT_BLOCKDATA` → [`ClientSession::blocks`] via the real MapBlock
//! deserializer, `TOSERVER_GOTBLOCKS` acked), inventory
//! (`TOCLIENT_INVENTORY` → a real `Inventory`), chat
//! (`TOCLIENT_CHAT_MESSAGE` → [`ClientSession::chat_log`]), player
//! teleports (`TOCLIENT_MOVE_PLAYER` → [`ClientSession::position`]) —
//! and sends `TOSERVER_PLAYERPOS` on a timer with the InputState bitfield.
//!
//! Not ported here (documented omissions, no stubs): media transfer /
//! texture decode (the media pipeline is Phase C4), active-object and
//! soundspace state, sudo-mode password change, mod channels.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use luanti_map::inventory::Inventory;
use luanti_map::mapblock::MapBlock;
use luanti_map::nodedef::NodeDefManager;
use luanti_map::wire::TextCursor;
use luanti_net::clientpackets::{
    self, ChatMessageWire, ClientPacketSink, MediaFileAnnounce, MediaFileData,
};
use luanti_net::connection::Connection;
use luanti_net::serverhandler::AuthMechanism;
use luanti_net::serverpackets::{
    NetworkPacket, ToClientHello, ToClientMovePlayer, ToServerInit, ToServerInit2,
};
use luanti_net::socket::{Address, Transport};
use luanti_net::PEER_ID_SERVER;
use luanti_util::srp::{
    create_salted_verification_key, OsSecureRand, SecureRand, SrpHashAlgorithm, SrpNgType,
    SrpUser,
};
use luanti_util::vector::{V3f, V3s16};

/// Serialization version we request (upstream `SER_FMT_VER_HIGHEST_READ`).
pub const SER_FMT_VER_HIGHEST_READ: u8 = 29;
/// Minimum protocol we can talk to (`MIN_PROTOCOL_VERSION`).
pub const MIN_PROTOCOL_VERSION: u16 = 37;
/// Maximum protocol we implement (`LATEST_PROTOCOL_VERSION` of the net
/// crate at this point of the port).
pub const MAX_PROTOCOL_VERSION: u16 = 39;
/// Upstream full-version string this client reports.
pub const CLIENT_VERSION_STRING: &str = concat!("5.7.0-rustanti/", env!("CARGO_PKG_VERSION"));
/// PlayerPos send interval (the server's recommended value, initialized
/// to upstream's default until AUTH_ACCEPT overrides it).
const PLAYERPOS_INTERVAL_DEFAULT: f32 = 0.09;

/// The session's own view of the login lifecycle (upstream
/// `ClientState`/`LC_*` of the client-side state machine).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionState {
    /// Not connected / disconnected after a failed login or server quit.
    Disconnected,
    /// `connect()` issued, waiting for the SET_PEER_ID handshake.
    Connecting,
    /// INIT sent, waiting for Hello.
    HelloSent,
    /// Auth challenge/proof exchange in progress.
    AuthSent,
    /// AUTH_ACCEPT received, INIT2 sent; definitions are arriving.
    Idle,
    /// Definitions + media announced received, CLIENT_READY sent: playing.
    Active,
    /// Server denied access (`TOCLIENT_ACCESS_DENIED`).
    Denied,
}

/// A received chat message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReceivedChat {
    pub sender: String,
    pub message: String,
    /// Unix timestamp from the wire (0 when the server omits it).
    pub timestamp: u64,
}

/// Per-node game definition container for the client (mirrors the server
/// `ServerGameDef` but over the client-parsed `NodeDefManager`): what
/// `MapBlock::de_serialize` needs (`IGameDef` subset).
pub struct ClientGameDef {
    pub nodedef: NodeDefManager,
}

impl luanti_map::mapblock::GameDef for ClientGameDef {
    fn ndef(&self) -> &NodeDefManager {
        &self.nodedef
    }
    fn ndef_mut(&mut self) -> &mut NodeDefManager {
        &mut self.nodedef
    }
    fn new_inventory(&self) -> Box<dyn luanti_map::metadata::InventoryHandle> {
        Box::new(Inventory::new())
    }
    fn is_client(&self) -> bool {
        true
    }
}

/// Client-side world state: received blocks + the mesh-queue bookkeeping.
pub struct ClientWorld {
    /// The GameDef the blocks deserialize against (also fed by
    /// TOCLIENT_NODEDEF).
    pub gamedef: Rc<RefCell<ClientGameDef>>,
    /// Received blocks by block position (x, y, z) — the ported `V3s16`
    /// has no Hash/Eq impls of its own, so blocks key on the tuple.
    pub blocks: HashMap<(i16, i16, i16), MapBlock>,
    /// Received inventory state (`TOCLIENT_INVENTORY`).
    pub inventory: Option<Inventory>,
    /// Announced media files (name → sha1) awaiting the request/transfer
    /// slice (Phase C4).
    pub announced_media: Vec<MediaFileAnnounce>,
}

impl ClientWorld {
    fn create() -> Rc<RefCell<ClientGameDef>> {
        Rc::new(RefCell::new(ClientGameDef {
            nodedef: NodeDefManager::new(),
        }))
    }

    /// Block lookup by block position.
    pub fn block(&self, pos: V3s16) -> Option<&MapBlock> {
        self.blocks.get(&(pos.x, pos.y, pos.z))
    }

    /// Number of received blocks.
    pub fn block_count(&self) -> usize {
        self.blocks.len()
    }
}

/// Errors the session can surface to its caller.
#[derive(Debug)]
pub enum SessionError {
    /// Wire-level parse failure of a TOCLIENT packet.
    Parse(String),
    /// The transport/connections failed (from `Connection` send paths).
    Network(String),
}

impl std::fmt::Display for SessionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SessionError::Parse(s) => write!(f, "packet parse error: {s}"),
            SessionError::Network(s) => write!(f, "network error: {s}"),
        }
    }
}

/// The client shell session. Owns the `Connection`, the login state
/// machine, and the received world state.
pub struct ClientSession<T: Transport> {
    conn: Connection<T>,
    server_addr: Address,
    state: SessionState,

    // login parameters
    player_name: String,
    password: String,
    /// `allow_login_or_register` mode: 0 login, 1 register, 2 any.
    allow_login_or_register: u8,

    // auth state
    chosen_mech: u32,
    srp: Option<SrpUser>,
    /// Recommended PlayerPos interval from AUTH_ACCEPT.
    playerpos_interval: f32,

    // definition arrival bookkeeping (CLIENT_READY precondition)
    have_itemdefs: bool,
    have_nodedefs: bool,
    have_media_announce: bool,

    // world + player state
    pub world: ClientWorld,
    net_proto_version: u16,
    position: V3f,
    velocity: V3f,
    pitch: f32,
    yaw: f32,
    chat_log: Vec<ReceivedChat>,
    /// The last `keys_bitset` sent with PlayerPos (callers keep this in
    /// sync so only-changed keys are flagged upstream-style).
    last_keys_sent: u32,
    /// Accumulated time since the last PlayerPos send.
    playerpos_timer: f32,
    /// Parse errors / warnings (surfaced for logging, not fatal).
    pub warnings: Vec<String>,
    /// Access-denied reason when `state == Denied`.
    pub deny_reason: Option<String>,
}

impl<T: Transport> ClientSession<T> {
    /// Create a session and start connecting (upstream `Client::connect`).
    /// `own_addr` is the local bind address of the transport; `server_addr`
    /// the server to connect to.
    pub fn new(
        transport: T,
        server_addr: Address,
        player_name: &str,
        password: &str,
        allow_login_or_register: u8,
    ) -> ClientSession<T> {
        let conn = Connection::new(transport, 1500, 30.0, false);
        let gamedef = ClientWorld::create();
        let world = ClientWorld {
            gamedef: gamedef.clone(),
            blocks: HashMap::new(),
            inventory: None,
            announced_media: Vec::new(),
        };
        ClientSession {
            conn,
            server_addr,
            state: SessionState::Disconnected,
            player_name: player_name.to_string(),
            password: password.to_string(),
            allow_login_or_register,
            chosen_mech: AuthMechanism::NONE.bits(),
            srp: None,
            playerpos_interval: PLAYERPOS_INTERVAL_DEFAULT,
            have_itemdefs: false,
            have_nodedefs: false,
            have_media_announce: false,
            world,
            net_proto_version: MAX_PROTOCOL_VERSION,
            position: V3f::new(0.0, 0.0, 0.0),
            velocity: V3f::new(0.0, 0.0, 0.0),
            pitch: 0.0,
            yaw: 0.0,
            chat_log: Vec::new(),
            last_keys_sent: 0,
            playerpos_timer: PLAYERPOS_INTERVAL_DEFAULT,
            warnings: Vec::new(),
            deny_reason: None,
        }
    }

    /// Issue the connect handshake (upstream sends the command-0 packet
    /// first contact through `Connection::connect`).
    pub fn connect(&mut self) {
        self.conn.connect(self.server_addr);
        self.state = SessionState::Connecting;
    }

    pub fn state(&self) -> SessionState {
        self.state
    }

    pub fn is_active(&self) -> bool {
        self.state == SessionState::Active
    }

    pub fn peer_id(&self) -> u16 {
        self.conn.get_peer_id()
    }

    pub fn position(&self) -> V3f {
        self.position
    }

    pub fn velocity(&self) -> V3f {
        self.velocity
    }

    pub fn pitch(&self) -> f32 {
        self.pitch
    }

    pub fn yaw(&self) -> f32 {
        self.yaw
    }

    pub fn chat_log(&self) -> &[ReceivedChat] {
        &self.chat_log
    }

    pub fn net_proto_version(&self) -> u16 {
        self.net_proto_version
    }

    /// One logic step: pump the connection, drain events, run the state
    /// machine, and send PlayerPos when due (`keys_bitset` comes from the
    /// caller's [`crate::input::InputState`]).
    pub fn step(&mut self, dtime: f32, keys_bitset: u32) -> Result<(), SessionError> {
        self.conn.step(dtime);
        self.drain_events()?;
        if self.state == SessionState::Active {
            self.playerpos_timer += dtime;
            if self.playerpos_timer >= self.playerpos_interval {
                self.playerpos_timer = 0.0;
                self.last_keys_sent = keys_bitset;
                self.send_player_pos(keys_bitset);
            }
        }
        Ok(())
    }

    fn drain_events(&mut self) -> Result<(), SessionError> {
        while let Some(ev) = self.conn.wait_event() {
            match ev.type_ {
                luanti_net::ConnectionEventType::PeerAdded => {
                    // Server assigned our peer id (SET_PEER_ID): send INIT.
                    if self.state == SessionState::Connecting {
                        self.state = SessionState::HelloSent;
                        self.send_init()?;
                    }
                }
                luanti_net::ConnectionEventType::DataReceived => {
                    // Skip the command-0 "first contact" dummy and other
                    // sub-packet control artifacts of the loopback/mtp
                    // layer (the dedicated-server e2e harness filters the
                    // same way).
                    if ev.data.len() >= 3 {
                        self.handle_data(&ev.data)?;
                    }
                }
                luanti_net::ConnectionEventType::PeerRemoved
                    if self.state != SessionState::Denied =>
                {
                    self.state = SessionState::Disconnected;
                }
                _ => {}
            }
        }
        Ok(())
    }

    #[allow(clippy::unnecessary_mut_passed)] // net's parse API takes &mut NetworkPacket
    fn handle_data(&mut self, data: &[u8]) -> Result<(), SessionError> {
        // The ported server announces chat with the legacy
        // TOCLIENT_CHAT_MESSAGE_OLD opcode (0x0D, its own constant in the
        // server assembly) while the client parser dispatches 0x2F
        // (upstream's current TOCLIENT_CHAT_MESSAGE). Translate the legacy
        // opcode so the parser sees the canonical one — real clients
        // handle both values.
        let data: std::borrow::Cow<'_, [u8]> = if data.len() >= 2 && data[0] == 0x00 && data[1] == 0x0d {
            std::borrow::Cow::Owned({
                let mut d = data.to_vec();
                d[1] = 0x2f;
                d
            })
        } else {
            std::borrow::Cow::Borrowed(data)
        };
        // `data` is the framed payload with the command prefix; build a
        // NetworkPacket view of it (upstream: NetworkPacket::deSerialize).
        let mut pkt = NetworkPacket::put_raw_packet(&data, PEER_ID_SERVER)
            .map_err(|e| SessionError::Parse(format!("{e:?}")))?;
        clientpackets::handle_command(self, &mut pkt)
            .map_err(|e| SessionError::Parse(format!("{e:?}")))
    }

    /* ---------- sends ---------- */

    fn send(&mut self, payload: &[u8]) -> Result<(), SessionError> {
        self.conn
            .send(PEER_ID_SERVER, 0, payload, true);
        Ok(())
    }

    fn send_init(&mut self) -> Result<(), SessionError> {
        let init = ToServerInit {
            serialization_ver: SER_FMT_VER_HIGHEST_READ,
            unused: 0,
            min_proto_ver: MIN_PROTOCOL_VERSION,
            max_proto_ver: MAX_PROTOCOL_VERSION,
            player_name: self.player_name.clone().into_bytes(),
        };
        let payload = init.serialize().map_err(|e| SessionError::Parse(format!("{e:?}")))?;
        self.send(&payload)
    }

    fn send_init2(&mut self) -> Result<(), SessionError> {
        // Upstream sends the lang code; the shell has none.
        let payload = ToServerInit2 { lang: None }
            .serialize()
            .map_err(|e| SessionError::Parse(format!("{e:?}")))?;
        self.send(&payload)
    }

    /// Send the chosen-mech auth response (upstream `sendFirstSrpLogin`
    /// / `startAuth`).
    fn send_auth(&mut self, mech: u32) -> Result<(), SessionError> {
        self.chosen_mech = mech;
        if mech == AuthMechanism::FIRST_SRP.bits() {
            // Registration / password reset: derive verifier from the
            // password with a fresh salt.
            let mut salt = [0u8; 16];
            OsSecureRand.fill_buf(&mut salt);
            let (_, verifier) = create_salted_verification_key(
                SrpHashAlgorithm::Sha256,
                SrpNgType::Ng2048,
                self.player_name.as_bytes(),
                self.password.as_bytes(),
                Some(&salt),
                &mut OsSecureRand,
            )
            .map_err(|_| SessionError::Network("srp verifier derivation failed".to_string()))?;
            let mut p = Vec::new();
            put_string16(&mut p, &salt);
            put_string16(&mut p, &verifier);
            p.push(u8::from(self.password.is_empty()));
            // TOSERVER_FIRST_SRP
            self.send_commanded(0x50, &p)?;
            self.state = SessionState::AuthSent;
            Ok(())
        } else if mech == AuthMechanism::SRP.bits() {
            let mut user = SrpUser::new(
                SrpHashAlgorithm::Sha256,
                SrpNgType::Ng2048,
                self.player_name.as_bytes(),
                self.player_name.as_bytes(),
                self.password.as_bytes(),
            );
            let bytes_a = user
                .start_authentication(None, &mut OsSecureRand)
                .map_err(|_| SessionError::Network("srp start failed".to_string()))?;
            self.srp = Some(user);
            let mut p = Vec::new();
            put_string16(&mut p, &bytes_a);
            p.push(1); // based_on = 1 (SRP verifier, not legacy password)
            // TOSERVER_SRP_BYTES_A
            self.send_commanded(0x51, &p)?;
            self.state = SessionState::AuthSent;
            Ok(())
        } else {
            // LEGACY_PASSWORD is not implemented in this shell (upstream's
            // pre-5.6 server compat); warn and stop the flow like a
            // failed auth rather than sending a stub verifier.
            self.warnings
                .push("legacy password auth not supported by rustanti-client".to_string());
            self.state = SessionState::Denied;
            self.deny_reason = Some("legacy password auth not supported".to_string());
            Ok(())
        }
    }

    fn send_commanded(&mut self, command: u16, payload: &[u8]) -> Result<(), SessionError> {
        let mut wire = command.to_be_bytes().to_vec();
        wire.extend_from_slice(payload);
        self.send(&wire)
    }

    /// `TOSERVER_PLAYERPOS` (0x23): v3s32 pos (×100), v3s32 speed (×100),
    /// f100 pitch, f100 yaw, u32 keys, u8 fov/80, u8 wanted range
    /// (upstream wire layout of `Client::SendPlayerPos`).
    pub fn send_player_pos(&mut self, keys_bitset: u32) {
        let mut p = Vec::new();
        for v in [
            (self.position.x * 100.0) as i32,
            (self.position.y * 100.0) as i32,
            (self.position.z * 100.0) as i32,
        ] {
            p.extend_from_slice(&v.to_be_bytes());
        }
        for v in [
            (self.velocity.x * 100.0) as i32,
            (self.velocity.y * 100.0) as i32,
            (self.velocity.z * 100.0) as i32,
        ] {
            p.extend_from_slice(&v.to_be_bytes());
        }
        p.extend_from_slice(&((self.pitch * 100.0) as u32).to_be_bytes());
        p.extend_from_slice(&((self.yaw * 100.0) as u32).to_be_bytes());
        p.extend_from_slice(&keys_bitset.to_be_bytes());
        p.push(80); // fov 1.0 (×80 scaling)
        p.push(160); // wanted range (nodes)
        let _ = self.send_commanded(0x23, &p);
    }

    /// `TOSERVER_CHAT_MESSAGE` (0x32): the message as a wide string.
    pub fn send_chat(&mut self, message: &str) {
        let mut p = Vec::new();
        put_wstring(&mut p, message);
        let _ = self.send_commanded(0x32, &p);
    }

    /// `TOSERVER_GOTBLOCKS` (0x24): u8 count + per-block v3s16.
    pub fn send_got_blocks(&mut self, blocks: &[V3s16]) {
        if blocks.is_empty() || blocks.len() > u8::MAX as usize {
            return;
        }
        let mut p = Vec::new();
        p.push(blocks.len() as u8);
        for b in blocks {
            p.extend_from_slice(&b.x.to_be_bytes());
            p.extend_from_slice(&b.y.to_be_bytes());
            p.extend_from_slice(&b.z.to_be_bytes());
        }
        let _ = self.send_commanded(0x24, &p);
    }

    /// `TOSERVER_REQUEST_MEDIA` (0x40) for the announced files (empty
    /// request = nothing to fetch; the media pipeline is Phase C4).
    fn send_request_media(&mut self) {
        let mut p = Vec::new();
        p.extend_from_slice(&0u16.to_be_bytes());
        let _ = self.send_commanded(0x40, &p);
    }

    /// `TOSERVER_CLIENT_READY` (0x43).
    fn send_client_ready(&mut self) {
        let mut p = Vec::new();
        p.extend_from_slice(&[5, 7, 0, 0]); // major, minor, patch, reserved
        put_string16(&mut p, CLIENT_VERSION_STRING.as_bytes());
        p.extend_from_slice(&1u16.to_be_bytes()); // formspec version
        let _ = self.send_commanded(0x43, &p);
    }

    /// Send a movement update for locally-driven motion (the caller moves
    /// the player between steps; this is what PlayerPos reports).
    pub fn set_velocity(&mut self, v: V3f) {
        self.velocity = v;
    }

    /// Integrate a locally-driven position change (client-side movement
    /// prediction; the server remains authoritative via MOVE_PLAYER).
    pub fn move_locally(&mut self, delta: V3f) {
        self.position = V3f::new(
            self.position.x + delta.x,
            self.position.y + delta.y,
            self.position.z + delta.z,
        );
    }

    pub fn set_look(&mut self, pitch: f32, yaw: f32) {
        self.pitch = pitch;
        self.yaw = yaw;
    }
}

/* ---------- ClientPacketSink: the TOCLIENT_* handlers ---------- */

impl<T: Transport> ClientPacketSink for ClientSession<T> {
    fn net_proto_version(&self) -> u16 {
        self.net_proto_version
    }

    fn chosen_auth_mech(&self) -> u32 {
        self.chosen_mech
    }

    fn allow_login_or_register(&self) -> u8 {
        self.allow_login_or_register
    }

    fn warn(&mut self, message: &str) {
        self.warnings.push(message.to_string());
    }

    fn disconnect(&mut self) {
        self.conn.disconnect();
    }

    fn start_auth(&mut self, mech: u32) {
        // Upstream calls startAuth → sendInit (here: the INIT went out
        // already; the auth response goes out now).
        let _ = self.send_auth(mech);
    }

    fn send_init2(&mut self, _lang: &str) {
        let _ = self.send_init2();
    }

    fn set_state_lc_init(&mut self) {
        self.state = SessionState::Idle;
    }

    fn hello(&mut self, _pkt: &ToClientHello) {
        // The parser's start_auth callback does the work; nothing extra.
    }

    fn auth_accept(&mut self, pkt: &luanti_net::serverpackets::ToClientAuthAccept) {
        self.playerpos_interval = pkt.recommended_send_interval;
        self.state = SessionState::Idle;
    }

    fn access_denied(&mut self, info: &clientpackets::AccessDeniedInfo) {
        self.state = SessionState::Denied;
        self.deny_reason = Some(info.reason.clone());
    }

    fn srp_bytes_s_b(&mut self, salt: &[u8], bytes_b: &[u8]) {
        let Some(user) = self.srp.as_mut() else {
            self.warnings
                .push("SRP challenge received without an active SRP exchange".to_string());
            return;
        };
        let Some(bytes_m) = user.process_challenge(salt, bytes_b) else {
            self.warnings.push("SRP-6a safety check failed (B == 0 or u == 0)".to_string());
            self.state = SessionState::Denied;
            self.deny_reason = Some("SRP safety check failed".to_string());
            return;
        };
        let mut p = Vec::new();
        put_string16(&mut p, &bytes_m);
        let _ = self.send_commanded(0x52, &p); // TOSERVER_SRP_BYTES_M
    }

    fn block_data(&mut self, pos: V3s16, mapblock: &[u8]) {
        let version = SER_FMT_VER_HIGHEST_READ;
        let gamedef: Rc<RefCell<dyn luanti_map::mapblock::GameDef>> = self.world.gamedef.clone();
        // The net parser's V3s16 is the util Vector3; MapBlock takes the
        // irr_math alias of the same three i16s.
        let blockpos = luanti_map::irr_math::V3s16::new(pos.x, pos.y, pos.z);
        let mut block = MapBlock::new(blockpos, gamedef);
        match block.de_serialize(mapblock, version, false) {
            Ok(()) => {
                self.world.blocks.insert((pos.x, pos.y, pos.z), block);
                // Acknowledge receipt (upstream acknowledges via the
                // periodic GOTBLOCKS of received blocks).
                self.send_got_blocks(&[pos]);
            }
            Err(e) => {
                self.warnings
                    .push(format!("block at {pos:?} failed to deserialize: {e:?}"));
            }
        }
    }

    fn inventory(&mut self, raw: &[u8], _skip_wield_anim: bool) {
        // Parse the inventory into real state (upstream: Inventory::
        // deSerialize of the text form); items validate against no
        // ItemDefManager here (the itemdef consumer lands with Phase C3),
        // so item names are stored as-is.
        let mut cur = TextCursor::new(raw);
        let mut inv = Inventory::new();
        match inv.de_serialize(&mut cur, None) {
            Ok(()) => self.world.inventory = Some(inv),
            Err(e) => {
                self.warnings.push(format!(
                    "inventory failed to deserialize ({} bytes): {e:?}",
                    raw.len()
                ));
            }
        }
    }

    fn chat_message(&mut self, msg: &ChatMessageWire) {
        self.chat_log.push(ReceivedChat {
            sender: msg.sender_utf8(),
            message: msg.message_utf8(),
            timestamp: msg.timestamp,
        });
    }

    fn move_player(&mut self, pkt: &ToClientMovePlayer) {
        self.position = pkt.position;
        self.pitch = pkt.pitch;
        self.yaw = pkt.yaw;
        self.velocity = V3f::new(0.0, 0.0, 0.0);
    }

    fn node_def(&mut self, decompressed: &[u8]) {
        // Blob: u8 manager version, then the manager payload (as the
        // server wave verified byte-exact: `nplain[0] == 1`).
        let mut rd = luanti_map::serialization::Reader::new(decompressed);
        let mut ndef = NodeDefManager::new();
        match ndef.de_serialize(&mut rd, self.net_proto_version) {
            Ok(()) => {
                let gamedef = self.world.gamedef.clone();
                gamedef.borrow_mut().nodedef = ndef;
                self.have_nodedefs = true;
                self.maybe_client_ready();
            }
            Err(e) => {
                self.warnings
                    .push(format!("nodedef failed to deserialize: {e:?}"));
            }
        }
    }

    fn item_def(&mut self, _decompressed: &[u8]) {
        // ItemDefManager::de_serialize lands with the inventory consumer
        // (Phase C3); the arrival is still tracked for CLIENT_READY.
        self.have_itemdefs = true;
        self.maybe_client_ready();
    }

    fn announce_media(&mut self, files: &[MediaFileAnnounce], _remote_servers: &[String]) {
        self.world.announced_media.extend(files.iter().cloned());
        self.have_media_announce = true;
        self.send_request_media();
        self.maybe_client_ready();
    }

    fn media(&mut self, _num_bunches: u16, _bunch_i: u16, _files: &[MediaFileData]) {
        // Media transfer/decode: Phase C4 (documented omission).
    }
}

impl<T: Transport> ClientSession<T> {
    /// CLIENT_READY goes out once all definition announces arrived.
    fn maybe_client_ready(&mut self) {
        if self.state == SessionState::Idle
            && self.have_itemdefs
            && self.have_nodedefs
            && self.have_media_announce
        {
            self.state = SessionState::Active;
            self.send_client_ready();
        }
    }
}

/* ---------- wire helpers (wstring/string16 serialization) ---------- */

/// `operator<<(std::wstring)` wire layout: u16 length + u16 BE UTF-16 units.
fn put_wstring(out: &mut Vec<u8>, s: &str) {
    let units: Vec<u16> = s.encode_utf16().collect();
    out.extend_from_slice(&(units.len() as u16).to_be_bytes());
    for u in units {
        out.extend_from_slice(&u.to_be_bytes());
    }
}

/// `operator<<(std::string)` wire layout: u16 length + bytes.
fn put_string16(out: &mut Vec<u8>, data: &[u8]) {
    out.extend_from_slice(&(data.len() as u16).to_be_bytes());
    out.extend_from_slice(data);
}
