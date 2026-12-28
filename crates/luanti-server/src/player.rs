// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2010-2016 celeron55, Perttu Ahola <celeron55@gmail.com>
//
//! Player-management layer of the server port (upstream `src/server.cpp`
//! pieces `Server::emergePlayer` / `StageTwoClientInit` / `SendMovePlayer` /
//! `SendPlayerPrivileges` / `SendInventory` / `sendMediaAnnouncement` /
//! `sendRequestedMedia` / `handleChat`, plus `handleCommand_ClientReady` and
//! `handleCommand_RequestMedia` which luanti-net keeps as table entries
//! delegated to this layer).
//!
//! Flow of a join (matches upstream):
//!   INIT → HELLO → (SRP) → AUTH_ACCEPT → INIT2 → definitions →
//!   CLIENT_READY → `stage_two_client_init`:
//!     1. `emerge_player`: create the `RemotePlayer` + `PlayerSaoObject`
//!        (the `PlayerSAO`), attach the SAO to the environment's active
//!        object stack (active object id assigned there)
//!     2. `on_newplayer` script callback fires for new players
//!     3. `SendMovePlayer` (TOCLIENT_MOVE_PLAYER with plain f32s — the
//!        upstream "f1000" doc quirk)
//!     4. `SendPlayerPrivileges` (TOCLIENT_PRIVILEGES)
//!     5. `SendInventory` (TOCLIENT_INVENTORY, protocol >= 52 long-string
//!        form + `skip_wield_anim` bool)
//!     6. `CSE_SetClientReady`, player-list packets, `on_joinplayer`
//!
//! Media: no media files are served in this wave, so the media map is empty
//! and `send_media_announcement` announces zero files. The
//! TOSERVER_REQUEST_MEDIA reply semantics are implemented and documented at
//! `handle_request_media` below.
//!
//! Type note: luanti-net's wire types use `luanti_util::vector::Vector3`,
//! luanti-map's world types use `luanti_map::irr_math::V3`; the `mv3`/`nmv3`
//! helpers convert field-wise at the layer boundary.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use luanti_map::activeobject::{ActiveObject, ActiveObjectType};
use luanti_map::irr_math::V3f as MapV3f;
use luanti_map::wire::Writer;
use luanti_map::remoteplayer::{
    now_unix, PlayerSao, RemotePlayer, RemotePlayerChatResult,
};
use luanti_map::serveractiveobject::{SaoCommon, SaoEnvApi, ServerActiveObject};
use luanti_net::serverhandler::{
    AccessDeniedCode, AuthMechanism, ClientState, ClientStateEvent, PlayerControlUpdate,
    SaoUpdate, SaoView, ServerPacketHandlerEnv, CHATMESSAGE_TYPE_SYSTEM,
};
use luanti_net::serverpackets::{
    NetworkPacket, ToClientAccessDenied, ToClientAuthAccept, ToClientInventory,
    ToClientMovePlayer,
};
use luanti_util::base64::base64_encode;
use luanti_util::vector::{V3f, V3s16};

use crate::clientiface::ClientInterface;

/// `TOCLIENT_CHAT_MESSAGE` (0x2F) — not in luanti-net's struct table yet.
pub const TOCLIENT_CHAT_MESSAGE: u16 = 0x2F;
/// `TOCLIENT_PRIVILEGES` (0x41)
pub const TOCLIENT_PRIVILEGES: u16 = 0x41;
/// `TOCLIENT_ANNOUNCE_MEDIA` (0x3C)
pub const TOCLIENT_ANNOUNCE_MEDIA: u16 = 0x3C;
/// `TOCLIENT_MEDIA` (0x38)
pub const TOCLIENT_MEDIA: u16 = 0x38;
/// `TOCLIENT_UPDATE_PLAYER_LIST` (0x56)
pub const TOCLIENT_UPDATE_PLAYER_LIST: u16 = 0x56;
/// `TOCLIENT_DENY_SUDO_MODE` (0x05)
pub const TOCLIENT_DENY_SUDO_MODE: u16 = 0x05;
/// `PLAYER_LIST_INIT` (0) and `PLAYER_LIST_ADD` (1)
pub const PLAYER_LIST_INIT: u8 = 0;
pub const PLAYER_LIST_ADD: u8 = 1;

/// `PLAYER_INVENTORY_SIZE` (8 * 4)
pub const PLAYER_INVENTORY_SIZE: u32 = 8 * 4;

/// map V3f → net V3f (field-wise, same layout)
fn mv3(p: MapV3f) -> V3f {
    V3f::new(p.x, p.y, p.z)
}

/// net V3f → map V3f
fn nmv3(p: V3f) -> MapV3f {
    MapV3f::new(p.x, p.y, p.z)
}

/// wide (Vec<u16>) → UTF-8, like upstream `wide_to_utf8`
fn wide_to_utf8(w: &[u16]) -> String {
    w.iter()
        .flat_map(|&c| char::from_u32(c as u32).map(|c| c.to_string()))
        .collect()
}

#[cfg_attr(not(test), allow(dead_code))]
fn utf8_to_wide(s: &str) -> Vec<u16> {
    s.chars().map(|c| c as u32 as u16).collect()
}

/// `serializeString16Array` (upstream util/serialize.cpp): u16 count +
/// string16 entries.
fn serialize_string16_array(names: &[String]) -> Vec<u8> {
    let mut pkt = NetworkPacket::new(0);
    pkt.put_u16(names.len() as u16);
    for n in names {
        let _ = pkt.put_string16(n.as_bytes());
    }
    pkt.get_remaining_slice().to_vec()
}

/// Per-player session state that is neither in `RemotePlayer` (map port) nor
/// in the persistent `PlayerSao` subset: the client-session only fields.
#[derive(Debug, Clone, Default)]
pub struct PlayerSession {
    /// `PlayerSAO::m_fov`
    pub fov: f32,
    /// `PlayerSAO::m_wanted_range`
    pub wanted_range: u8,
    /// `PlayerSAO::m_camera_inverted`
    pub camera_inverted: bool,
    /// `RemotePlayer::m_speed`
    pub speed: V3f,
    /// `RemotePlayer::control`
    pub control: PlayerControlUpdate,
    /// `RemotePlayer::formspec_version`
    pub formspec_version: u16,
    /// wielded item index (`setWieldIndex`)
    pub wield_index: u16,
}

/// One joined player: the `RemotePlayer` (name, inventory, chat limiter)
/// plus the attached `PlayerSaoObject` handle (the `PlayerSAO` living on the
/// environment SAO stack) and its active object id.
///
/// Note: `RemotePlayer::sao` (the map crate's persistent-field subset) is
/// left unused — upstream `RemotePlayer::m_sao` points at the same PlayerSAO
/// object; here that role is played by `sao` below so the SAO state lives
/// once, inside the environment's active object.
pub struct PlayerEntry {
    pub player: RemotePlayer,
    pub session: PlayerSession,
    pub sao_id: u16,
    pub sao: Option<Rc<RefCell<PlayerSaoObject>>>,
    /// `PlayerSAO::m_is_new_player` — drives the `on_newplayer` callback.
    pub is_new: bool,
    /// `m_script->getAuth(name, ..., &last_login)`
    pub last_login: i64,
}

impl PlayerEntry {
    pub fn name(&self) -> &str {
        &self.player.name
    }
}

/// `PlayerSAO` as an environment active object. This carries the session
/// mutable part of the upstream `Server::PlayerSAO` (hp/breath/position/
/// pitch/yaw/meta live in the map crate's `PlayerSao` persistent subset,
/// which is owned here so the env stack and the player registry share one
/// copy).
pub struct PlayerSaoObject {
    pub common: SaoCommon,
    pub data: PlayerSao,
    pub player_name: String,
    pub peer_id: u16,
    /// `m_speed` (RemotePlayer::m_speed)
    pub speed: MapV3f,
    pub fov: f32,
    pub wanted_range: u8,
    pub camera_inverted: bool,
    pub is_new: bool,
}

impl PlayerSaoObject {
    /// `new PlayerSAO(env, playername, peer_id, is_new_player)` — starts at
    /// the given position, hp 1 (upstream finalizes hp with the player's
    /// stored value right after).
    pub fn new(pos: MapV3f, player_name: &str, peer_id: u16, is_new: bool) -> Self {
        PlayerSaoObject {
            common: SaoCommon::new(0, pos),
            data: PlayerSao {
                hp: 1,
                breath: 10,
                base_position: pos,
                look_pitch: 0.0,
                yaw: 0.0,
                meta: Default::default(),
            },
            player_name: player_name.to_owned(),
            peer_id,
            speed: MapV3f::default(),
            fov: 0.0,
            wanted_range: 0,
            camera_inverted: false,
            is_new,
        }
    }

    /// `checkMovementCheat` — the full anticheat (move-while-attached,
    /// speed limit, teleport detection) is not ported yet; documented
    /// omission on this layer (the env trait hook stays available).
    pub fn check_movement_cheat(&self) -> bool {
        false
    }
}

impl ActiveObject for PlayerSaoObject {
    fn get_id(&self) -> u16 {
        self.common.m_id
    }
    fn set_id(&mut self, id: u16) {
        self.common.m_id = id;
    }
    fn get_type(&self) -> ActiveObjectType {
        ActiveObjectType::Player
    }
    fn get_collision_box(&self, _toset: &mut luanti_map::irr_math::Aabb3f) -> bool {
        false
    }
    fn get_selection_box(&self, _toset: &mut luanti_map::irr_math::Aabb3f) -> bool {
        false
    }
    fn collide_with_objects(&self) -> bool {
        true
    }
}

impl ServerActiveObject for PlayerSaoObject {
    fn common(&self) -> &SaoCommon {
        &self.common
    }
    fn common_mut(&mut self) -> &mut SaoCommon {
        &mut self.common
    }
    /// `PlayerSAO::getGUID` — players don't expose a GUID upstream either.
    fn get_guid(&self) -> String {
        String::new()
    }
    fn get_hp(&self) -> u16 {
        self.data.hp
    }
    /// `PlayerSAO::setBasePosition` — keeps the `PlayerSao` copy in sync
    /// (upstream has a single m_base_position).
    fn set_base_position(&mut self, pos: MapV3f, env: &mut dyn SaoEnvApi) {
        let changed = self.data.base_position != pos;
        self.data.base_position = pos;
        self.common.m_base_position = pos;
        if changed {
            env.update_object_pos(self.common.m_id, pos);
        }
    }
    fn get_base_position(&self) -> MapV3f {
        self.data.base_position
    }
}

/* ------------------------------ PlayerServer ---------------------------- */

/// The client-session server state: connection registry + player registry +
/// auth/privilege databases, implementing
/// `luanti_net::serverhandler::ServerPacketHandlerEnv` so that the whole
/// TOSERVER dispatch (process_data) runs against it — that is the loopback
/// harness the tests drive packets through.
///
/// The real `Server` (peer wave) will embed/re-export this and replace the
/// connection-facing pieces with its own transport.
pub struct PlayerServer {
    pub clients: ClientInterface,
    pub players: HashMap<String, PlayerEntry>,
    pub env: Option<luanti_map::serverenvironment::ServerEnvironment>,
    /// auth database (script `getAuth`/`createAuth`): name → encpwd
    pub auth_db: HashMap<String, String>,
    /// privileges per account (script auth privs); effective privs fall
    /// back to `default_privs`
    pub privs_db: HashMap<String, HashSet<String>>,
    /// last_login per account
    pub last_login_db: HashMap<String, i64>,
    /// `g_settings->get("default_privs")` — "interact, shout"
    pub default_privs: HashSet<String>,
    /// media name → sha1 (empty: no media files served)
    pub media: HashMap<String, [u8; 20]>,
    pub remote_media: String,
    pub map_seed: u64,
    pub dedicated_server_step: f32,
    pub singleplayer: bool,
    pub max_users: u32,
    pub default_password: Option<String>,
    /// deny list of player names for on_prejoinplayer tests
    pub prejoin_deny: HashMap<String, String>,
    /// chat settings (upstream defaults: 10.0 per 10 s, kick at 4? the
    /// setting values come from the caller; 0 disables limiting)
    pub chat_message_limit_per_10sec: f32,
    pub chat_message_limit_trigger_kick: u16,
    /// movement-cheat trigger for the PlayerPos tests
    pub trigger_movement_cheat: bool,
    /// current clock in seconds (injected; chat limiter timestamps use it)
    pub now_s: u32,

    // recording (harness visibility)
    pub sent: Vec<(u16, Vec<u8>)>,
    pub events: Vec<(u16, ClientStateEvent)>,
    pub disconnected: Vec<u16>,
    /// `m_script->on_newplayer(playersao)` recordings
    pub on_newplayer: Vec<String>,
    /// `m_script->on_joinplayer(playersao, last_login)` recordings
    pub on_joinplayer: Vec<String>,
    /// unknown-media requests recorded by `handle_request_media`
    pub media_unknown_requests: Vec<String>,
    /// chat lines (to_peer, type, text)
    pub chat_log: Vec<(u16, u8, String)>,
}

impl PlayerServer {
    pub fn new() -> Self {
        let mut default_privs = HashSet::new();
        for p in "interact, shout".split(", ") {
            default_privs.insert(p.to_owned());
        }
        PlayerServer {
            clients: ClientInterface::new(),
            players: HashMap::new(),
            env: None,
            auth_db: HashMap::new(),
            privs_db: HashMap::new(),
            last_login_db: HashMap::new(),
            default_privs,
            media: HashMap::new(),
            remote_media: String::new(),
            map_seed: 0,
            dedicated_server_step: 0.1,
            singleplayer: false,
            max_users: 0,
            default_password: None,
            prejoin_deny: HashMap::new(),
            chat_message_limit_per_10sec: 0.0,
            chat_message_limit_trigger_kick: 0,
            trigger_movement_cheat: false,
            now_s: now_unix(),
            sent: Vec::new(),
            events: Vec::new(),
            disconnected: Vec::new(),
            on_newplayer: Vec::new(),
            on_joinplayer: Vec::new(),
            media_unknown_requests: Vec::new(),
            chat_log: Vec::new(),
        }
    }

    /// connect a fake peer in the registry (loopback harness)
    pub fn connect_peer(&mut self, peer_id: u16, now_s: u64) {
        self.clients.create_client(peer_id, now_s);
    }

    /* ------- registry helpers ------- */

    pub fn player_entry(&self, peer_id: u16) -> Option<&PlayerEntry> {
        self.players
            .values()
            .find(|e| e.player.m_peer_id == peer_id)
    }

    pub fn player_entry_mut(&mut self, peer_id: u16) -> Option<&mut PlayerEntry> {
        self.players
            .values_mut()
            .find(|e| e.player.m_peer_id == peer_id)
    }

    pub fn player_by_peer_name(&self, peer_id: u16) -> Option<String> {
        self.player_entry(peer_id).map(|e| e.player.name.clone())
    }

    /// `Server::getPlayerEffectivePrivs` — auth privs, falling back to
    /// `default_privs` for accounts without stored privs.
    pub fn get_player_effective_privs(&self, name: &str) -> HashSet<String> {
        self.privs_db
            .get(name)
            .cloned()
            .unwrap_or_else(|| self.default_privs.clone())
    }

    pub fn check_priv(&self, name: &str, priv_name: &str) -> bool {
        self.get_player_effective_privs(name).contains(priv_name)
    }

    /* ------- join flow (StageTwoClientInit) ------- */

    /// `Server::emergePlayer` + `ServerEnvironment::addActiveObject` +
    /// `on_newplayer` + `SendMovePlayer` + privileges + inventory.
    /// Returns the active object id of the new PlayerSAO.
    pub fn stage_two_client_init(&mut self, peer_id: u16) -> Option<u16> {
        let playername = self
            .clients
            .get_client_no_ex(peer_id, ClientState::InitDone)?
            .get_name()
            .to_owned();
        let net_proto = self
            .clients
            .get_client_no_ex(peer_id, ClientState::InitDone)
            .map(|c| c.net_proto_version)
            .unwrap_or(0);

        // emergePlayer: refuse if the player is already connected
        if let Some(entry) = self.players.get(&playername) {
            if entry.player.m_peer_id != luanti_map::remoteplayer::PEER_ID_INEXISTENT {
                return None;
            }
        }

        // Load-or-create: the player DB persistence layer loads saved
        // players; a player not in the auth database is new (drives the
        // on_newplayer callback).
        let is_new = !self.auth_db.contains_key(&playername);
        let last_login = self.last_login_db.get(&playername).copied().unwrap_or(0);

        let mut player = RemotePlayer::new(&playername);
        // upstream Player constructor inventory
        player.inventory.add_list("main", PLAYER_INVENTORY_SIZE);
        player.inventory.add_list("craft", 9);
        player.inventory.add_list("craftresult", 1);
        player.inventory.add_list("craftpreview", 1);
        player.protocol_version = net_proto;
        player.m_peer_id = peer_id;
        player.chat_message_limit_per_10sec = self.chat_message_limit_per_10sec;
        player.chat_message_limit_trigger_kick = self.chat_message_limit_trigger_kick;

        // Add the SAO to the environment (the env SAO stack assigns the id)
        let start_pos = MapV3f::new(8.0, 552.0, 8.0); // (0.5, 34.5, 0.5) * BS
        let concrete = Rc::new(RefCell::new(PlayerSaoObject::new(
            start_pos,
            &playername,
            peer_id,
            is_new,
        )));
        let sao: Rc<RefCell<dyn ServerActiveObject>> = Rc::clone(&concrete)
            as Rc<RefCell<dyn ServerActiveObject>>;
        let sao_id = if let Some(env) = self.env.as_mut() {
            env.add_active_object(sao)
        } else {
            0
        };
        if sao_id == 0 && self.env.is_some() {
            // "Can't add SAO for player" — deny with SERVER_FAIL
            self.deny_access(peer_id, AccessDeniedCode::ServerFail, None);
            return None;
        }
        concrete.borrow_mut().common.m_id = sao_id;

        let entry = PlayerEntry {
            player,
            session: PlayerSession::default(),
            sao_id,
            sao: Some(concrete),
            is_new,
            last_login,
        };
        self.players.insert(playername.clone(), entry);

        if is_new {
            // script hook
            self.on_newplayer.push(playername.clone());
        }

        // Send complete position information
        self.send_move_player(peer_id);

        // Send privileges
        self.send_player_privileges(peer_id);

        // Send inventories
        self.send_inventory(peer_id, false, false);

        // Player list update to everyone
        let mut pkt = NetworkPacket::new(TOCLIENT_UPDATE_PLAYER_LIST);
        pkt.put_u8(PLAYER_LIST_ADD);
        pkt.put_u16(1);
        let _ = pkt.put_string16(playername.as_bytes());
        let list = pkt.old_forge_packet();
        self.send_to_all(list, ClientState::InitDone);

        Some(sao_id)
    }

    /// `Server::handleCommand_ClientReady` — parses the version info, runs
    /// stage-two init, then CSE_SetClientReady + player list init +
    /// `on_joinplayer`.
    pub fn handle_client_ready(&mut self, pkt: &NetworkPacket) {
        let peer_id = pkt.get_peer_id();
        let mut pkt = pkt.clone();
        let Ok(major) = pkt.get_u8() else { return };
        let Ok(minor) = pkt.get_u8() else { return };
        let Ok(patch) = pkt.get_u8() else { return };
        let Ok(_reserved) = pkt.get_u8() else { return };
        let Ok(full_ver) = pkt.get_string16() else { return };
        let formspec_version = if pkt.has_remaining_bytes() {
            pkt.get_u16().unwrap_or(1)
        } else {
            1
        };

        let full_ver = String::from_utf8_lossy(&full_ver).into_owned();
        if let Some(client) = self.clients.get_client_no_ex_mut(peer_id, ClientState::InitDone) {
            client.set_version_info(major, minor, patch, &full_ver);
        }

        if self.stage_two_client_init(peer_id).is_none() {
            self.disconnected.push(peer_id);
            return;
        }
        if let Some(entry) = self.player_entry_mut(peer_id) {
            entry.session.formspec_version = formspec_version;
            entry.player.formspec_version = formspec_version;
        }
        let _ = self.clients.event(peer_id, ClientStateEvent::SetClientReady);

        // Send player list init to this client
        let players = self.clients.get_player_names().clone();
        let mut list_pkt = NetworkPacket::new(TOCLIENT_UPDATE_PLAYER_LIST);
        list_pkt.put_u8(PLAYER_LIST_INIT);
        list_pkt.put_u16(players.len() as u16);
        for name in &players {
            let _ = list_pkt.put_string16(name.as_bytes());
        }
        self.push_sent(peer_id, &list_pkt.old_forge_packet());

        // on_joinplayer
        if let Some(entry) = self.player_entry(peer_id) {
            self.on_joinplayer
                .push(format!("{}@{}", entry.player.name, entry.last_login));
        }
    }

    /* ------- sends ------- */

    fn push_sent(&mut self, peer_id: u16, data: &[u8]) {
        self.sent.push((peer_id, data.to_vec()));
    }

    pub fn send_to_all(&mut self, data: Vec<u8>, state_min: ClientState) {
        for peer_id in self.clients.get_client_ids(state_min) {
            self.push_sent(peer_id, &data);
        }
    }

    /// `Server::SendMovePlayer` — plain f32 position/pitch/yaw (upstream
    /// writes f32s despite the documented /1000 format).
    pub fn send_move_player(&mut self, peer_id: u16) {
        let Some(entry) = self.player_entry(peer_id) else { return };
        let Some(sao) = entry.sao.as_ref() else { return };
        let data = ToClientMovePlayer {
            position: mv3(sao.borrow().data.base_position),
            pitch: sao.borrow().data.look_pitch,
            yaw: sao.borrow().data.yaw,
        }
        .serialize();
        self.push_sent(peer_id, &data);
    }

    /// `Server::SendPlayerPrivileges`
    pub fn send_player_privileges(&mut self, peer_id: u16) {
        let Some(name) = self.player_by_peer_name(peer_id) else { return };
        let mut privs: Vec<String> =
            self.get_player_effective_privs(&name).into_iter().collect();
        privs.sort();
        let mut pkt = NetworkPacket::new(TOCLIENT_PRIVILEGES);
        pkt.put_u16(privs.len() as u16);
        for p in &privs {
            let _ = pkt.put_string16(p.as_bytes());
        }
        let data = pkt.old_forge_packet();
        self.push_sent(peer_id, &data);
    }

    /// `Server::SendInventory` — serialize the player inventory (the map
    /// crate's `Inventory::serialize`) into the TOCLIENT_INVENTORY packet
    /// (protocol >= 52: long string + `skip_wield_anim` bool).
    pub fn send_inventory(&mut self, peer_id: u16, incremental: bool, skip_wield_anim: bool) {
        let Some(entry) = self.player_entry_mut(peer_id) else { return };
        let incremental = incremental && entry.player.protocol_version >= 38;
        let mut os = Writer::new();
        entry.player.inventory.serialize(&mut os, incremental);
        entry.player.inventory.set_modified(false);
        let inv = ToClientInventory {
            inventory: os.0,
            skip_wield_anim,
        };
        if let Ok(data) = inv.serialize() {
            self.push_sent(peer_id, &data);
        }
    }

    /// `Server::DenyAccess` equivalent (the net crate's deny_access uses the
    /// env hooks; this direct version is used by this module).
    pub fn deny_access(
        &mut self,
        peer_id: u16,
        reason: AccessDeniedCode,
        custom_reason: Option<&str>,
    ) {
        let denied = ToClientAccessDenied {
            reason: reason as u8,
            custom_reason: custom_reason.unwrap_or("").as_bytes().to_vec(),
            reconnect: false,
        };
        if let Ok(data) = denied.serialize() {
            self.push_sent(peer_id, &data);
        }
        let _ = self.clients.event(peer_id, ClientStateEvent::SetDenied);
        self.disconnected.push(peer_id);
    }

    /// `Server::acceptAuth` — AUTH_ACCEPT (or ACCEPT_SUDO_MODE) + the client
    /// state event.
    pub fn accept_auth(&mut self, peer_id: u16, for_sudo: bool) {
        if !for_sudo {
            let mechs = self
                .clients
                .get_client_no_ex(peer_id, ClientState::Invalid)
                .map(|c| c.allowed_auth_mechs)
                .unwrap_or(0);
            let data = ToClientAuthAccept {
                unused_pos: V3f::default(),
                map_seed: self.map_seed,
                recommended_send_interval: self.dedicated_server_step,
                auth_mechs_sudo: mechs,
            }
            .serialize();
            self.push_sent(peer_id, &data);
            let _ = self.clients.event(peer_id, ClientStateEvent::AuthAccept);
        } else {
            // We only support SRP right now
            let mut pkt = NetworkPacket::new(0x04); // TOCLIENT_ACCEPT_SUDO_MODE
            pkt.put_u32(AuthMechanism::FIRST_SRP.bits());
            let data = pkt.old_forge_packet();
            self.push_sent(peer_id, &data);
            let _ = self.clients.event(peer_id, ClientStateEvent::SudoSuccess);
        }
    }

    /* ------- media ------- */

    /// `Server::sendMediaAnnouncement` — announces the media list. No media
    /// files are served in this wave, so `self.media` is empty and this
    /// always announces zero files (plus the `remote_media` setting).
    ///
    /// Wire (protocol >= 48): long-string of zstd-compressed
    /// `serializeString16Array(names)` + 20 raw SHA1 bytes per announced
    /// file + string16 `remote_media`. Legacy (< 48): u16 count + per file
    /// `string16 name + base64(sha1)` + string16 `remote_media`.
    pub fn send_media_announcement(&mut self, peer_id: u16, _lang: &str) {
        let proto = self.clients.get_protocol_version(peer_id);
        let mut pkt = NetworkPacket::new(TOCLIENT_ANNOUNCE_MEDIA);
        if proto < 48 {
            pkt.put_u16(self.media.len() as u16);
            for (name, sha1) in &self.media {
                let _ = pkt.put_string16(name.as_bytes());
                let _ = pkt.put_string16(&base64_encode(sha1).into_bytes());
            }
        } else {
            let names: Vec<String> = self.media.keys().cloned().collect();
            let table = serialize_string16_array(&names);
            let compressed = zstd::bulk::compress(&table, 1).unwrap_or_else(|_| table.clone());
            let _ = pkt.put_long_string(&compressed);
            // one raw 20-byte hash per announced file (none while empty)
            for sha1 in self.media.values() {
                let _ = pkt.put_raw_string(sha1);
            }
        }
        let _ = pkt.put_string16(self.remote_media.as_bytes());
        let data = pkt.old_forge_packet();
        self.push_sent(peer_id, &data);
    }

    /// `Server::sendRequestedMedia` / reply semantics of
    /// `TOSERVER_REQUEST_MEDIA` (0x40, `Startup` state):
    ///
    /// 1. client must be at least `CS_DefinitionsSent`;
    /// 2. names are de-duplicated (the client sends a u16-counted string16
    ///    array; unknown names are logged and skipped);
    /// 3. `RemoteClient::markMediaSent` refuses to send the same file twice
    ///    to the same client (bandwidth-consumption guard);
    /// 4. files are chunked into ~5000-byte TOCLIENT_MEDIA (0x38) bunches —
    ///    no media files exist in this wave, so every request records the
    ///    name as unknown and sends no bunches (the client's media
    ///    downloader finishes on the empty announcement).
    pub fn handle_request_media(&mut self, pkt: &NetworkPacket) {
        let peer_id = pkt.get_peer_id();
        if self.clients.get_client_state(peer_id) < ClientState::DefinitionsSent {
            return;
        }
        let mut pkt = pkt.clone();
        let Ok(numfiles) = pkt.get_u16() else { return };
        let mut tosend: HashSet<String> = HashSet::new();
        for _ in 0..numfiles {
            if let Ok(name) = pkt.get_string16() {
                tosend.insert(String::from_utf8_lossy(&name).into_owned());
            }
        }
        for name in &tosend {
            if !self.media.contains_key(name) {
                self.media_unknown_requests.push(name.clone());
                continue;
            }
            let Some(client) = self
                .clients
                .get_client_no_ex_mut(peer_id, ClientState::DefinitionsSent)
            else {
                return;
            };
            if !client.mark_media_sent(name) {
                continue; // requested before, not sending again
            }
            // bunching/TOCLIENT_MEDIA send omitted with the empty media set
        }
    }

    /* ------- chat ------- */

    /// `Server::handleChat` server-side routing with the RemotePlayer rate
    /// limiter: Flooding returns a system reply, Kick denies access, ok
    /// broadcasts `<name> message` to every joined client (when the `shout`
    /// priv is held; otherwise only the sender gets the permission notice).
    pub fn handle_chat(&mut self, name: &str, message: &[u16]) -> Option<String> {
        let peer_id = self.player_entry_by_name(name)?.player.m_peer_id;

        let result = match self.player_entry_mut(peer_id) {
            Some(entry) => entry.player.can_send_chat_message(),
            None => RemotePlayerChatResult::Ok,
        };
        match result {
            RemotePlayerChatResult::Flooding => {
                return Some(format!(
                    "You cannot send more messages. You are limited to {} messages per 10 seconds.",
                    self.chat_message_limit_per_10sec
                ));
            }
            RemotePlayerChatResult::Kick => {
                self.deny_access(
                    peer_id,
                    AccessDeniedCode::CustomString,
                    Some("You have been kicked due to message flooding."),
                );
                return None;
            }
            RemotePlayerChatResult::Ok => {}
        }

        let text = wide_to_utf8(message);
        if text.is_empty() {
            return None;
        }
        if text.contains('\r') || text.contains('\n') {
            return Some("Newlines are not permitted in chat messages".to_owned());
        }

        if !self.check_priv(name, "shout") {
            return Some("-!- You don't have permission to shout.".to_owned());
        }

        let line = format!("<{name}> {text}");
        let data = chat_message_packet("", &line, CHATMESSAGE_TYPE_SYSTEM, self.now_s as u64);
        self.send_to_all(data, ClientState::InitDone);
        self.chat_log.push((0, CHATMESSAGE_TYPE_SYSTEM, line.clone()));
        None
    }

    pub fn player_entry_by_name(&self, name: &str) -> Option<&PlayerEntry> {
        self.players.get(name)
    }
}

impl Default for PlayerServer {
    fn default() -> Self {
        Self::new()
    }
}

/// Serialize one `TOCLIENT_CHAT_MESSAGE` (0x2F): u8 version=1, u8 type,
/// string16 sender, string16 message, u64 timestamp.
pub fn chat_message_packet(sender: &str, message: &str, type_: u8, timestamp: u64) -> Vec<u8> {
    let mut pkt = NetworkPacket::new(TOCLIENT_CHAT_MESSAGE);
    pkt.put_u8(1);
    pkt.put_u8(type_);
    let _ = pkt.put_string16(sender.as_bytes());
    let _ = pkt.put_string16(message.as_bytes());
    pkt.put_u64(timestamp);
    pkt.old_forge_packet()
}

/* ------------------- ServerPacketHandlerEnv wiring ---------------------- */

impl ServerPacketHandlerEnv for PlayerServer {
    fn peer_exists(&self, peer_id: u16) -> bool {
        self.clients.get_client_state(peer_id) != ClientState::Invalid
    }
    fn peer_address_string(&self, peer_id: u16) -> Option<String> {
        self.clients
            .get_client_no_ex(peer_id, ClientState::Invalid)
            .map(|_| "127.0.0.1".to_owned())
    }
    fn client_state(&self, peer_id: u16) -> ClientState {
        self.clients.get_client_state(peer_id)
    }
    fn client_event(&mut self, peer_id: u16, event: ClientStateEvent) {
        self.events.push((peer_id, event));
        let _ = self.clients.event(peer_id, event);
    }
    fn client_serialization_version(&self, peer_id: u16) -> u8 {
        self.clients
            .get_client_no_ex(peer_id, ClientState::Invalid)
            .map(|c| c.serialization_version)
            .unwrap_or(luanti_net::serverhandler::SER_FMT_VER_INVALID)
    }
    fn client_net_proto_version(&self, peer_id: u16) -> u16 {
        self.clients.get_protocol_version(peer_id)
    }
    fn deny_if_banned(&mut self, _peer_id: u16) -> Option<String> {
        None
    }
    fn set_client_cached_address(&mut self, peer_id: u16, addr_s: &str) {
        if let Some(c) = self.clients.get_client_no_ex_mut(peer_id, ClientState::Invalid) {
            c.set_cached_address(addr_s);
        }
    }
    fn set_client_pending_serialization_version(&mut self, peer_id: u16, ver: u8) {
        if let Some(c) = self.clients.get_client_no_ex_mut(peer_id, ClientState::Invalid) {
            c.set_pending_serialization_version(ver);
        }
    }
    fn set_client_name(&mut self, peer_id: u16, name: &str) {
        if let Some(c) = self.clients.get_client_no_ex_mut(peer_id, ClientState::Invalid) {
            c.set_name(name);
        }
    }
    fn set_client_allowed_auth_mechs(&mut self, peer_id: u16, mechs: u32) {
        if let Some(c) = self.clients.get_client_no_ex_mut(peer_id, ClientState::Invalid) {
            c.allowed_auth_mechs = mechs;
        }
    }
    fn set_client_net_proto_version(&mut self, peer_id: u16, ver: u16) {
        if let Some(c) = self.clients.get_client_no_ex_mut(peer_id, ClientState::Invalid) {
            c.net_proto_version = ver;
        }
    }
    fn set_client_encrypted_password(&mut self, peer_id: u16, enc_pwd: &str, create_player: bool) {
        if let Some(client) = self.clients.get_client_no_ex_mut(peer_id, ClientState::Invalid) {
            client.set_encrypted_password(enc_pwd);
            client.create_player_on_auth_success = create_player;
        }
    }

    fn is_singleplayer(&self) -> bool {
        self.singleplayer
    }
    fn any_client_in_state(&self, state: ClientState) -> bool {
        !self.clients.get_client_ids(state).is_empty()
    }
    fn player_connected(&self, name: &str) -> bool {
        self.players
            .get(name)
            .map(|e| e.player.m_peer_id != luanti_map::remoteplayer::PEER_ID_INEXISTENT)
            .unwrap_or(false)
    }
    fn protocol_version_min(&self) -> u16 {
        luanti_net::serverhandler::SERVER_PROTOCOL_VERSION_MIN
    }
    fn on_prejoinplayer(&mut self, name: &str, _addr_s: &str) -> Option<String> {
        self.prejoin_deny.get(name).cloned()
    }
    fn check_user_limit(&self, _name: &str, _addr_s: &str) -> bool {
        self.max_users > 0 && self.clients.count_active() >= self.max_users as usize
    }
    fn get_auth(&self, name: &str) -> Option<String> {
        self.auth_db.get(name).cloned()
    }
    fn default_password(&self) -> Option<String> {
        self.default_password.clone()
    }
    fn get_encoded_srp_verifier(&mut self, name: &str, password: &str) -> String {
        use luanti_util::srp::{create_salted_verification_key, SrpHashAlgorithm, SrpNgType};
        let (_, v) = create_salted_verification_key(
            SrpHashAlgorithm::Sha256,
            SrpNgType::Ng2048,
            name.as_bytes(),
            password.as_bytes(),
            None,
            &mut luanti_util::srp::OsSecureRand,
        )
        .unwrap_or_default();
        let salt = [0x5au8; 16];
        let mut pkt_field = format!("#1#{}", base64_encode(&salt));
        pkt_field.push('#');
        pkt_field.push_str(&base64_encode(&v));
        pkt_field
    }

    fn send_packet(&mut self, peer_id: u16, data: &[u8]) {
        self.push_sent(peer_id, data);
    }
    fn disconnect_peer(&mut self, peer_id: u16) {
        self.disconnected.push(peer_id);
    }

    fn send_item_def(&mut self, peer_id: u16) {
        // itemdef/nodedef network packets belong to the content-definition
        // wave; marker packets record the call in the harness
        self.push_sent(
            peer_id,
            &NetworkPacket::new(0x5B).old_forge_packet(),
        );
    }
    fn send_node_def(&mut self, peer_id: u16) {
        self.push_sent(peer_id, &NetworkPacket::new(0x5A).old_forge_packet());
    }
    fn send_media_announcement(&mut self, peer_id: u16, lang: &str) {
        PlayerServer::send_media_announcement(self, peer_id, lang);
    }
    fn set_client_lang_code(&mut self, peer_id: u16, lang: &str) {
        if let Some(c) = self.clients.get_client_no_ex_mut(peer_id, ClientState::Invalid) {
            c.set_lang_code(lang);
        }
    }
    fn send_movement(&mut self, peer_id: u16) {
        self.push_sent(peer_id, &NetworkPacket::new(0x33).old_forge_packet());
    }
    fn send_time_of_day(&mut self, peer_id: u16) {
        self.push_sent(peer_id, &NetworkPacket::new(0x29).old_forge_packet());
    }
    fn send_csm_restriction_flags(&mut self, peer_id: u16) {
        self.push_sent(peer_id, &NetworkPacket::new(0x51).old_forge_packet());
    }

    fn get_player_name(&self, peer_id: u16) -> Option<String> {
        self.player_by_peer_name(peer_id)
    }
    fn player_sao(&self, peer_id: u16) -> Option<SaoView> {
        let entry = self.player_entry(peer_id)?;
        let sao = entry.sao.as_ref()?.borrow();
        Some(SaoView {
            dead: sao.data.hp == 0,
            immortal: false,
            attached: false,
            base_position: mv3(sao.data.base_position),
            eye_position: mv3(sao.data.base_position),
            last_good_position: mv3(sao.data.base_position),
            hp: sao.data.hp as i32,
            id: sao.common.m_id as u32,
        })
    }
    fn max_hotbar_itemcount(&self, _peer_id: u16) -> u32 {
        8
    }
    fn set_wield_index(&mut self, peer_id: u16, index: u16) {
        if let Some(entry) = self.player_entry_mut(peer_id) {
            entry.session.wield_index = index;
        }
    }
    fn check_priv(&self, name: &str, priv_name: &str) -> bool {
        PlayerServer::check_priv(self, name, priv_name)
    }
    fn handle_chat(&mut self, name: &str, message: &[u16]) -> Option<String> {
        PlayerServer::handle_chat(self, name, message)
    }
    fn send_chat_message(&mut self, peer_id: u16, message_type: u8, text: &str) {
        let data = chat_message_packet("", text, message_type, self.now_s as u64);
        self.push_sent(peer_id, &data);
        self.chat_log.push((peer_id, message_type, text.to_owned()));
    }
    fn set_control(&mut self, peer_id: u16, update: PlayerControlUpdate) {
        if let Some(entry) = self.player_entry_mut(peer_id) {
            entry.session.control = update;
        }
    }
    fn sao_update(&mut self, peer_id: u16, update: SaoUpdate) {
        let Some(sao) = self
            .player_entry(peer_id)
            .and_then(|e| e.sao.as_ref().map(|s| s.clone()))
        else {
            return;
        };
        {
            let mut s = sao.borrow_mut();
            if let Some(pos) = update.base_position {
                let pos = nmv3(pos);
                s.data.base_position = pos;
                s.common.m_base_position = pos;
            }
            if let Some(speed) = update.speed {
                s.speed = nmv3(speed);
            }
            if let Some(p) = update.look_pitch {
                s.data.look_pitch = p;
            }
            if let Some(y) = update.player_yaw {
                s.data.yaw = y;
            }
            if let Some(fov) = update.fov {
                s.fov = fov;
            }
            if let Some(wr) = update.wanted_range {
                s.wanted_range = wr;
            }
            if let Some(ci) = update.camera_inverted {
                s.camera_inverted = ci;
            }
        }
        // keep the registry's session mirror in sync
        if let Some(entry) = self.player_entry_mut(peer_id) {
            if let Some(speed) = update.speed {
                entry.session.speed = speed;
            }
            if let Some(fov) = update.fov {
                entry.session.fov = fov;
            }
            if let Some(wr) = update.wanted_range {
                entry.session.wanted_range = wr;
            }
            if let Some(ci) = update.camera_inverted {
                entry.session.camera_inverted = ci;
            }
        }
    }
    fn check_movement_cheat(&mut self, _peer_id: u16) -> bool {
        self.trigger_movement_cheat
    }
    fn on_cheat(&mut self, peer_id: u16, what: &str) {
        self.chat_log.push((peer_id, 255, format!("cheat:{what}")));
    }
    fn send_move_player(&mut self, peer_id: u16) {
        PlayerServer::send_move_player(self, peer_id);
    }
    fn set_hp(&mut self, peer_id: u16, hp: i32, _reason: &str) {
        if let Some(sao) = self.player_entry(peer_id).and_then(|e| e.sao.clone()) {
            sao.borrow_mut().data.hp = hp.clamp(0, 65535) as u16;
        }
    }

    fn got_block(&mut self, _peer_id: u16, _pos: V3s16) {
        // map-send wave
    }
    fn set_block_not_sent(&mut self, _peer_id: u16, _pos: V3s16) {}
    fn is_block_on_wire(&self, _peer_id: u16, _blockpos: V3s16) -> bool {
        false
    }
    fn enqueue_block_emerge(&mut self, _peer_id: u16, _blockpos: V3s16, _generate: bool) {}
    fn get_node(&self, _pos: V3s16) -> Option<luanti_net::serverhandler::NodeView> {
        None
    }
    fn send_addnode(&mut self, _peer_id: u16, _pos: V3s16) {}

    fn set_inventory_modified(&mut self, _loc: &luanti_net::serverhandler::InventoryLocation) {}
    fn set_inventory_list_modified(
        &mut self,
        _loc: &luanti_net::serverhandler::InventoryLocation,
        _list: &str,
    ) {
    }
    fn check_detached_inventory_access(
        &self,
        _loc: &luanti_net::serverhandler::InventoryLocation,
        _name: &str,
    ) -> bool {
        false
    }
    fn apply_inventory_action(
        &mut self,
        _peer_id: u16,
        _player_name: &str,
        _action: &luanti_net::serverhandler::InventoryAction,
    ) {
    }

    fn check_interact_distance(&mut self, _peer_id: u16, _d: f32, _what: &str) -> bool {
        false
    }
    fn anticheat_interaction_enabled(&self) -> bool {
        false
    }
    fn anticheat_digging_enabled(&self) -> bool {
        false
    }
    fn get_active_object(
        &self,
        _object_id: u16,
    ) -> Option<luanti_net::serverhandler::ActiveObjectView> {
        None
    }
    fn no_cheat_dig_start(&mut self, _peer_id: u16, _pos: V3s16) {}
    fn check_dig_anticheat(
        &mut self,
        _peer_id: u16,
        _pos: V3s16,
        _node: luanti_net::serverhandler::NodeView,
    ) -> bool {
        false
    }
    fn node_on_punch(
        &mut self,
        _peer_id: u16,
        _pos: V3s16,
        _node: luanti_net::serverhandler::NodeView,
        _pointed: &luanti_net::serverhandler::PointedThing,
    ) {
    }
    fn node_on_dig(
        &mut self,
        _peer_id: u16,
        _pos: V3s16,
        _node: luanti_net::serverhandler::NodeView,
    ) {
    }
    fn item_node_placement_prediction(&mut self, _peer_id: u16) -> bool {
        false
    }
    fn item_on_place(
        &mut self,
        _peer_id: u16,
        _pointed: &luanti_net::serverhandler::PointedThing,
    ) -> bool {
        false
    }
    fn item_on_use(
        &mut self,
        _peer_id: u16,
        _pointed: &luanti_net::serverhandler::PointedThing,
    ) -> bool {
        false
    }
    fn item_on_secondary_use(
        &mut self,
        _peer_id: u16,
        _pointed: &luanti_net::serverhandler::PointedThing,
    ) -> bool {
        false
    }
    fn right_click_object(&mut self, _peer_id: u16, _object_id: u16) {}
    fn punch_object(
        &mut self,
        _peer_id: u16,
        _object_id: u16,
        _pointed: &luanti_net::serverhandler::PointedThing,
    ) {
    }
    fn set_time_from_building(&mut self, _peer_id: u16, _value: f32) {}
    fn send_inventory(&mut self, peer_id: u16) {
        PlayerServer::send_inventory(self, peer_id, true, false);
    }

    /* --- auth state lives directly in the registry-backed client --- */
    fn client_enc_pwd(&self, peer_id: u16) -> String {
        self.clients
            .get_client_no_ex(peer_id, ClientState::Invalid)
            .map(|c| c.enc_pwd.clone())
            .unwrap_or_default()
    }
    fn client_allowed_auth_mechs(&self, peer_id: u16) -> u32 {
        self.clients
            .get_client_no_ex(peer_id, ClientState::Invalid)
            .map(|c| c.allowed_auth_mechs)
            .unwrap_or(0)
    }
    fn client_chosen_mech(&self, peer_id: u16) -> u32 {
        self.clients
            .get_client_no_ex(peer_id, ClientState::Invalid)
            .map(|c| c.chosen_mech)
            .unwrap_or(0)
    }
    fn set_client_chosen_mech(&mut self, peer_id: u16, mech: u32) {
        if let Some(c) = self.clients.get_client_no_ex_mut(peer_id, ClientState::Invalid) {
            c.chosen_mech = mech;
        }
    }
    fn reset_client_chosen_mech(&mut self, peer_id: u16) {
        if let Some(c) = self.clients.get_client_no_ex_mut(peer_id, ClientState::Invalid) {
            c.reset_chosen_mech();
        }
    }
    fn client_create_player_on_auth_success(&self, peer_id: u16) -> bool {
        self.clients
            .get_client_no_ex(peer_id, ClientState::Invalid)
            .map(|c| c.create_player_on_auth_success)
            .unwrap_or(false)
    }
    fn set_client_create_player_on_auth_success(&mut self, peer_id: u16, value: bool) {
        if let Some(c) = self.clients.get_client_no_ex_mut(peer_id, ClientState::Invalid) {
            c.create_player_on_auth_success = value;
        }
    }
    fn create_auth(&mut self, name: &str, encpwd: &str) {
        self.auth_db.insert(name.to_owned(), encpwd.to_owned());
    }
    fn on_authplayer(&mut self, _name: &str, _addr_s: &str, _success: bool) {}
    fn set_password(&mut self, name: &str, encpwd: &str) -> bool {
        if self.auth_db.contains_key(name) {
            self.auth_db.insert(name.to_owned(), encpwd.to_owned());
            true
        } else {
            false
        }
    }
    fn disallow_empty_password(&self) -> bool {
        false
    }
    fn accept_auth(&mut self, peer_id: u16, for_sudo: bool) {
        PlayerServer::accept_auth(self, peer_id, for_sudo);
    }
    fn deny_sudo_access(&mut self, peer_id: u16) {
        self.push_sent(
            peer_id,
            &NetworkPacket::new(TOCLIENT_DENY_SUDO_MODE).old_forge_packet(),
        );
    }

    fn warn(&mut self, _message: &str) {}
    /// `TOSERVER_CLIENT_READY` (0x43) and `TOSERVER_REQUEST_MEDIA` (0x40)
    /// are table entries without net-crate handlers; this layer implements
    /// their upstream behaviour (`handle_client_ready` /
    /// `handle_request_media`, called by the transport layer on those
    /// opcodes).
    fn unported_command(&mut self, _peer_id: u16, _name: &str) {}
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use luanti_net::serverhandler::process_data;
    use luanti_net::serverpackets::{ToClientCommand, ToServerCommand};

    const PEER: u16 = 5;

    /// Drive a peer through INIT → HELLO → AUTH_ACCEPT → INIT2 → definitions
    /// with the events, without the SRP challenge (the auth wire flow is
    /// covered by luanti-net's srp_login tests).
    fn make_joined(name: &str, proto: u16) -> PlayerServer {
        let mut srv = PlayerServer::new();
        srv.connect_peer(PEER, 0);
        srv.clients.get_client_no_ex_mut(PEER, ClientState::Created).unwrap().net_proto_version = proto;
        srv.clients.get_client_no_ex_mut(PEER, ClientState::Created).unwrap().set_name(name);
        let _ = srv.clients.event(PEER, ClientStateEvent::Hello);
        let _ = srv.clients.event(PEER, ClientStateEvent::AuthAccept);
        let _ = srv.clients.event(PEER, ClientStateEvent::GotInit2);
        let _ = srv.clients.event(PEER, ClientStateEvent::SetDefinitionsSent);
        // CLIENT_READY: 4×u8 version + string16 full_ver + u16 formspec_ver;
        // runs stage_two_client_init (join) + CSE_SetClientReady
        let mut cr = NetworkPacket::new(0x43);
        cr.put_u8(5);
        cr.put_u8(7);
        cr.put_u8(0);
        cr.put_u8(0);
        let _ = cr.put_string16(b"5.7.0");
        cr.put_u16(3);
        srv.handle_client_ready(&as_wire(cr, PEER));
        srv
    }

    fn init_packet(name: &str, max_proto: u16) -> NetworkPacket {
        let mut pkt = NetworkPacket::new(ToServerCommand::Init as u16);
        pkt.put_u8(29); // max_ser_ver
        pkt.put_u16(0); // unused
        pkt.put_u16(37); // min net proto
        pkt.put_u16(max_proto);
        let _ = pkt.put_string16(name.as_bytes());
        pkt
    }

    /// re-forge with the loopback peer id (NetworkPacket carries peer_id on
    /// the wire header)
    fn as_wire(pkt: NetworkPacket, peer: u16) -> NetworkPacket {
        NetworkPacket::put_raw_packet(&pkt.old_forge_packet(), peer).unwrap()
    }

    fn sent_of(srv: &PlayerServer, peer: u16, cmd: u16) -> Vec<&Vec<u8>> {
        srv.sent
            .iter()
            .filter(|(p, d)| {
                *p == peer
                    && d.len() >= 2
                    && u16::from_be_bytes([d[0], d[1]]) == cmd
            })
            .map(|(_, d)| d)
            .collect()
    }

    #[test]
    fn wrong_init_deny() {
        let mut srv = PlayerServer::new();
        srv.connect_peer(PEER, 0);
        // empty name
        let pkt = init_packet("", 55);
        process_data(&mut srv, &as_wire(pkt, PEER)).unwrap();
        let denied = sent_of(&srv, PEER, ToClientCommand::AccessDenied as u16);
        assert_eq!(denied.len(), 1);
        // 0x0A packet: cmd(BE 2) + reason u8 + string16 custom reason
        assert_eq!(denied[0][2], AccessDeniedCode::WrongName as u8);
        assert_eq!(srv.clients.get_client_state(PEER), ClientState::Denied);
        assert_eq!(srv.disconnected, vec![PEER]);
    }

    #[test]
    fn wrong_chars_in_name_deny() {
        let mut srv = PlayerServer::new();
        srv.connect_peer(PEER, 0);
        let pkt = init_packet("bad name!", 55);
        process_data(&mut srv, &as_wire(pkt, PEER)).unwrap();
        let denied = sent_of(&srv, PEER, ToClientCommand::AccessDenied as u16);
        assert_eq!(denied.len(), 1);
        // 0x0A packet: 2 cmd + reason u8 + string16 custom reason
        assert_eq!(denied[0][2], AccessDeniedCode::WrongCharsInName as u8);
        assert_eq!(srv.clients.get_client_state(PEER), ClientState::Denied);
    }

    #[test]
    fn init_sends_hello_with_auth_mechs() {
        let mut srv = PlayerServer::new();
        srv.connect_peer(PEER, 0);
        let pkt = init_packet("player", 55);
        process_data(&mut srv, &as_wire(pkt, PEER)).unwrap();
        let hello = sent_of(&srv, PEER, ToClientCommand::Hello as u16);
        assert_eq!(hello.len(), 1);
        // Hello: cmd(BE 2) ver(1) comp u16 proto u16 mechs u32 BE at [7..11]
        let mechs = u32::from_be_bytes([
            hello[0][7], hello[0][8], hello[0][9], hello[0][10],
        ]);
        // fresh account (no auth entry, no default password) → FIRST_SRP
        assert_ne!(mechs & AuthMechanism::FIRST_SRP.bits(), 0);
        assert_eq!(srv.clients.get_client_state(PEER), ClientState::HelloSent);
        assert_eq!(srv.clients.get_client_no_ex(PEER, ClientState::Invalid).unwrap().get_name(), "player");
    }

    #[test]
    fn duplicate_name_deny() {
        let mut srv = PlayerServer::new();
        srv.connect_peer(PEER, 0);
        srv.connect_peer(PEER + 1, 0);
        // pretend the player is connected by creating the registry entry
        let mut player = RemotePlayer::new("player");
        player.m_peer_id = PEER;
        srv.players.insert("player".to_owned(), PlayerEntry {
            player,
            session: PlayerSession::default(),
            sao_id: 0,
            sao: None,
            is_new: false,
            last_login: 0,
        });
        let pkt = init_packet("player", 55);
        process_data(&mut srv, &as_wire(pkt, PEER + 1)).unwrap();
        let denied = sent_of(&srv, PEER + 1, ToClientCommand::AccessDenied as u16);
        assert_eq!(denied.len(), 1);
        assert_eq!(denied[0][2], AccessDeniedCode::AlreadyConnected as u8);
    }

    #[test]
    fn join_fires_on_newplayer_with_inventory_and_join_packets() {
        let srv = make_joined("player", 55);
        // The peer_id is bound by stage_two; assert join artifacts
        let entry = srv.player_entry(PEER).expect("player emerged");
        assert_eq!(entry.player.name, "player");
        assert!(entry.is_new);
        assert!(srv.on_newplayer.contains(&"player".to_owned()));
        assert!(srv.on_joinplayer.len() == 1);
        // inventory is present with the upstream default lists
        assert_eq!(entry.player.inventory.get_list("main").unwrap().get_size(), 32);
        assert_eq!(entry.player.inventory.get_list("craft").unwrap().get_size(), 9);
        // the join packet burst: MOVE_PLAYER, PRIVILEGES, INVENTORY
        assert_eq!(sent_of(&srv, PEER, ToClientCommand::MovePlayer as u16).len(), 1);
        assert_eq!(sent_of(&srv, PEER, ToClientCommand::Inventory as u16).len(), 1);
        let privs = sent_of(&srv, PEER, TOCLIENT_PRIVILEGES);
        assert_eq!(privs.len(), 1);
        // default_privs "interact, shout": u16 count = 2
        let count = u16::from_be_bytes([privs[0][2], privs[0][3]]);
        assert_eq!(count, 2);
        // state machine reached Active
        assert_eq!(srv.clients.get_client_state(PEER), ClientState::Active);
    }

    #[test]
    fn playerpos_updates_sao_with_100_scaling_and_moveplayer_on_cheat() {
        let mut srv = make_joined("player", 55);
        srv.clients.get_client_no_ex_mut(PEER, ClientState::Invalid).unwrap().serialization_version = 29;
        srv.clients.get_client_no_ex_mut(PEER, ClientState::Invalid).unwrap().set_pending_serialization_version(29);
        srv.clients.get_client_no_ex_mut(PEER, ClientState::Invalid).unwrap().confirm_serialization_version();

        let mut pkt = NetworkPacket::new(0x23); // TOSERVER_PLAYERPOS
        pkt.put_u32(123400); // pos.X * 100
        pkt.put_u32(56700);
        pkt.put_u32(0);
        pkt.put_u32(0); // speed
        pkt.put_u32(0);
        pkt.put_u32(0);
        pkt.put_u32(100); // pitch * 100 → 1.0
        pkt.put_u32(36600); // yaw * 100 → 366 → wraps to 6.0
        pkt.put_u32(0); // keys
        pkt.put_u8(72); // fov * 80 → 0.9
        pkt.put_u8(5); // wanted range
        process_data(&mut srv, &as_wire(pkt.clone(), PEER)).unwrap();

        let entry = srv.player_entry(PEER).unwrap();
        let sao = entry.sao.as_ref().unwrap().borrow();
        assert!((sao.data.base_position.x - 1234.0).abs() < 0.01);
        assert!((sao.data.base_position.y - 567.0).abs() < 0.01);
        assert!((sao.data.look_pitch - 1.0).abs() < 0.001);
        // yaw wraps into [0, 360)
        assert!((sao.data.yaw - 6.0).abs() < 0.001);
        assert!((entry.session.fov - 0.9).abs() < 0.001);
        assert_eq!(entry.session.wanted_range, 5);
        drop(sao);

        // movement cheat → MovePlayer correction + cheat callback
        let move_before = sent_of(&srv, PEER, ToClientCommand::MovePlayer as u16).len();
        srv.trigger_movement_cheat = true;
        process_data(&mut srv, &as_wire(pkt.clone(), PEER)).unwrap();
        let move_after = sent_of(&srv, PEER, ToClientCommand::MovePlayer as u16).len();
        assert_eq!(move_after, move_before + 1);
        assert!(srv.chat_log.iter().any(|(_, t, text)| *t == 255 && text == "cheat:moved_too_fast"));
    }

    #[test]
    fn chat_rate_limit_flooding_kick_and_ok() {
        let mut srv = make_joined("player", 55);
        srv.chat_message_limit_per_10sec = 10.0;
        srv.chat_message_limit_trigger_kick = 3;
        {
            let entry = srv.player_entry_mut(PEER).unwrap();
            entry.player.chat_message_limit_per_10sec = 10.0;
            entry.player.chat_message_limit_trigger_kick = 3;
            entry.player.m_chat_message_allowance = 0.0;
            entry.player.m_last_chat_message_sent = now_unix();
            entry.player.m_message_rate_overhead = 0;
        }

        // 1st: flooding (allowance exhausted) → system reply, no broadcast
        let reply = srv.handle_chat("player", &utf8_to_wide("hi")).unwrap();
        assert!(reply.contains("You cannot send more messages"));
        assert!(srv.chat_log.iter().all(|(_, t, _)| *t != CHATMESSAGE_TYPE_SYSTEM));

        // keep flooding until the kick overhead trips (overhead 3 → kick)
        let mut kicked = false;
        for _ in 0..4 {
            // between calls the real clock barely moves; allowance stays 0
            if srv.handle_chat("player", &utf8_to_wide("hi")).is_none() {
                kicked = true;
                break;
            }
        }
        assert!(kicked);
        assert_eq!(srv.disconnected.last(), Some(&PEER));
        let denied = sent_of(&srv, PEER, ToClientCommand::AccessDenied as u16);
        assert_eq!(denied.len(), 1);

        // happy path: refill allowance, message broadcasts
        srv.connect_peer(PEER, 0);
        let _ = srv.clients.event(PEER, ClientStateEvent::Disconnect); // reset state machine bookkeeping? (denied state stays)
        {
            let entry = srv.player_entry_mut(PEER).unwrap();
            entry.player.m_chat_message_allowance = 10.0;
            entry.player.m_message_rate_overhead = 0;
        }
        srv.chat_log.clear();
        assert!(srv.handle_chat("player", &utf8_to_wide("hello world")).is_none());
        assert!(srv.chat_log.iter().any(|(_, t, text)| *t == CHATMESSAGE_TYPE_SYSTEM && text.contains("<player> hello world")));
    }

    #[test]
    fn chat_requires_shout_priv() {
        let mut srv = make_joined("player", 55);
        srv.privs_db.insert("player".to_owned(), HashSet::new()); // no privs
        let reply = srv.handle_chat("player", &utf8_to_wide("hi")).unwrap();
        assert_eq!(reply, "-!- You don't have permission to shout.");
        assert!(srv.chat_log.is_empty());
    }

    #[test]
    fn media_announcement_empty_and_request_media_unknown() {
        let mut srv = make_joined("player", 55);
        srv.remote_media = "https://media.example.com".to_owned();
        srv.clients.get_client_no_ex_mut(PEER, ClientState::Invalid).unwrap().net_proto_version = 55;
        let before = srv.sent.len();
        srv.send_media_announcement(PEER, "en");
        let data = &srv.sent[before].1;
        assert_eq!(u16::from_be_bytes([data[0], data[1]]), TOCLIENT_ANNOUNCE_MEDIA);
        // long-string form: u32 len + zstd frame + string16 remote media;
        // check the remote-media tail parses out
        let l = u32::from_be_bytes([data[2], data[3], data[4], data[5]]) as usize;
        assert!(data.len() > 2 + 4 + l);
        let tail = &data[6 + l..];
        let remote_len = u16::from_be_bytes([tail[0], tail[1]]) as usize;
        assert_eq!(remote_len, srv.remote_media.len());
        assert_eq!(&tail[2..2 + remote_len], srv.remote_media.as_bytes());

        // REQUEST_MEDIA with an unknown file: recorded, nothing sent
        let req_before = srv.sent.len();
        let mut pkt = NetworkPacket::new(0x40);
        pkt.put_u16(1);
        let _ = pkt.put_string16("missing.png".as_bytes());
        let parsed = NetworkPacket::put_raw_packet(&pkt.old_forge_packet(), PEER).unwrap();
        srv.handle_request_media(&parsed);
        assert_eq!(srv.media_unknown_requests, vec!["missing.png".to_owned()]);
        assert_eq!(srv.sent.len(), req_before);
    }
}
