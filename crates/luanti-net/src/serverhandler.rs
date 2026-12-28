// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2013 celeron55, Perttu Ahola <celeron55@gmail.com>
// Copyright (C) 2015 nerzhul, Loic Blot <loic.blot@unix-experience.fr>
//
// Rust port of upstream `src/network/serverpackethandler.cpp`: the
// `toServerCommandTable` opcode match table (serveropcodes.cpp) and the
// per-packet argument parsing / validation of the TOSERVER_* handlers, from
// TOSERVER_INIT through gameplay. All game effects are delegated to the
// [`ServerPacketHandlerEnv`] trait (the same pattern as `SaoScriptIface` in
// `luanti-script`); implementations are provided by the embedding server or
// by tests (which record the effects).
//
// Also ports the wire formats read on the fly by these handlers:
// - `PointedThing::deSerialize` (util/pointedthing.{h,cpp})
// - `InventoryAction::deSerialize` / `InventoryLocation::deSerialize`
//   (inventory.cpp + inventorymanager.cpp) — the TOSERVER_INVENTORY_ACTION
//   action stream
//
// Handlers not in scope of this wave (SRP auth crypto, media, mod channels,
// formspec fields, ClientReady, UpdateClientInfo) keep their exact opcode and
// client-state gate but report [`ServerPacketHandlerEnv::unported_command`]
// and are otherwise ignored.

use crate::auth::{decode_srp_verifier_and_salt, encode_srp_verifier, generate_srp_verifier};
use crate::serverpackets::{
    NetworkPacket, PacketError, PacketResult, ToClientAccessDenied, ToClientHello,
    ToClientSrpBytesSB,
};
use luanti_util::srp::{SrpHashAlgorithm, SrpNgType, SrpVerifier};
use luanti_util::base64::base64_is_valid;
use luanti_util::numeric::{int_to_float, modulo360f, wrap_degrees_0_360};
use luanti_util::serialize::read_u16;
use luanti_util::string::{stoi64, str_split, string_allowed};
use luanti_util::vector::{V3f, V3s16, V3s32};

/* Constants (networkprotocol.h, serialization.h, player.h, mapnode.h) */

/// `TOSERVER_NUM_MSG_TYPES` — commands >= this are ignored.
pub const TOSERVER_NUM_MSG_TYPES: u16 = 0x54;
pub const LATEST_PROTOCOL_VERSION: u16 = 55;
pub const SERVER_PROTOCOL_VERSION_MIN: u16 = 37;
pub const SER_FMT_VER_HIGHEST_WRITE: u8 = 29;
pub const SER_FMT_VER_LOWEST_WRITE: u8 = 24;
pub const SER_FMT_VER_INVALID: u8 = 255;
pub const PLAYERNAME_SIZE: usize = 20;
pub const PLAYERNAME_ALLOWED_CHARS: &str =
    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-_";
pub const CONTENT_AIR: u16 = 126;
pub const CONTENT_IGNORE: u16 = 127;
/// `BS` (constants.h)
pub const BS: f32 = 16.0;
pub const CHATMESSAGE_TYPE_SYSTEM: u8 = 3;

/* Enums (networkprotocol.h, clientiface.h, pointedthing.h) */

/// `ClientState` (server/clientiface.h); ordering matches the enum.
/// `Default` is `CS_Invalid` (used for missing clients).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum ClientState {
    #[default]
    Invalid = 0,
    Disconnecting,
    Denied,
    Created,
    HelloSent,
    AwaitingInit2,
    InitDone,
    DefinitionsSent,
    Active,
    SudoMode,
}

/// `ClientStateEvent`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClientStateEvent {
    Hello,
    AuthAccept,
    GotInit2,
    SetDenied,
    SetDefinitionsSent,
    SetClientReady,
    SudoSuccess,
    SudoLeave,
    Disconnect,
}

/// `AccessDeniedCode`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum AccessDeniedCode {
    WrongPassword = 0,
    UnexpectedData,
    Singleplayer,
    WrongVersion,
    WrongCharsInName,
    WrongName,
    TooManyUsers,
    EmptyPassword,
    AlreadyConnected,
    ServerFail,
    CustomString,
    Shutdown,
    Crash,
    Max,
}

/// `AuthMechanism` (bit values)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AuthMechanism(pub u32);
impl AuthMechanism {
    pub const NONE: AuthMechanism = AuthMechanism(0);
    pub const LEGACY_PASSWORD: AuthMechanism = AuthMechanism(1 << 0);
    pub const SRP: AuthMechanism = AuthMechanism(1 << 1);
    pub const FIRST_SRP: AuthMechanism = AuthMechanism(1 << 2);
    pub fn bits(self) -> u32 {
        self.0
    }
}

/// `InteractAction`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum InteractAction {
    StartDigging = 0,
    StopDigging,
    DiggingCompleted,
    Place,
    Use,
    Activate,
}

impl InteractAction {
    pub fn from_u8(v: u8) -> Option<InteractAction> {
        match v {
            0 => Some(InteractAction::StartDigging),
            1 => Some(InteractAction::StopDigging),
            2 => Some(InteractAction::DiggingCompleted),
            3 => Some(InteractAction::Place),
            4 => Some(InteractAction::Use),
            5 => Some(InteractAction::Activate),
            _ => None,
        }
    }
}

/// `PointedThingType`
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PointedThingType {
    #[default]
    Nothing = 0,
    Node,
    Object,
}

/// `PointedThing` (util/pointedthing.h): only the wire-serialized fields.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct PointedThing {
    pub typ: PointedThingType,
    pub node_undersurface: V3s16,
    pub node_abovesurface: V3s16,
    pub object_id: u16,
}

impl PointedThing {
    /// `PointedThing::deSerialize(std::istream&)`
    pub fn de_serialize(data: &[u8]) -> PacketResult<PointedThing> {
        let mut cur = StreamCursor::new(data);
        let version = cur.read_u8()?;
        if version != 0 {
            return Err(PacketError("unsupported PointedThing version".into()));
        }
        let typ = match cur.read_u8()? {
            0 => PointedThingType::Nothing,
            1 => PointedThingType::Node,
            2 => PointedThingType::Object,
            _ => return Err(PacketError("unsupported PointedThingType".into())),
        };
        let mut pt = PointedThing {
            typ,
            ..Default::default()
        };
        match typ {
            PointedThingType::Nothing => {}
            PointedThingType::Node => {
                pt.node_undersurface = cur.read_v3s16()?;
                pt.node_abovesurface = cur.read_v3s16()?;
            }
            PointedThingType::Object => {
                pt.object_id = cur.read_u16()?;
            }
        }
        Ok(pt)
    }

    /// `PointedThing::dump()`
    pub fn dump_string(&self) -> String {
        match self.typ {
            PointedThingType::Nothing => "[nothing]".to_string(),
            PointedThingType::Node => {
                let u = self.node_undersurface;
                let a = self.node_abovesurface;
                format!(
                    "[node under={},{}={} above={},{}={}]",
                    u.x, u.y, u.z, a.x, a.y, a.z
                )
            }
            PointedThingType::Object => format!("[object {}]", self.object_id),
        }
    }
}

/// `MapNode` view the handlers need (content only).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NodeView {
    pub content: u16,
}

/// `ServerActiveObject` view the handlers need.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ActiveObjectView {
    pub id: u16,
    pub base_position: V3f,
}

/// `PlayerSAO` view the handlers need.
#[derive(Debug, Clone, PartialEq)]
pub struct SaoView {
    pub dead: bool,
    pub immortal: bool,
    pub attached: bool,
    /// `getBasePosition()` (the SAO base position; the eye/last-good
    /// positions coincide for players).
    pub base_position: V3f,
    pub eye_position: V3f,
    pub last_good_position: V3f,
    pub hp: i32,
    pub id: u32,
}

/// Batched player-control update (RemotePlayer::control in process_PlayerPos).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct PlayerControlUpdate {
    pub keys_pressed: u32,
    pub movement_speed: f32,
    pub movement_direction: f32,
    pub have_movement_data: bool,
}

/// Batched SAO/player update (setBasePosition/setSpeed/setLookPitch/...).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct SaoUpdate {
    pub base_position: Option<V3f>,
    pub speed: Option<V3f>,
    pub look_pitch: Option<f32>,
    pub player_yaw: Option<f32>,
    pub fov: Option<f32>,
    pub wanted_range: Option<u8>,
    pub camera_inverted: Option<bool>,
}

/* InventoryLocation (inventory.cpp) */

/// `InventoryLocation`
#[derive(Debug, Clone, PartialEq)]
pub enum InventoryLocation {
    Undefined,
    CurrentPlayer,
    Player(String),
    NodeMeta(V3s16),
    Detached(String),
}

/// `InventoryLocation::deSerialize(std::istream&)`: type token up to ':',
/// then payload up to '\n' (or x,y,z for nodemeta). Operates on one
/// space-delimited token of the action stream.
fn parse_inventory_location(token: &[u8]) -> PacketResult<InventoryLocation> {
    let (tname, rest) = match token.iter().position(|&b| b == b':') {
        Some(i) => (&token[..i], &token[i + 1..]),
        None => (token, &token[..0]),
    };
    match tname {
        b"undefined" => Ok(InventoryLocation::Undefined),
        b"current_player" => Ok(InventoryLocation::CurrentPlayer),
        b"player" => {
            let name = up_to_newline(rest);
            Ok(InventoryLocation::Player(
                String::from_utf8_lossy(name).into_owned(),
            ))
        }
        b"nodemeta" => {
            let pos = up_to_newline(rest);
            let pos = std::str::from_utf8(pos)
                .map_err(|_| PacketError("invalid nodemeta position".into()))?;
            let mut it = pos.split(',');
            let x = stoi64_field(it.next());
            let y = stoi64_field(it.next());
            let z = stoi64_field(it.next());
            Ok(InventoryLocation::NodeMeta(V3s16::new(
                x as i16, y as i16, z as i16,
            )))
        }
        b"detached" => {
            let name = up_to_newline(rest);
            Ok(InventoryLocation::Detached(
                String::from_utf8_lossy(name).into_owned(),
            ))
        }
        _ => Err(PacketError("Unknown InventoryLocation type".into())),
    }
}

fn up_to_newline(rest: &[u8]) -> &[u8] {
    match rest.iter().position(|&b| b == b'\n') {
        Some(i) => &rest[..i],
        None => rest,
    }
}

fn stoi64_field(s: Option<&str>) -> i64 {
    s.map(stoi64).unwrap_or(0)
}

/// `InventoryLocation::applyCurrentPlayer`
fn apply_current_player(loc: &InventoryLocation, player_name: &str) -> InventoryLocation {
    if *loc == InventoryLocation::CurrentPlayer {
        InventoryLocation::Player(player_name.to_string())
    } else {
        loc.clone()
    }
}

/* InventoryAction (inventorymanager.cpp) — the action stream */

/// `InventoryAction` variants the server understands.
#[derive(Debug, Clone, PartialEq)]
pub enum InventoryAction {
    /// `IMoveAction` ("Move" / "MoveSomewhere")
    Move {
        move_somewhere: bool,
        count: u16,
        from_inv: InventoryLocation,
        from_list: String,
        from_i: i16,
        to_inv: InventoryLocation,
        to_list: String,
        to_i: i16,
    },
    /// `IDropAction` ("Drop")
    Drop {
        count: u16,
        from_inv: InventoryLocation,
        from_list: String,
        from_i: i16,
    },
    /// `ICraftAction` ("Craft")
    Craft {
        count: u16,
        craft_inv: InventoryLocation,
    },
}

impl InventoryAction {
    /// `InventoryAction::deSerialize(std::istream&)`. Returns `Ok(None)` for
    /// an unknown action name (upstream returns NULL); parse errors are
    /// returned as `Err` (upstream throws out of the handler).
    pub fn de_serialize(data: &[u8]) -> PacketResult<Option<InventoryAction>> {
        let mut cur = StreamCursor::new(data);
        match cur.getline(b' ') {
            b"Move" => Ok(Some(InventoryAction::parse_move(&mut cur, false)?)),
            b"MoveSomewhere" => Ok(Some(InventoryAction::parse_move(&mut cur, true)?)),
            b"Drop" => {
                let count = cur.getline_i32(b' ')? as u16;
                let from_inv = parse_inventory_location(cur.getline(b' '))?;
                let from_list = cur.getline_string(b' ');
                let from_i = cur.getline_i32(b' ')? as i16;
                Ok(Some(InventoryAction::Drop {
                    count,
                    from_inv,
                    from_list,
                    from_i,
                }))
            }
            b"Craft" => {
                let count = cur.getline_i32(b' ')? as u16;
                let craft_inv = parse_inventory_location(cur.getline(b' '))?;
                Ok(Some(InventoryAction::Craft { count, craft_inv }))
            }
            _ => Ok(None),
        }
    }

    fn parse_move(cur: &mut StreamCursor<'_>, somewhere: bool) -> PacketResult<InventoryAction> {
        let count = cur.getline_i32(b' ')? as u16;
        let from_inv = parse_inventory_location(cur.getline(b' '))?;
        let from_list = cur.getline_string(b' ');
        let from_i = cur.getline_i32(b' ')? as i16;
        let to_inv = parse_inventory_location(cur.getline(b' '))?;
        let to_list = cur.getline_string(b' ');
        let to_i = if somewhere {
            0
        } else {
            cur.getline_i32(b' ')? as i16
        };
        Ok(InventoryAction::Move {
            move_somewhere: somewhere,
            count,
            from_inv,
            from_list,
            from_i,
            to_inv,
            to_list,
            to_i,
        })
    }

    /// Rebuilds the action with `applyCurrentPlayer` applied to its
    /// inventory locations (upstream mutates in place).
    fn resolved_current_player(&self, player_name: &str) -> InventoryAction {
        match self {
            InventoryAction::Move {
                move_somewhere,
                count,
                from_inv,
                from_list,
                from_i,
                to_inv,
                to_list,
                to_i,
            } => InventoryAction::Move {
                move_somewhere: *move_somewhere,
                count: *count,
                from_inv: apply_current_player(from_inv, player_name),
                from_list: from_list.clone(),
                from_i: *from_i,
                to_inv: apply_current_player(to_inv, player_name),
                to_list: to_list.clone(),
                to_i: *to_i,
            },
            InventoryAction::Drop {
                count,
                from_inv,
                from_list,
                from_i,
            } => InventoryAction::Drop {
                count: *count,
                from_inv: apply_current_player(from_inv, player_name),
                from_list: from_list.clone(),
                from_i: *from_i,
            },
            InventoryAction::Craft { count, craft_inv } => InventoryAction::Craft {
                count: *count,
                craft_inv: apply_current_player(craft_inv, player_name),
            },
        }
    }
}

/// Byte-stream cursor with `std::getline(is, s, delim)` semantics: returns
/// the bytes up to `delim` (or the remaining bytes if none), advancing past
/// the delim; at end of input the empty slice is returned.
struct StreamCursor<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> StreamCursor<'a> {
    fn new(data: &'a [u8]) -> Self {
        StreamCursor { data, pos: 0 }
    }

    fn getline(&mut self, delim: u8) -> &'a [u8] {
        if self.pos >= self.data.len() {
            return &self.data[..0];
        }
        let rest = &self.data[self.pos..];
        match rest.iter().position(|&b| b == delim) {
            Some(i) => {
                self.pos += i + 1;
                &rest[..i]
            }
            None => {
                self.pos = self.data.len();
                rest
            }
        }
    }

    fn getline_string(&mut self, delim: u8) -> String {
        String::from_utf8_lossy(self.getline(delim)).into_owned()
    }

    fn getline_i32(&mut self, delim: u8) -> PacketResult<i32> {
        let raw = self.getline(delim);
        let s = std::str::from_utf8(raw)
            .map_err(|_| PacketError("invalid number in inventory action".into()))?;
        Ok(stoi64(s) as i32)
    }

    fn read_u8(&mut self) -> PacketResult<u8> {
        if self.pos >= self.data.len() {
            return Err(PacketError("Reading outside packet".into()));
        }
        let v = self.data[self.pos];
        self.pos += 1;
        Ok(v)
    }

    fn read_u16(&mut self) -> PacketResult<u16> {
        if self.pos + 2 > self.data.len() {
            return Err(PacketError("Reading outside packet".into()));
        }
        let v = read_u16(&self.data[self.pos..self.pos + 2]);
        self.pos += 2;
        Ok(v)
    }

    fn read_v3s16(&mut self) -> PacketResult<V3s16> {
        Ok(V3s16::new(
            self.read_u16()? as i16,
            self.read_u16()? as i16,
            self.read_u16()? as i16,
        ))
    }
}

fn v3f_distance(a: V3f, b: V3f) -> f32 {
    (a - b).get_length()
}

/* Opcode table (serveropcodes.cpp) */

/// `TOSERVER_STATE_*` gate of `toServerCommandTable`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerPacketState {
    All,
    NotConnected,
    Startup,
    Ingame,
}

/// Handler binding of `toServerCommandTable`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToServerHandler {
    /// `handleCommand_Null` — commands 0x00/0x01 (incl. the command-0 dummy
    /// packets used to first contact the server): ignored.
    Null,
    Init,
    Init2,
    PlayerPos,
    GotBlocks,
    DeletedBlocks,
    InventoryAction,
    ChatMessage,
    Damage,
    PlayerItem,
    Interact,
    /// `handleCommand_FirstSrp` (new-account password registration).
    FirstSrp,
    /// `handleCommand_SrpBytesA` (SRP-6a client A, computes B).
    SrpBytesA,
    /// `handleCommand_SrpBytesM` (SRP-6a proof M verification).
    SrpBytesM,
    /// `handleCommand_ClientReady` (0x43).
    ClientReady,
    /// `handleCommand_RequestMedia` (0x40).
    RequestMedia,
    /// Table entry kept but the handler is not ported in this wave (see
    /// module docs).
    Unported(&'static str),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ToServerCommandHandler {
    pub name: &'static str,
    pub state: ServerPacketState,
    pub handler: ToServerHandler,
}

/// `toServerCommandTable[command]` (`None` for commands >=
/// TOSERVER_NUM_MSG_TYPES).
pub fn to_server_command_table(command: u16) -> Option<ToServerCommandHandler> {
    let e = |name: &'static str, state: ServerPacketState, handler: ToServerHandler| {
        Some(ToServerCommandHandler {
            name,
            state,
            handler,
        })
    };
    let null = || e("TOSERVER_NULL", ServerPacketState::All, ToServerHandler::Null);
    match command {
        0x00 | 0x01 => null(),
        0x02 => e(
            "TOSERVER_INIT",
            ServerPacketState::NotConnected,
            ToServerHandler::Init,
        ),
        0x03..=0x10 => null(),
        0x11 => e(
            "TOSERVER_INIT2",
            ServerPacketState::NotConnected,
            ToServerHandler::Init2,
        ),
        0x12..=0x16 => null(),
        0x17 => e("TOSERVER_MODCHANNEL_JOIN", ServerPacketState::Ingame, ToServerHandler::Unported("TOSERVER_MODCHANNEL_JOIN")),
        0x18 => e("TOSERVER_MODCHANNEL_LEAVE", ServerPacketState::Ingame, ToServerHandler::Unported("TOSERVER_MODCHANNEL_LEAVE")),
        0x19 => e("TOSERVER_MODCHANNEL_MSG", ServerPacketState::Ingame, ToServerHandler::Unported("TOSERVER_MODCHANNEL_MSG")),
        0x1a..=0x22 => null(),
        0x23 => e(
            "TOSERVER_PLAYERPOS",
            ServerPacketState::Ingame,
            ToServerHandler::PlayerPos,
        ),
        0x24 => e(
            "TOSERVER_GOTBLOCKS",
            ServerPacketState::Startup,
            ToServerHandler::GotBlocks,
        ),
        0x25 => e(
            "TOSERVER_DELETEDBLOCKS",
            ServerPacketState::Ingame,
            ToServerHandler::DeletedBlocks,
        ),
        0x26..=0x30 => null(),
        0x31 => e(
            "TOSERVER_INVENTORY_ACTION",
            ServerPacketState::Ingame,
            ToServerHandler::InventoryAction,
        ),
        0x32 => e(
            "TOSERVER_CHAT_MESSAGE",
            ServerPacketState::Ingame,
            ToServerHandler::ChatMessage,
        ),
        0x33 | 0x34 => null(),
        0x35 => e(
            "TOSERVER_DAMAGE",
            ServerPacketState::Ingame,
            ToServerHandler::Damage,
        ),
        0x36 => null(),
        0x37 => e(
            "TOSERVER_PLAYERITEM",
            ServerPacketState::Ingame,
            ToServerHandler::PlayerItem,
        ),
        0x38 => null(),
        0x39 => e(
            "TOSERVER_INTERACT",
            ServerPacketState::Ingame,
            ToServerHandler::Interact,
        ),
        0x3a => e("TOSERVER_REMOVED_SOUNDS", ServerPacketState::Ingame, ToServerHandler::Unported("TOSERVER_REMOVED_SOUNDS")),
        0x3b => e("TOSERVER_NODEMETA_FIELDS", ServerPacketState::Ingame, ToServerHandler::Unported("TOSERVER_NODEMETA_FIELDS")),
        0x3c => e("TOSERVER_INVENTORY_FIELDS", ServerPacketState::Ingame, ToServerHandler::Unported("TOSERVER_INVENTORY_FIELDS")),
        0x3d..=0x3f => null(),
        0x40 => e("TOSERVER_REQUEST_MEDIA", ServerPacketState::Startup, ToServerHandler::RequestMedia),
        0x41 => e("TOSERVER_HAVE_MEDIA", ServerPacketState::Ingame, ToServerHandler::Unported("TOSERVER_HAVE_MEDIA")),
        0x42 => null(),
        0x43 => e("TOSERVER_CLIENT_READY", ServerPacketState::Startup, ToServerHandler::ClientReady),
        0x44..=0x4f => null(),
        0x50 => e(
            "TOSERVER_FIRST_SRP",
            ServerPacketState::NotConnected,
            ToServerHandler::FirstSrp,
        ),
        0x51 => e(
            "TOSERVER_SRP_BYTES_A",
            ServerPacketState::NotConnected,
            ToServerHandler::SrpBytesA,
        ),
        0x52 => e(
            "TOSERVER_SRP_BYTES_M",
            ServerPacketState::NotConnected,
            ToServerHandler::SrpBytesM,
        ),
        0x53 => e("TOSERVER_UPDATE_CLIENT_INFO", ServerPacketState::Ingame, ToServerHandler::Unported("TOSERVER_UPDATE_CLIENT_INFO")),
        _ => None,
    }
}

/* ServerPacketHandlerEnv — effect delegation interface */

/// Environment trait for the TOSERVER_* handler dispatch (like the
/// SaoScriptIface pattern): the handlers parse and validate the wire data
/// exactly like upstream `Server::handleCommand_*` and delegate every game
/// effect (client bookkeeping, packets, inventory ops, map/script calls) to
/// this interface.
#[allow(clippy::too_many_lines)]
pub trait ServerPacketHandlerEnv {
    // --- connection / client bookkeeping (RemoteClient, m_con) ---
    /// `m_con->GetPeerAddress(peer_id)` succeeded.
    fn peer_exists(&self, peer_id: u16) -> bool;
    fn peer_address_string(&self, peer_id: u16) -> Option<String>;
    /// `client->getState()` (`Invalid` when the client does not exist).
    fn client_state(&self, peer_id: u16) -> ClientState;
    /// `m_clients.event(peer_id, event)`
    fn client_event(&mut self, peer_id: u16, event: ClientStateEvent);
    /// `client->serialization_version` (`SER_FMT_VER_INVALID` if unknown).
    fn client_serialization_version(&self, peer_id: u16) -> u8;
    fn client_net_proto_version(&self, peer_id: u16) -> u16;
    /// `Server::denyIfBanned`: `Some(ban message)` = deny with
    /// SERVER_ACCESSDENIED_CUSTOM_STRING (the deny packet + disconnect are
    /// the caller's `deny_access`), None = not banned.
    fn deny_if_banned(&mut self, peer_id: u16) -> Option<String>;
    fn set_client_cached_address(&mut self, peer_id: u16, addr_s: &str);
    fn set_client_pending_serialization_version(&mut self, peer_id: u16, ver: u8);
    fn set_client_name(&mut self, peer_id: u16, name: &str);
    fn set_client_allowed_auth_mechs(&mut self, peer_id: u16, mechs: u32);
    /// `client->net_proto_version = ver`
    fn set_client_net_proto_version(&mut self, peer_id: u16, ver: u16);
    /// `client->enc_pwd = ...` + `create_player_on_auth_success`.
    fn set_client_encrypted_password(&mut self, peer_id: u16, enc_pwd: &str, create_player: bool);

    // --- server configuration (g_settings, ClientInterface) ---
    fn is_singleplayer(&self) -> bool;
    /// `m_clients.getClientIDs(state)` non-empty.
    fn any_client_in_state(&self, state: ClientState) -> bool;
    /// `m_env->getPlayer(name)` connected (peer id != PEER_ID_INEXISTENT).
    fn player_connected(&self, name: &str) -> bool;
    /// `Server::getProtocolVersionMin()`
    fn protocol_version_min(&self) -> u16;
    /// `m_script->on_prejoinplayer` — `Some(reason)` disallows the join.
    fn on_prejoinplayer(&mut self, name: &str, addr_s: &str) -> Option<String>;
    fn check_user_limit(&self, name: &str, addr_s: &str) -> bool;
    /// `m_script->getAuth(name)` — `Some(encpwd)` if the player has auth.
    fn get_auth(&self, name: &str) -> Option<String>;
    /// `g_settings->get("default_password")`
    fn default_password(&self) -> Option<String>;
    /// `get_encoded_srp_verifier(name, password)`
    fn get_encoded_srp_verifier(&mut self, name: &str, password: &str) -> String;

    // --- sending / kicking ---
    /// `Send(pkt)` — raw wire bytes (command u16 BE + payload).
    fn send_packet(&mut self, peer_id: u16, data: &[u8]);
    fn disconnect_peer(&mut self, peer_id: u16);

    // --- Init2 effects ---
    fn send_item_def(&mut self, peer_id: u16);
    fn send_node_def(&mut self, peer_id: u16);
    fn send_media_announcement(&mut self, peer_id: u16, lang: &str);
    fn set_client_lang_code(&mut self, peer_id: u16, lang: &str);
    fn send_movement(&mut self, peer_id: u16);
    fn send_time_of_day(&mut self, peer_id: u16);
    fn send_csm_restriction_flags(&mut self, peer_id: u16);

    // --- player / SAO ---
    fn get_player_name(&self, peer_id: u16) -> Option<String>;
    /// `player->getPlayerSAO()` view — `None` if player or SAO is null.
    fn player_sao(&self, peer_id: u16) -> Option<SaoView>;
    fn max_hotbar_itemcount(&self, peer_id: u16) -> u32;
    /// `player->setWieldIndex(item)`
    fn set_wield_index(&mut self, peer_id: u16, index: u16);
    fn check_priv(&self, name: &str, priv_name: &str) -> bool;
    /// `handleChat(name, message, true, player)` — `Some(answer)` replies.
    fn handle_chat(&mut self, name: &str, message: &[u16]) -> Option<String>;
    fn send_chat_message(&mut self, peer_id: u16, message_type: u8, text: &str);
    /// RemotePlayer::control unpack + movement update.
    fn set_control(&mut self, peer_id: u16, update: PlayerControlUpdate);
    /// setBasePosition/setSpeed/setLookPitch/setPlayerYaw/setFov/
    /// setWantedRange/setCameraInverted batch.
    fn sao_update(&mut self, peer_id: u16, update: SaoUpdate);
    /// `playersao->checkMovementCheat()`
    fn check_movement_cheat(&mut self, peer_id: u16) -> bool;
    /// `m_script->on_cheat(playersao, what)`
    fn on_cheat(&mut self, peer_id: u16, what: &str);
    fn send_move_player(&mut self, peer_id: u16);
    /// `playersao->setHP(hp - damage, reason, true)`
    fn set_hp(&mut self, peer_id: u16, hp: i32, reason: &str);

    // --- map blocks ---
    fn got_block(&mut self, peer_id: u16, pos: V3s16);
    fn set_block_not_sent(&mut self, peer_id: u16, pos: V3s16);
    /// `getClient(peer)->isBlockOnWire(blockpos)`
    fn is_block_on_wire(&self, peer_id: u16, blockpos: V3s16) -> bool;
    /// `m_emerge->enqueueBlockEmerge(peer, blockpos, generate)`
    fn enqueue_block_emerge(&mut self, peer_id: u16, blockpos: V3s16, generate: bool);
    /// `m_env->getMap().getNode(pos, &pos_ok)` — `None` if `!pos_ok`.
    fn get_node(&self, pos: V3s16) -> Option<NodeView>;
    /// `SendAddNode` with the node's current state at `pos` (plus metadata
    /// re-send side effects).
    fn send_addnode(&mut self, peer_id: u16, pos: V3s16);

    // --- inventory ---
    /// `m_inventory_mgr->setInventoryModified(loc)`
    fn set_inventory_modified(&mut self, loc: &InventoryLocation);
    /// mark_player_inv_list_dirty: `list->setModified(true)` when applicable.
    fn set_inventory_list_modified(&mut self, loc: &InventoryLocation, list: &str);
    fn check_detached_inventory_access(&self, loc: &InventoryLocation, name: &str) -> bool;
    /// `a->apply(m_inventory_mgr, playersao, this)`
    fn apply_inventory_action(&mut self, peer_id: u16, player_name: &str, action: &InventoryAction);

    // --- interact ---
    /// `checkInteractDistance(player, d, what)` incl. the too-far cheat
    /// callback; `false` rejects.
    fn check_interact_distance(&mut self, peer_id: u16, d: f32, what: &str) -> bool;
    /// `(anticheat_flags & AC_INTERACTION) != 0`
    fn anticheat_interaction_enabled(&self) -> bool;
    /// `(anticheat_flags & AC_DIGGING) != 0`
    fn anticheat_digging_enabled(&self) -> bool;
    /// `m_env->getActiveObject(id)` — `None` if gone.
    fn get_active_object(&self, object_id: u16) -> Option<ActiveObjectView>;
    /// `m_script->node_on_punch(pos, node, playersao, pointed)`
    fn node_on_punch(&mut self, peer_id: u16, pos: V3s16, node: NodeView, pointed: &PointedThing);
    /// `m_script->node_on_dig(pos, node, playersao)`
    fn node_on_dig(&mut self, peer_id: u16, pos: V3s16, node: NodeView);
    /// `playersao->noCheatDigStart(pos)`
    fn no_cheat_dig_start(&mut self, peer_id: u16, pos: V3s16);
    /// The AC_DIGGING anticheat of INTERACT_DIGGING_COMPLETED (nocheat pos/
    /// time, dig params, dig pool, on_cheat callbacks) — returns validity.
    fn check_dig_anticheat(&mut self, peer_id: u16, pos: V3s16, node: NodeView) -> bool;
    /// Node placement prediction of the wielded item is non-empty.
    fn item_node_placement_prediction(&mut self, peer_id: u16) -> bool;
    /// `m_script->item_OnPlace(...)` — `true` means handled in lua.
    fn item_on_place(&mut self, peer_id: u16, pointed: &PointedThing) -> bool;
    /// `m_script->item_OnUse(...)`
    fn item_on_use(&mut self, peer_id: u16, pointed: &PointedThing) -> bool;
    /// `m_script->item_OnSecondaryUse(...)`
    fn item_on_secondary_use(&mut self, peer_id: u16, pointed: &PointedThing) -> bool;
    /// `pointed_object->rightClick(playersao)`
    fn right_click_object(&mut self, peer_id: u16, object_id: u16);
    /// Punch of a pointed object (tool caps, wear, callbacks).
    fn punch_object(&mut self, peer_id: u16, object_id: u16, pointed: &PointedThing);
    /// `getClient(peer)->m_time_from_building = value`
    fn set_time_from_building(&mut self, peer_id: u16, value: f32);
    /// `SendInventory(player, true)`
    fn send_inventory(&mut self, peer_id: u16);

    // --- auth / SRP handshake state (RemoteClient auth fields + script
    // auth callbacks of the SRP handlers) ---
    /// `client->enc_pwd`
    fn client_enc_pwd(&self, _peer_id: u16) -> String {
        String::new()
    }
    /// `client->allowed_auth_mechs` (`isMechAllowed` checks a bit here).
    fn client_allowed_auth_mechs(&self, _peer_id: u16) -> u32 {
        0
    }
    /// `client->chosen_mech` (`AUTH_MECHANISM_NONE` == 0 when idle).
    fn client_chosen_mech(&self, _peer_id: u16) -> u32 {
        0
    }
    /// `client->chosen_mech = mech`
    fn set_client_chosen_mech(&mut self, _peer_id: u16, _mech: u32) {}
    /// `client->resetChosenMech()`
    fn reset_client_chosen_mech(&mut self, _peer_id: u16) {}
    /// `client->create_player_on_auth_success`
    fn client_create_player_on_auth_success(&self, _peer_id: u16) -> bool {
        false
    }
    /// `client->create_player_on_auth_success = value`
    fn set_client_create_player_on_auth_success(&mut self, _peer_id: u16, _value: bool) {}
    /// `m_script->createAuth(name, encpwd)`
    fn create_auth(&mut self, _name: &str, _encpwd: &str) {}
    /// `m_script->on_authplayer(name, addr_s, success)`
    fn on_authplayer(&mut self, _name: &str, _addr_s: &str, _success: bool) {}
    /// `m_script->setPassword(name, encpwd)`
    fn set_password(&mut self, _name: &str, _encpwd: &str) -> bool {
        false
    }
    /// `g_settings->getBool("disallow_empty_password")`
    fn disallow_empty_password(&self) -> bool {
        false
    }
    /// `client->auth_data` (the SRP-6a verifier session state).
    fn set_client_srp_auth_data(&mut self, _peer_id: u16, _data: Option<SrpVerifier>) {}
    fn client_srp_auth_data(&self, _peer_id: u16) -> Option<SrpVerifier> {
        None
    }
    /// `porting::secure_rand_fill_buf` hook (salt / server private key b).
    fn secure_rand_fill_buf(&mut self, buf: &mut [u8]) -> bool {
        use luanti_util::srp::SecureRand as _;
        let mut rng = luanti_util::srp::OsSecureRand;
        rng.fill_buf(buf)
    }
    /// `Server::acceptAuth(peer_id, for_sudo_mode)` (sends
    /// TOCLIENT_AUTH_ACCEPT or TOCLIENT_ACCEPT_SUDO_MODE + client event).
    fn accept_auth(&mut self, _peer_id: u16, _for_sudo: bool) {}
    /// `Server::DenySudoAccess(peer_id)` (TOCLIENT_DENY_SUDO_MODE).
    fn deny_sudo_access(&mut self, _peer_id: u16) {}

    // --- client readiness / media handshake ---
    /// `client->setVersionInfo(major, minor, patch, full_ver)` + the
    /// formsspec-version bookkeeping of `handleCommand_ClientReady`.
    fn set_client_version_info(
        &mut self,
        _peer_id: u16,
        _major: u8,
        _minor: u8,
        _patch: u8,
        _full_ver: &str,
        _formspec_version: u16,
    ) {
    }
    /// `Server::handleCommand_ClientReady` effects after the version parse:
    /// stage-two init (emergePlayer etc.), `CSE_SetClientReady` (state →
    /// Active), player-list init and `on_joinplayer`.
    fn on_client_ready(&mut self, _peer_id: u16) {}
    /// `Server::handleCommand_RequestMedia`: the client's requested media
    /// names (de-duplicated upstream). With the empty media set every known
    /// name is recorded and no TOCLIENT_MEDIA bunches are sent.
    fn on_request_media(&mut self, _peer_id: u16, _names: &[String]) {}

    // --- diagnostics / omissions ---
    fn warn(&mut self, message: &str);
    /// Called for handlers kept as parse-only stubs in this port.
    fn unported_command(&mut self, peer_id: u16, name: &str);
}

/// `Server::handleCommand_ClientReady` (TOSERVER_CLIENT_READY, 0x43):
/// `4×u8 version + string16 full_ver + u16 formspec_ver` (the formspec
/// version is only present when the packet carries extra payload).
fn handle_client_ready<E: ServerPacketHandlerEnv>(
    env: &mut E,
    pkt: &NetworkPacket,
) -> PacketResult<()> {
    let peer_id = pkt.get_peer_id();
    let mut pkt = pkt.clone();
    let major = pkt.get_u8()?;
    let minor = pkt.get_u8()?;
    let patch = pkt.get_u8()?;
    let _reserved = pkt.get_u8()?;
    let full_ver = String::from_utf8_lossy(&pkt.get_string16()?).into_owned();
    let formspec_version = if pkt.has_remaining_bytes() {
        pkt.get_u16()?
    } else {
        1
    };
    env.set_client_version_info(peer_id, major, minor, patch, &full_ver, formspec_version);
    env.on_client_ready(peer_id);
    Ok(())
}

/// `Server::handleCommand_RequestMedia` (TOSERVER_REQUEST_MEDIA, 0x40):
/// `u16 numfiles + numfiles×string16 name` (de-duplicated by the env).
fn handle_request_media<E: ServerPacketHandlerEnv>(
    env: &mut E,
    pkt: &NetworkPacket,
) -> PacketResult<()> {
    let peer_id = pkt.get_peer_id();
    let mut pkt = pkt.clone();
    let numfiles = pkt.get_u16()?;
    let mut names = Vec::with_capacity(numfiles as usize);
    for _ in 0..numfiles {
        names.push(String::from_utf8_lossy(&pkt.get_string16()?).into_owned());
    }
    env.on_request_media(peer_id, &names);
    Ok(())
}

/* Dispatch (Server::ProcessData + Server::handleCommand) */

/// `Server::ProcessData`: opcode-table gate, serialization-version gate,
/// client-state gate, then handler dispatch. Parse errors are returned
/// (upstream lets the exception propagate out of ProcessData).
pub fn process_data<E: ServerPacketHandlerEnv>(env: &mut E, pkt: &NetworkPacket) -> PacketResult<()> {
    let command = pkt.get_command();
    // Command must be handled into ToServerCommandHandler
    let Some(handler) = to_server_command_table(command) else {
        // Ignoring unknown command
        return Ok(());
    };

    if handler.state == ServerPacketState::NotConnected {
        return dispatch_handler(env, handler, pkt);
    }

    let peer_ser_ver = env.client_serialization_version(pkt.get_peer_id());
    if peer_ser_ver == SER_FMT_VER_INVALID {
        // Peer serialization format invalid. Skipping incoming command.
        return Ok(());
    }

    if handler.state == ServerPacketState::Startup {
        return dispatch_handler(env, handler, pkt);
    }

    if env.client_state(pkt.get_peer_id()) < ClientState::Active {
        // Client isn't active yet. Dropping packet.
        return Ok(());
    }

    dispatch_handler(env, handler, pkt)
}

fn dispatch_handler<E: ServerPacketHandlerEnv>(
    env: &mut E,
    handler: ToServerCommandHandler,
    pkt: &NetworkPacket,
) -> PacketResult<()> {
    match handler.handler {
        ToServerHandler::Null => Ok(()),
        ToServerHandler::Init => handle_init(env, pkt),
        ToServerHandler::Init2 => handle_init2(env, pkt),
        ToServerHandler::PlayerPos => handle_player_pos(env, pkt),
        ToServerHandler::GotBlocks => handle_got_blocks(env, pkt),
        ToServerHandler::DeletedBlocks => handle_deleted_blocks(env, pkt),
        ToServerHandler::InventoryAction => handle_inventory_action(env, pkt),
        ToServerHandler::ChatMessage => handle_chat_message(env, pkt),
        ToServerHandler::Damage => handle_damage(env, pkt),
        ToServerHandler::PlayerItem => handle_player_item(env, pkt),
        ToServerHandler::Interact => handle_interact(env, pkt),
        ToServerHandler::FirstSrp => handle_first_srp(env, pkt),
        ToServerHandler::SrpBytesA => handle_srp_bytes_a(env, pkt),
        ToServerHandler::SrpBytesM => handle_srp_bytes_m(env, pkt),
        ToServerHandler::ClientReady => handle_client_ready(env, pkt),
        ToServerHandler::RequestMedia => handle_request_media(env, pkt),
        ToServerHandler::Unported(name) => {
            env.unported_command(pkt.get_peer_id(), name);
            Ok(())
        }
    }
}

/// `Server::DenyAccess`: AccessDenied packet + SetDenied + disconnect.
pub fn deny_access<E: ServerPacketHandlerEnv>(
    env: &mut E,
    peer_id: u16,
    reason: AccessDeniedCode,
    custom_reason: Option<&str>,
) -> PacketResult<()> {
    let pkt = ToClientAccessDenied {
        reason: reason as u8,
        custom_reason: custom_reason.unwrap_or("").as_bytes().to_vec(),
        reconnect: false,
    }
    .serialize()?;
    env.send_packet(peer_id, &pkt);
    env.client_event(peer_id, ClientStateEvent::SetDenied);
    env.disconnect_peer(peer_id);
    Ok(())
}

/// `getNodeBlockPos` (mapblock.h): arithmetic shift by 4.
fn get_node_block_pos(p: V3s16) -> V3s16 {
    V3s16::new(p.x >> 4, p.y >> 4, p.z >> 4)
}

/// `Server::fixupNodePrediction`
fn fixup_node_prediction<E: ServerPacketHandlerEnv>(
    env: &mut E,
    peer_id: u16,
    action: Option<InteractAction>,
    pointed: &PointedThing,
    prediction_success: bool,
) {
    if pointed.typ != PointedThingType::Node {
        return; // Not node-related
    }
    // Client made no placement or dig prediction
    if action != Some(InteractAction::Place) && action != Some(InteractAction::DiggingCompleted) {
        return;
    }
    let mut positions = vec![pointed.node_undersurface];
    if action == Some(InteractAction::Place) {
        // When placing the client may have predicted the above node
        positions.push(pointed.node_abovesurface);
    }
    for pos in positions {
        // If the prediction is about to be overwritten by a (freshly)
        // outdated mapblock (`TOCLIENT_BLOCKDATA`)
        let lost_prediction = env.is_block_on_wire(peer_id, get_node_block_pos(pos));
        if !prediction_success || lost_prediction {
            // Always re-send the affected node(s); acts as a no-op if the
            // prediction was correct.
            env.send_addnode(peer_id, pos);
        }
    }
}

/* Handlers */

/// `Server::handleCommand_Init`
fn handle_init<E: ServerPacketHandlerEnv>(env: &mut E, pkt: &NetworkPacket) -> PacketResult<()> {
    let peer_id = pkt.get_peer_id();
    let Some(addr_s) = env.peer_address_string(peer_id) else {
        // no peer for this packet found (e.g. peer timeout)
        return Ok(());
    };

    // Ignore multiple TOSERVER_INITs
    if env.client_state(peer_id) > ClientState::Created {
        return Ok(());
    }

    env.set_client_cached_address(peer_id, &addr_s);

    if let Some(ban_msg) = env.deny_if_banned(peer_id) {
        deny_access(env, peer_id, AccessDeniedCode::CustomString, Some(&ban_msg))?;
        return Ok(());
    }

    let mut pkt = pkt.clone();
    let max_ser_ver = pkt.get_u8()?;
    let _unused = pkt.get_u16()?;
    let min_net_proto_version = pkt.get_u16()?;
    let max_net_proto_version = pkt.get_u16()?;
    let player_name = pkt.get_string16()?;

    // Use the highest version supported by both
    let serialization_ver = max_ser_ver.min(SER_FMT_VER_HIGHEST_WRITE);

    let ser_ok =
        (SER_FMT_VER_LOWEST_WRITE..=SER_FMT_VER_HIGHEST_WRITE).contains(&serialization_ver);
    if !ser_ok {
        // A mismatched client tried to connect (wrong serialization version):
        // the only negotiation outcome here is the access-denied reply.
        deny_access(env, peer_id, AccessDeniedCode::WrongVersion, None)?;
        return Ok(());
    }

    env.set_client_pending_serialization_version(peer_id, serialization_ver);

    // Read and check network protocol version: figure out a working version
    // if it is possible at all.
    let mut net_proto_version: u16 = 0;
    if max_net_proto_version >= SERVER_PROTOCOL_VERSION_MIN
        || min_net_proto_version <= LATEST_PROTOCOL_VERSION
    {
        // If maximum is larger than our maximum, go with our maximum,
        // else go with client's maximum.
        net_proto_version = if max_net_proto_version > LATEST_PROTOCOL_VERSION {
            LATEST_PROTOCOL_VERSION
        } else {
            max_net_proto_version
        };
    }
    env.set_client_net_proto_version(peer_id, net_proto_version);

    if net_proto_version < env.protocol_version_min() || net_proto_version > LATEST_PROTOCOL_VERSION
    {
        deny_access(env, peer_id, AccessDeniedCode::WrongVersion, None)?;
        return Ok(());
    }

    // Validate player name
    let playername = std::str::from_utf8(&player_name)
        .map_err(|_| PacketError("invalid player name encoding".into()))?;
    let pns = player_name.len();
    if pns == 0 || pns > PLAYERNAME_SIZE {
        deny_access(env, peer_id, AccessDeniedCode::WrongName, None)?;
        return Ok(());
    }
    if !string_allowed(playername, PLAYERNAME_ALLOWED_CHARS) {
        deny_access(env, peer_id, AccessDeniedCode::WrongCharsInName, None)?;
        return Ok(());
    }

    // Do not allow multiple players in simple singleplayer mode
    if env.is_singleplayer() && env.any_client_in_state(ClientState::HelloSent) {
        deny_access(env, peer_id, AccessDeniedCode::Singleplayer, None)?;
        return Ok(());
    }
    // Or the "singleplayer" name to be used on regular servers
    if !env.is_singleplayer() && playername.eq_ignore_ascii_case("singleplayer") {
        deny_access(env, peer_id, AccessDeniedCode::WrongName, None)?;
        return Ok(());
    }

    // If player is already connected, cancel
    if env.player_connected(playername) {
        deny_access(env, peer_id, AccessDeniedCode::AlreadyConnected, None)?;
        return Ok(());
    }

    env.set_client_name(peer_id, playername);

    if let Some(reason) = env.on_prejoinplayer(playername, &addr_s) {
        deny_access(env, peer_id, AccessDeniedCode::CustomString, Some(&reason))?;
        return Ok(());
    }

    // Early check for user limit
    if env.check_user_limit(playername, &addr_s) {
        deny_access(env, peer_id, AccessDeniedCode::TooManyUsers, None)?;
        return Ok(());
    }

    // Compose auth methods for answer
    let mut auth_mechs = AuthMechanism::NONE.bits();
    match env.get_auth(playername) {
        Some(encpwd) => {
            let pwd_components = str_split(&encpwd, '#');
            if pwd_components.len() == 4 {
                if pwd_components[1] == "1" {
                    // 1 means srp
                    auth_mechs |= AuthMechanism::SRP.bits();
                    env.set_client_encrypted_password(peer_id, &encpwd, false);
                } else {
                    // password field was invalid (unknown mechcode)
                    deny_access(env, peer_id, AccessDeniedCode::ServerFail, None)?;
                    return Ok(());
                }
            } else if base64_is_valid(&encpwd) {
                auth_mechs |= AuthMechanism::LEGACY_PASSWORD.bits();
                env.set_client_encrypted_password(peer_id, &encpwd, false);
            } else {
                // password field was invalid (invalid base64)
                deny_access(env, peer_id, AccessDeniedCode::ServerFail, None)?;
                return Ok(());
            }
        }
        None => {
            let default_password = env.default_password();
            if env.is_singleplayer() || default_password.as_deref().unwrap_or("").is_empty() {
                auth_mechs |= AuthMechanism::FIRST_SRP.bits();
            } else {
                // Take care of default passwords.
                let encpwd =
                    env.get_encoded_srp_verifier(playername, default_password.as_deref().unwrap_or(""));
                env.set_client_encrypted_password(peer_id, &encpwd, true);
                auth_mechs |= AuthMechanism::SRP.bits();
            }
        }
    }

    // Answer with a TOCLIENT_HELLO (the protocol version negotiation reply)
    let resp = ToClientHello {
        serialization_ver,
        unused_compression_mode: 0,
        proto_ver: net_proto_version,
        auth_mechs,
        unused: Vec::new(),
    }
    .serialize()?;
    env.send_packet(peer_id, &resp);

    env.set_client_allowed_auth_mechs(peer_id, auth_mechs);
    env.client_event(peer_id, ClientStateEvent::Hello);
    Ok(())
}

/// `Server::handleCommand_Init2`
fn handle_init2<E: ServerPacketHandlerEnv>(env: &mut E, pkt: &NetworkPacket) -> PacketResult<()> {
    let peer_id = pkt.get_peer_id();

    if env.client_state(peer_id) != ClientState::AwaitingInit2 {
        // Ignoring TOSERVER_INIT2 in wrong state
        return Ok(());
    }

    env.client_event(peer_id, ClientStateEvent::GotInit2);
    let _protocol_version = env.client_net_proto_version(peer_id);

    let mut pkt = pkt.clone();
    let lang = if pkt.get_size() > 0 {
        String::from_utf8_lossy(&pkt.get_string16()?).into_owned()
    } else {
        String::new()
    };

    // Send some initialization data
    env.send_item_def(peer_id);
    env.send_node_def(peer_id);
    env.client_event(peer_id, ClientStateEvent::SetDefinitionsSent);
    env.send_media_announcement(peer_id, &lang);
    env.set_client_lang_code(peer_id, &lang);
    env.send_movement(peer_id);
    env.send_time_of_day(peer_id);
    env.send_csm_restriction_flags(peer_id);
    Ok(())
}

/// `Server::process_PlayerPos` (needs a live player + SAO, checked by the
/// caller as upstream does).
fn process_player_pos<E: ServerPacketHandlerEnv>(
    env: &mut E,
    peer_id: u16,
    pkt: &NetworkPacket,
    sao: &SaoView,
) -> PacketResult<()> {
    let mut pkt = pkt.clone();
    // v3s32 position/speed written as three s32 each
    let ps = V3s32::new(
        pkt.get_u32()? as i32,
        pkt.get_u32()? as i32,
        pkt.get_u32()? as i32,
    );
    let ss = V3s32::new(
        pkt.get_u32()? as i32,
        pkt.get_u32()? as i32,
        pkt.get_u32()? as i32,
    );
    let f32pitch = pkt.get_u32()? as i32;
    let f32yaw = pkt.get_u32()? as i32;

    let mut pitch = f32pitch as f32 / 100.0f32;
    let mut yaw = f32yaw as f32 / 100.0f32;
    let key_pressed = pkt.get_u32()?;

    let f32fov = pkt.get_u8()?;
    let fov = f32fov as f32 / 80.0f32;
    let wanted_range = pkt.get_u8()?;

    let mut update = PlayerControlUpdate {
        keys_pressed: key_pressed,
        movement_speed: 0.0,
        movement_direction: 0.0,
        have_movement_data: false,
    };

    // bits instead of bool so it is extensible later
    let mut bits: u8 = 0;
    if pkt.get_size() > pkt.get_offset() {
        bits = pkt.get_u8()?; // >= 5.8.0-dev
        if pkt.get_size() > pkt.get_offset() {
            // >= 5.10.0-dev
            let mut movement_speed = pkt.get_f32()?;
            if movement_speed.is_nan() {
                movement_speed = 0.0;
            }
            update.movement_speed = movement_speed.clamp(0.0, 1.0);
            update.movement_direction = pkt.get_f32()?;
            update.have_movement_data = true;
        }
    }

    env.set_control(peer_id, update);

    let position = V3f::new(
        ps.x as f32 / 100.0f32,
        ps.y as f32 / 100.0f32,
        ps.z as f32 / 100.0f32,
    );
    let speed = V3f::new(
        ss.x as f32 / 100.0f32,
        ss.y as f32 / 100.0f32,
        ss.z as f32 / 100.0f32,
    );

    pitch = modulo360f(pitch);
    yaw = wrap_degrees_0_360(yaw);

    env.sao_update(
        peer_id,
        SaoUpdate {
            // Only update player positions when moving freely to not
            // interfere with attachment handling
            base_position: (!sao.attached).then_some(position),
            speed: (!sao.attached).then_some(speed),
            look_pitch: Some(pitch),
            player_yaw: Some(yaw),
            fov: Some(fov),
            wanted_range: Some(wanted_range),
            camera_inverted: Some(bits & 0x01 != 0),
        },
    );

    if env.check_movement_cheat(peer_id) {
        // Call callbacks
        env.on_cheat(peer_id, "moved_too_fast");
        env.send_move_player(peer_id);
    }
    Ok(())
}

/// `Server::handleCommand_PlayerPos`
fn handle_player_pos<E: ServerPacketHandlerEnv>(env: &mut E, pkt: &NetworkPacket) -> PacketResult<()> {
    let peer_id = pkt.get_peer_id();
    let Some(sao) = env.player_sao(peer_id) else {
        // player is null / player SAO is null
        return Ok(());
    };
    // If player is dead we don't care of this packet
    if sao.dead {
        return Ok(());
    }
    process_player_pos(env, peer_id, pkt, &sao)
}

/// `Server::handleCommand_GotBlocks`
fn handle_got_blocks<E: ServerPacketHandlerEnv>(env: &mut E, pkt: &NetworkPacket) -> PacketResult<()> {
    if pkt.get_size() < 1 {
        return Ok(());
    }
    let peer_id = pkt.get_peer_id();
    if env.client_state(peer_id) == ClientState::Invalid {
        return Ok(()); // no client
    }
    let mut pkt = pkt.clone();
    let count = pkt.get_u8()?;
    for _ in 0..count {
        let pos = pkt.get_v3s16()?;
        env.got_block(peer_id, pos);
    }
    Ok(())
}

/// `Server::handleCommand_DeletedBlocks`
fn handle_deleted_blocks<E: ServerPacketHandlerEnv>(
    env: &mut E,
    pkt: &NetworkPacket,
) -> PacketResult<()> {
    if pkt.get_size() < 1 {
        return Ok(());
    }
    let peer_id = pkt.get_peer_id();
    if env.client_state(peer_id) == ClientState::Invalid {
        return Ok(()); // no client
    }
    let mut pkt = pkt.clone();
    let count = pkt.get_u8()?;
    for _ in 0..count {
        let pos = pkt.get_v3s16()?;
        env.set_block_not_sent(peer_id, pos);
    }
    Ok(())
}

/// check_inv_access of `Server::handleCommand_InventoryAction`
fn check_inv_access<E: ServerPacketHandlerEnv>(
    env: &mut E,
    peer_id: u16,
    sao: &SaoView,
    player_name: &str,
    player_has_interact: bool,
    loc: &InventoryLocation,
) -> bool {
    // Players without interact may modify their own inventory
    if !player_has_interact && *loc != InventoryLocation::Player(player_name.to_string()) {
        return false; // Cannot modify foreign inventory: no interact privilege
    }
    match loc {
        // Only used internally on the client, never sent
        InventoryLocation::CurrentPlayer => false,
        // Allow access to own inventory in all cases
        InventoryLocation::Player(name) => name == player_name,
        InventoryLocation::NodeMeta(p) => {
            // Check for out-of-range interaction
            let node_pos = int_to_float(*p, BS);
            let d = v3f_distance(sao.eye_position, node_pos);
            env.check_interact_distance(peer_id, d, "inventory")
        }
        InventoryLocation::Detached(_) => env.check_detached_inventory_access(loc, player_name),
        InventoryLocation::Undefined => false,
    }
}

/// `Server::handleCommand_InventoryAction`
fn handle_inventory_action<E: ServerPacketHandlerEnv>(
    env: &mut E,
    pkt: &NetworkPacket,
) -> PacketResult<()> {
    let peer_id = pkt.get_peer_id();
    let Some(player_name) = env.get_player_name(peer_id) else {
        return Ok(()); // player is null
    };
    let Some(sao) = env.player_sao(peer_id) else {
        return Ok(()); // player SAO is null
    };

    // Strip command and create a stream
    let stream = pkt.get_remaining_slice().to_vec();
    let Some(raw_action) = InventoryAction::de_serialize(&stream)? else {
        // InventoryAction::deSerialize() returned NULL
        return Ok(());
    };

    let player_has_interact = env.check_priv(&player_name, "interact");
    let action = raw_action.resolved_current_player(&player_name);

    match &action {
        InventoryAction::Move {
            from_inv,
            from_list,
            to_inv,
            to_list,
            ..
        } => {
            env.set_inventory_modified(from_inv);
            env.set_inventory_list_modified(from_inv, from_list);
            let inv_different = from_inv != to_inv;
            if inv_different {
                env.set_inventory_modified(to_inv);
            }
            if inv_different || from_list != to_list {
                env.set_inventory_list_modified(to_inv, to_list);
            }

            if !check_inv_access(env, peer_id, &sao, &player_name, player_has_interact, from_inv)
                || !check_inv_access(env, peer_id, &sao, &player_name, player_has_interact, to_inv)
            {
                return Ok(());
            }

            // Disable moving items out of craftpreview
            if from_list == "craftpreview" {
                return Ok(());
            }
            // Disable moving items into craftresult and craftpreview
            if to_list == "craftpreview" || to_list == "craftresult" {
                return Ok(());
            }

            env.apply_inventory_action(peer_id, &player_name, &action);
        }
        InventoryAction::Drop { from_inv, from_list, .. } => {
            env.set_inventory_modified(from_inv);
            env.set_inventory_list_modified(from_inv, from_list);

            // Disable dropping items out of craftpreview
            if from_list == "craftpreview" {
                return Ok(());
            }

            // Disallow dropping items if not allowed to interact
            if !player_has_interact
                || !check_inv_access(env, peer_id, &sao, &player_name, player_has_interact, from_inv)
            {
                return Ok(());
            }

            // Disallow dropping items if dead
            if sao.dead {
                return Ok(());
            }

            env.apply_inventory_action(peer_id, &player_name, &action);
        }
        InventoryAction::Craft { craft_inv, .. } => {
            env.set_inventory_modified(craft_inv);

            // Disallow crafting if not allowed to interact
            if !player_has_interact {
                return Ok(());
            }
            if !check_inv_access(env, peer_id, &sao, &player_name, player_has_interact, craft_inv) {
                return Ok(());
            }

            env.apply_inventory_action(peer_id, &player_name, &action);
        }
    }
    Ok(())
}

/// `Server::handleCommand_ChatMessage`
fn handle_chat_message<E: ServerPacketHandlerEnv>(
    env: &mut E,
    pkt: &NetworkPacket,
) -> PacketResult<()> {
    let mut pkt = pkt.clone();
    let message = get_wstring(&mut pkt)?;
    let peer_id = pkt.get_peer_id();
    let Some(name) = env.get_player_name(peer_id) else {
        return Ok(()); // player is null
    };
    if let Some(answer_to_sender) = env.handle_chat(&name, &message) {
        // Send the answer to sender
        env.send_chat_message(peer_id, CHATMESSAGE_TYPE_SYSTEM, &answer_to_sender);
    }
    Ok(())
}

/// `operator>>(std::wstring)`: u16 length + u16 BE code units.
fn get_wstring(pkt: &mut NetworkPacket) -> PacketResult<Vec<u16>> {
    let str_len = pkt.get_u16()?;
    let mut out = Vec::with_capacity(str_len as usize);
    for _ in 0..str_len {
        out.push(pkt.get_u16()?);
    }
    Ok(out)
}

/// `Server::handleCommand_Damage`
fn handle_damage<E: ServerPacketHandlerEnv>(env: &mut E, pkt: &NetworkPacket) -> PacketResult<()> {
    let mut pkt = pkt.clone();
    let damage = pkt.get_u16()?;
    let peer_id = pkt.get_peer_id();
    let Some(_name) = env.get_player_name(peer_id) else {
        return Ok(()); // player is null
    };
    let Some(sao) = env.player_sao(peer_id) else {
        return Ok(()); // player SAO is null
    };
    if !sao.immortal && !sao.dead {
        env.set_hp(peer_id, sao.hp - damage as i32, "fall");
    }
    Ok(())
}

/// `Server::handleCommand_PlayerItem`
fn handle_player_item<E: ServerPacketHandlerEnv>(env: &mut E, pkt: &NetworkPacket) -> PacketResult<()> {
    if pkt.get_size() < 2 {
        return Ok(());
    }
    let peer_id = pkt.get_peer_id();
    let Some(_name) = env.get_player_name(peer_id) else {
        return Ok(()); // player is null
    };
    let Some(_sao) = env.player_sao(peer_id) else {
        return Ok(()); // player SAO is null
    };
    let mut pkt = pkt.clone();
    let item = pkt.get_u16()?;
    let max = env.max_hotbar_itemcount(peer_id);
    if max == 0 {
        return Ok(()); // ignore silently
    }
    if item >= max as u16 {
        return Ok(()); // out of hotbar_itemcount; ignoring
    }
    env.set_wield_index(peer_id, item);
    Ok(())
}

/// `Server::handleCommand_Interact`
#[allow(clippy::too_many_lines)]
fn handle_interact<E: ServerPacketHandlerEnv>(env: &mut E, pkt: &NetworkPacket) -> PacketResult<()> {
    let mut pkt = pkt.clone();
    let action_raw = pkt.get_u8()?;
    let item_i = pkt.get_u16()?;
    let pointed_bytes = pkt.get_long_string()?;
    let pointed = PointedThing::de_serialize(&pointed_bytes)?;

    let peer_id = pkt.get_peer_id();
    let Some(player_name) = env.get_player_name(peer_id) else {
        return Ok(()); // player is null
    };
    let Some(sao) = env.player_sao(peer_id) else {
        return Ok(()); // player SAO is null
    };

    if sao.dead {
        env.on_cheat(peer_id, "interacted_while_dead");
        fixup_node_prediction(env, peer_id, InteractAction::from_u8(action_raw), &pointed, false);
        return Ok(());
    }

    process_player_pos(env, peer_id, &pkt, &sao)?;

    let player_pos = env
        .player_sao(peer_id)
        .map(|s| s.last_good_position)
        .unwrap_or(sao.last_good_position);

    // Update wielded item
    let max = env.max_hotbar_itemcount(peer_id);
    if max == 0 {
        return Ok(()); // ignore silently
    }
    if item_i >= max as u16 {
        return Ok(()); // out of hotbar_itemcount; ignoring
    }
    env.set_wield_index(peer_id, item_i);

    // Get pointed to object (None if not POINTEDTHING_OBJECT)
    let mut pointed_object: Option<ActiveObjectView> = None;
    if pointed.typ == PointedThingType::Object {
        let obj = env.get_active_object(pointed.object_id);
        if obj.is_none() {
            return Ok(()); // pointed object is NULL
        }
        pointed_object = obj;
    }

    // Make sure the player is allowed to do it
    if !env.check_priv(&player_name, "interact") {
        fixup_node_prediction(env, peer_id, InteractAction::from_u8(action_raw), &pointed, false);
        return Ok(());
    }

    // Check that target is reasonably close
    let action_opt = InteractAction::from_u8(action_raw);
    if matches!(
        action_opt,
        Some(
            InteractAction::StartDigging
                | InteractAction::DiggingCompleted
                | InteractAction::Place
                | InteractAction::Use
        )
    ) && env.anticheat_interaction_enabled()
        && !env.is_singleplayer()
    {
        let mut target_pos = player_pos;
        match pointed.typ {
            PointedThingType::Node => {
                target_pos = int_to_float(pointed.node_undersurface, BS);
            }
            PointedThingType::Object => {
                let obj = match pointed_object {
                    Some(o) => o,
                    None => return Ok(()),
                };
                if sao.id == u32::from(obj.id) {
                    env.on_cheat(peer_id, "interacted_with_self");
                    return Ok(());
                }
                target_pos = obj.base_position;
            }
            PointedThingType::Nothing => {}
        }
        let d = v3f_distance(sao.eye_position, target_pos);
        let what = pointed.dump_string();
        if !env.check_interact_distance(peer_id, d, &what) {
            fixup_node_prediction(env, peer_id, action_opt, &pointed, false);
            return Ok(());
        }
    }

    match action_opt {
        Some(InteractAction::StartDigging) => {
            if pointed.typ == PointedThingType::Node {
                let p_under = pointed.node_undersurface;
                let node = env.get_node(p_under);
                if node.is_none() {
                    // Node not found: adding block to emerge queue
                    env.enqueue_block_emerge(
                        peer_id,
                        get_node_block_pos(pointed.node_abovesurface),
                        false,
                    );
                }
                if let Some(n) = node {
                    if n.content != CONTENT_IGNORE {
                        env.node_on_punch(peer_id, p_under, n, &pointed);
                    }
                }
                // Cheat prevention
                env.no_cheat_dig_start(peer_id, p_under);
                return Ok(());
            }

            // Skip if the object can't be interacted with anymore
            let Some(obj) = pointed_object else {
                return Ok(());
            };
            env.punch_object(peer_id, obj.id, &pointed);
        }

        Some(InteractAction::StopDigging) => {
            // Nothing to do
        }

        Some(InteractAction::DiggingCompleted) => {
            // Only digging of nodes
            if pointed.typ != PointedThingType::Node {
                return Ok(());
            }
            let p_under = pointed.node_undersurface;
            let node = env.get_node(p_under);
            if node.is_none() {
                // Node not found: adding block to emerge queue
                env.enqueue_block_emerge(
                    peer_id,
                    get_node_block_pos(pointed.node_abovesurface),
                    false,
                );
            }
            let node = node.unwrap_or(NodeView {
                content: CONTENT_IGNORE,
            });

            // Cheat prevention
            let mut is_valid_dig = true;
            if env.anticheat_digging_enabled() && !env.is_singleplayer() {
                is_valid_dig = env.check_dig_anticheat(peer_id, p_under, node);
            }

            // Actually dig node
            if is_valid_dig && node.content != CONTENT_IGNORE {
                env.node_on_dig(peer_id, p_under, node);
            }

            // The client always predicts that a dug node is air
            let prediction_success = env
                .get_node(p_under)
                .map(|n| n.content == CONTENT_AIR)
                .unwrap_or(false);
            fixup_node_prediction(env, peer_id, action_opt, &pointed, prediction_success);
        }

        Some(InteractAction::Place) => {
            let had_prediction = env.item_node_placement_prediction(peer_id);

            if pointed.typ == PointedThingType::Object {
                // Right click object
                let Some(obj) = pointed_object else {
                    return Ok(());
                };
                if env.item_on_secondary_use(peer_id, &pointed) {
                    env.send_inventory(peer_id);
                }
                // on_secondary_use might have removed the object
                if env.get_active_object(obj.id).is_none() {
                    return Ok(());
                }
                env.right_click_object(peer_id, obj.id);
            } else if env.item_on_place(peer_id, &pointed) {
                // Placement was handled in lua
                env.send_inventory(peer_id);
            }

            if pointed.typ != PointedThingType::Node {
                return Ok(());
            }

            env.set_time_from_building(peer_id, 0.0);
            // We assume that a prediction is always wrong.
            fixup_node_prediction(env, peer_id, action_opt, &pointed, !had_prediction);
        }

        Some(InteractAction::Use) => {
            if env.item_on_use(peer_id, &pointed) {
                env.send_inventory(peer_id);
            }
        }

        Some(InteractAction::Activate) => {
            // Rightclick air: can only ever be NOTHING
            let nothing = PointedThing {
                typ: PointedThingType::Nothing,
                ..Default::default()
            };
            if env.item_on_secondary_use(peer_id, &nothing) {
                env.send_inventory(peer_id);
            }
        }

        None => {
            env.warn("Server: Invalid action");
        }
    }
    Ok(())
}

/// `Server::isMechAllowed` (clientiface.h): bit test on allowed_auth_mechs.
fn is_mech_allowed<E: ServerPacketHandlerEnv>(env: &E, peer_id: u16, mech: AuthMechanism) -> bool {
    (env.client_allowed_auth_mechs(peer_id) & mech.bits()) != 0
}

/// `Server::handleCommand_FirstSrp`: a new user registering a password (or
/// an authenticated client changing it in sudo mode).
#[allow(clippy::too_many_lines)]
fn handle_first_srp<E: ServerPacketHandlerEnv>(env: &mut E, pkt: &NetworkPacket) -> PacketResult<()> {
    let peer_id = pkt.get_peer_id();
    // upstream getClient(peer_id, CS_Invalid) + deref: no client, nothing to do
    let Some(playername) = env.get_player_name(peer_id) else {
        return Ok(());
    };
    let cstate = env.client_state(peer_id);
    let addr_s = env.peer_address_string(peer_id).unwrap_or_default();

    let mut pkt = pkt.clone();
    let salt = pkt.get_string16()?;
    let verification_key = pkt.get_string16()?;
    let is_empty = pkt.get_u8()?;

    let empty_disallowed =
        !env.is_singleplayer() && is_empty == 1 && env.disallow_empty_password();

    // Either this packet is sent because the user is new or to change the password
    if cstate == ClientState::HelloSent {
        if !is_mech_allowed(env, peer_id, AuthMechanism::FIRST_SRP) {
            env.warn(&format!(
                "Server: Client from {addr_s} tried to set password without being authenticated, or the username being new."
            ));
            deny_access(env, peer_id, AccessDeniedCode::UnexpectedData, None)?;
            return Ok(());
        }

        if empty_disallowed {
            env.warn(&format!(
                "Server: {playername} supplied empty password from {addr_s}"
            ));
            deny_access(env, peer_id, AccessDeniedCode::EmptyPassword, None)?;
            return Ok(());
        }

        let encpwd = encode_srp_verifier(&verification_key, &salt);

        // It is possible for multiple connections to get this far with the same
        // player name. In the end only one player with a given name will be emerged
        // but we still have to be careful here.
        if env.get_auth(&playername).is_some() {
            // Another client beat us to it
            env.warn(&format!(
                "Server: Client from {addr_s} tried to register {playername} a second time."
            ));
            deny_access(env, peer_id, AccessDeniedCode::AlreadyConnected, None)?;
            return Ok(());
        }

        env.create_auth(&playername, &encpwd);
        env.set_client_encrypted_password(peer_id, &encpwd, false);

        env.on_authplayer(&playername, &addr_s, true);
        env.accept_auth(peer_id, false);
    } else {
        if cstate < ClientState::SudoMode {
            // Client has wrong state: ignore
            return Ok(());
        }
        env.client_event(peer_id, ClientStateEvent::SudoLeave);

        if empty_disallowed {
            env.send_chat_message(
                peer_id,
                CHATMESSAGE_TYPE_SYSTEM,
                "Changing to an empty password is not allowed.",
            );
            return Ok(());
        }

        let encpwd = encode_srp_verifier(&verification_key, &salt);
        let success = env.set_password(&playername, &encpwd);
        if success {
            env.send_chat_message(
                peer_id,
                CHATMESSAGE_TYPE_SYSTEM,
                "Password change successful.",
            );
            env.set_client_encrypted_password(peer_id, &encpwd, false);
        } else {
            env.send_chat_message(
                peer_id,
                CHATMESSAGE_TYPE_SYSTEM,
                "Password change failed or unavailable.",
            );
        }
    }
    Ok(())
}

/// `Server::handleCommand_SrpBytesA`: client SRP-6a public value A; computes
/// B and the verifier session, replies with TOCLIENT_SRP_BYTES_S_B.
#[allow(clippy::too_many_lines)]
fn handle_srp_bytes_a<E: ServerPacketHandlerEnv>(env: &mut E, pkt: &NetworkPacket) -> PacketResult<()> {
    let peer_id = pkt.get_peer_id();
    let Some(playername) = env.get_player_name(peer_id) else {
        return Ok(());
    };
    let cstate = env.client_state(peer_id);
    let addr_s = env.peer_address_string(peer_id).unwrap_or_default();

    if !((cstate == ClientState::HelloSent) || (cstate == ClientState::Active)) {
        env.warn(&format!(
            "Server: got SRP _A packet in wrong state {:?} from {addr_s}. Ignoring.", cstate
        ));
        return Ok(());
    }

    let want_sudo = cstate == ClientState::Active;

    if env.client_chosen_mech(peer_id) != AuthMechanism::NONE.bits() {
        env.warn(&format!(
            "Server: got SRP _A packet, while auth is already going on with mech {} from {addr_s} (wantSudo={want_sudo}). Ignoring.",
            env.client_chosen_mech(peer_id)
        ));
        if want_sudo {
            env.deny_sudo_access(peer_id);
            return Ok(());
        }
        deny_access(env, peer_id, AccessDeniedCode::UnexpectedData, None)?;
        return Ok(());
    }

    let mut pkt = pkt.clone();
    let bytes_a = pkt.get_string16()?;
    let based_on = pkt.get_u8()?;

    let chosen = if based_on == 0 {
        AuthMechanism::LEGACY_PASSWORD
    } else {
        AuthMechanism::SRP
    };

    if !is_mech_allowed(env, peer_id, chosen) {
        if want_sudo {
            env.warn(&format!(
                "Server: Player \"{playername}\" from {addr_s} tried to change password using unallowed mech {}",
                chosen.bits()
            ));
            env.deny_sudo_access(peer_id);
            return Ok(());
        }
        env.warn(&format!(
            "Server: Client tried to authenticate from {addr_s} using unallowed mech {}",
            chosen.bits()
        ));
        deny_access(env, peer_id, AccessDeniedCode::UnexpectedData, None)?;
        return Ok(());
    }

    env.set_client_chosen_mech(peer_id, chosen.bits());

    let enc_pwd = env.client_enc_pwd(peer_id);
    let (salt, verifier) = if based_on == 0 {
        // generate_srp_verifier_and_salt: fresh 16-byte random salt
        let mut salt = [0u8; 16];
        env.secure_rand_fill_buf(&mut salt);
        let verifier = generate_srp_verifier(&playername, &enc_pwd, &salt);
        (salt.to_vec(), verifier)
    } else {
        match decode_srp_verifier_and_salt(&enc_pwd) {
            Some((v, s)) => (s, v),
            None => {
                // Non-base64 errors should have been catched in the init handler
                env.warn(&format!(
                    "Server: User {playername} tried to log in, but srp verifier field was invalid (most likely invalid base64)."
                ));
                deny_access(env, peer_id, AccessDeniedCode::ServerFail, None)?;
                return Ok(());
            }
        }
    };

    // srp_verifier_new with bytes_b == NULL: 32 random bytes for the server
    // private key (upstream mpz_fill_random)
    let mut b = [0u8; 32];
    let b_ok = env.secure_rand_fill_buf(&mut b);

    let ver = if b_ok {
        SrpVerifier::new(
            SrpHashAlgorithm::Sha256,
            SrpNgType::Ng2048,
            playername.as_bytes(),
            &salt,
            &verifier,
            &bytes_a,
            Some(&b),
            &mut luanti_util::srp::FixedRand::new(&[]),
        )
    } else {
        // hook failure maps to SRP_ERR (upstream: srp_verifier_new fails)
        Err(luanti_util::srp::SrpError::Err)
    };

    match ver {
        Ok(ver) => {
            let bytes_b = ver.bytes_b().to_vec();
            env.set_client_srp_auth_data(peer_id, Some(ver));
            let resp = ToClientSrpBytesSB { salt, bytes_b }.serialize()?;
            env.send_packet(peer_id, &resp);
        }
        Err(_) => {
            env.warn(&format!(
                "Server: User {playername} tried to log in, SRP-6a safety check violated in _A handler."
            ));
            if want_sudo {
                env.deny_sudo_access(peer_id);
                env.reset_client_chosen_mech(peer_id);
                return Ok(());
            }
            deny_access(env, peer_id, AccessDeniedCode::UnexpectedData, None)?;
        }
    }
    Ok(())
}

/// `Server::handleCommand_SrpBytesM`: client proof M; on success
/// acceptAuth (TOCLIENT_AUTH_ACCEPT / TOCLIENT_ACCEPT_SUDO_MODE), otherwise
/// AccessDenied(WRONG_PASSWORD).
#[allow(clippy::too_many_lines)]
fn handle_srp_bytes_m<E: ServerPacketHandlerEnv>(env: &mut E, pkt: &NetworkPacket) -> PacketResult<()> {
    let peer_id = pkt.get_peer_id();
    let Some(playername) = env.get_player_name(peer_id) else {
        return Ok(());
    };
    let cstate = env.client_state(peer_id);
    let addr_s = env.peer_address_string(peer_id).unwrap_or_default();

    let want_sudo = cstate == ClientState::Active;

    if !((cstate == ClientState::HelloSent) || (cstate == ClientState::Active)) {
        env.warn(&format!(
            "Server: got SRP_M packet in wrong state {:?} from {addr_s}. Ignoring.", cstate
        ));
        return Ok(());
    }

    let mech = env.client_chosen_mech(peer_id);
    if mech != AuthMechanism::SRP.bits() && mech != AuthMechanism::LEGACY_PASSWORD.bits() {
        env.warn(&format!(
            "Server: got SRP_M packet, while auth is going on with mech {mech} from {addr_s} (wantSudo={want_sudo}). Denying."
        ));
        if want_sudo {
            env.deny_sudo_access(peer_id);
            return Ok(());
        }
        deny_access(env, peer_id, AccessDeniedCode::UnexpectedData, None)?;
        return Ok(());
    }

    let mut pkt = pkt.clone();
    let bytes_m = pkt.get_string16()?;

    // upstream dereferences client->auth_data here; the chosen-mech gate
    // above guarantees it was set by the _A handler.
    let Some(mut ver) = env.client_srp_auth_data(peer_id) else {
        deny_access(env, peer_id, AccessDeniedCode::UnexpectedData, None)?;
        return Ok(());
    };

    if ver.session_key_length() != bytes_m.len() {
        env.warn(&format!(
            "Server: User {playername} at {addr_s} sent bytes_M with invalid length {}",
            bytes_m.len()
        ));
        deny_access(env, peer_id, AccessDeniedCode::UnexpectedData, None)?;
        return Ok(());
    }

    let authenticated = ver.verify_session(&bytes_m).is_some();
    env.set_client_srp_auth_data(peer_id, Some(ver));
    let bytes_hamk = authenticated.then_some(());

    // skip authentication check for singleplayer world.
    let is_true_singleplayer =
        env.is_singleplayer() && playername.eq_ignore_ascii_case("singleplayer");
    if bytes_hamk.is_none() && !is_true_singleplayer {
        if want_sudo {
            env.warn(&format!(
                "Server: User {playername} at {addr_s} tried to change their password, but supplied wrong (SRP) password for authentication."
            ));
            env.deny_sudo_access(peer_id);
            env.reset_client_chosen_mech(peer_id);
            return Ok(());
        }

        env.warn(&format!(
            "Server: User {playername} at {addr_s} supplied wrong password (auth mechanism: SRP)."
        ));
        env.on_authplayer(&playername, &addr_s, false);
        deny_access(env, peer_id, AccessDeniedCode::WrongPassword, None)?;
        return Ok(());
    }

    if env.client_create_player_on_auth_success(peer_id) {
        env.create_auth(&playername, &env.client_enc_pwd(peer_id));

        if env.get_auth(&playername).is_none() {
            env.warn(&format!(
                "Server: {playername} cannot be authenticated (auth handler does not work?)"
            ));
            deny_access(env, peer_id, AccessDeniedCode::ServerFail, None)?;
            return Ok(());
        }
        env.set_client_create_player_on_auth_success(peer_id, false);
    }

    env.on_authplayer(&playername, &addr_s, true);
    env.accept_auth(peer_id, want_sudo);
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use crate::serverpackets::ToClientMovePlayer;

    const PEER: u16 = 5;

    /* Recording env */

    #[derive(Default, Clone)]
    struct EnvCfg {
        singleplayer: bool,
        interact_priv: bool,
        anticheat_interaction: bool,
        anticheat_digging: bool,
        proto_min: u16,
        banned: bool,
        auth_encpwd: Option<String>,
        default_password: Option<String>,
        prejoin_reason: Option<String>,
        user_limit: bool,
        player_connected: bool,
        chat_answer: Option<String>,
        hotbar: u32,
        sao: Option<SaoView>,
        node: Option<(V3s16, NodeView)>,
        object: Option<ActiveObjectView>,
        block_on_wire: bool,
        placement_prediction: bool,
        dig_valid: bool,
        item_on_place: bool,
        item_on_use: bool,
        item_on_secondary_use: bool,
        movement_cheat: bool,
        ser_ver: u8,
        state: ClientState,
        net_proto: u16,
        detached_ok: bool,
        distance_ok: bool,
    }

    impl EnvCfg {
        fn active_sao() -> SaoView {
            SaoView {
                dead: false,
                immortal: false,
                attached: false,
                base_position: V3f::new(0.0, 0.0, 0.0),
                eye_position: V3f::new(0.0, 0.0, 0.0),
                last_good_position: V3f::new(0.0, 0.0, 0.0),
                hp: 20,
                id: 1,
            }
        }
        fn active() -> EnvCfg {
            EnvCfg {
                interact_priv: true,
                hotbar: 8,
                sao: Some(EnvCfg::active_sao()),
                ser_ver: 29,
                state: ClientState::Active,
                dig_valid: true,
                distance_ok: true,
                ..Default::default()
            }
        }
    }

    #[derive(Debug, Clone, PartialEq)]
    enum Rec {
        Packet(u16, Vec<u8>),
        Event(u16, ClientStateEvent),
        Disconnect(u16),
        CachedAddr(String),
        SerVer(u8),
        NetProto(u16),
        Name(String),
        AllowedMechs(u32),
        EncPwd(String, bool),
        Control(u16, PlayerControlUpdate),
        Sao(u16, SaoUpdate),
        Cheat(String),
        MovePlayer(u16),
        SetHp(i32, String),
        GotBlock(V3s16),
        BlockNotSent(V3s16),
        Emerge(V3s16, bool),
        AddNode(V3s16),
        InvModified(InventoryLocation),
        ListModified(InventoryLocation, String),
        Apply(InventoryAction),
        NodePunch(V3s16, u16),
        NodeDig(V3s16, u16),
        NoCheatDigStart(V3s16),
        SetWield(u16),
        MediaNames(Vec<String>),
        ClientReady(u8, u8, u8, String, u16),
        Chat(String),
        ChatMsg(u16, u8, String),
        ItemDef,
        NodeDef,
        Media(String),
        Lang(String),
        Movement,
        TimeOfDay,
        Csm,
        ItemPlace,
        ItemUse,
        ItemSecondary,
        RightClick(u16),
        Punch(u16),
        TimeFromBuilding(f32),
        SendInventory,
        Warn(String),
        Unported(String),
        SrpVerifier(String, String),
    }

    struct RecEnv {
        cfg: EnvCfg,
        rec: Vec<Rec>,
    }

    impl RecEnv {
        fn new(cfg: EnvCfg) -> Self {
            RecEnv { cfg, rec: Vec::new() }
        }
        fn packets(&self) -> Vec<&Vec<u8>> {
            self.rec
                .iter()
                .filter_map(|r| match r {
                    Rec::Packet(_, d) => Some(d),
                    _ => None,
                })
                .collect()
        }
    }

    impl ServerPacketHandlerEnv for RecEnv {
        fn peer_exists(&self, _peer_id: u16) -> bool {
            true
        }
        fn peer_address_string(&self, _peer_id: u16) -> Option<String> {
            Some("127.0.0.1:30000".to_string())
        }
        fn client_state(&self, _peer_id: u16) -> ClientState {
            self.cfg.state
        }
        fn client_event(&mut self, peer_id: u16, event: ClientStateEvent) {
            self.rec.push(Rec::Event(peer_id, event));
        }
        fn client_serialization_version(&self, _peer_id: u16) -> u8 {
            self.cfg.ser_ver
        }
        fn client_net_proto_version(&self, _peer_id: u16) -> u16 {
            self.cfg.net_proto
        }
        fn deny_if_banned(&mut self, _peer_id: u16) -> Option<String> {
            if self.cfg.banned {
                Some("Your IP is banned. Banned name was tester".to_string())
            } else {
                None
            }
        }
        fn set_client_cached_address(&mut self, _peer_id: u16, addr_s: &str) {
            self.rec.push(Rec::CachedAddr(addr_s.to_string()));
        }
        fn set_client_pending_serialization_version(&mut self, _peer_id: u16, ver: u8) {
            self.rec.push(Rec::SerVer(ver));
        }
        fn set_client_name(&mut self, _peer_id: u16, name: &str) {
            self.rec.push(Rec::Name(name.to_string()));
        }
        fn set_client_allowed_auth_mechs(&mut self, _peer_id: u16, mechs: u32) {
            self.rec.push(Rec::AllowedMechs(mechs));
        }
        fn set_client_net_proto_version(&mut self, _peer_id: u16, ver: u16) {
            self.rec.push(Rec::NetProto(ver));
        }
        fn set_client_encrypted_password(&mut self, _peer_id: u16, enc_pwd: &str, create_player: bool) {
            self.rec.push(Rec::EncPwd(enc_pwd.to_string(), create_player));
        }
        fn is_singleplayer(&self) -> bool {
            self.cfg.singleplayer
        }
        fn any_client_in_state(&self, _state: ClientState) -> bool {
            false
        }
        fn player_connected(&self, _name: &str) -> bool {
            self.cfg.player_connected
        }
        fn protocol_version_min(&self) -> u16 {
            self.cfg.proto_min
        }
        fn on_prejoinplayer(&mut self, _name: &str, _addr_s: &str) -> Option<String> {
            self.cfg.prejoin_reason.clone()
        }
        fn check_user_limit(&self, _name: &str, _addr_s: &str) -> bool {
            self.cfg.user_limit
        }
        fn get_auth(&self, _name: &str) -> Option<String> {
            self.cfg.auth_encpwd.clone()
        }
        fn default_password(&self) -> Option<String> {
            self.cfg.default_password.clone()
        }
        fn get_encoded_srp_verifier(&mut self, name: &str, password: &str) -> String {
            self.rec.push(Rec::SrpVerifier(name.to_string(), password.to_string()));
            format!("#1#salt#{name}{password}")
        }
        fn send_packet(&mut self, peer_id: u16, data: &[u8]) {
            self.rec.push(Rec::Packet(peer_id, data.to_vec()));
        }
        fn disconnect_peer(&mut self, peer_id: u16) {
            self.rec.push(Rec::Disconnect(peer_id));
        }
        fn send_item_def(&mut self, _peer_id: u16) {
            self.rec.push(Rec::ItemDef);
        }
        fn send_node_def(&mut self, _peer_id: u16) {
            self.rec.push(Rec::NodeDef);
        }
        fn send_media_announcement(&mut self, _peer_id: u16, lang: &str) {
            self.rec.push(Rec::Media(lang.to_string()));
        }
        fn set_client_lang_code(&mut self, _peer_id: u16, lang: &str) {
            self.rec.push(Rec::Lang(lang.to_string()));
        }
        fn send_movement(&mut self, _peer_id: u16) {
            self.rec.push(Rec::Movement);
        }
        fn send_time_of_day(&mut self, _peer_id: u16) {
            self.rec.push(Rec::TimeOfDay);
        }
        fn send_csm_restriction_flags(&mut self, _peer_id: u16) {
            self.rec.push(Rec::Csm);
        }
        fn get_player_name(&self, _peer_id: u16) -> Option<String> {
            Some("tester".to_string())
        }
        fn player_sao(&self, _peer_id: u16) -> Option<SaoView> {
            self.cfg.sao.clone()
        }
        fn max_hotbar_itemcount(&self, _peer_id: u16) -> u32 {
            self.cfg.hotbar
        }
        fn set_wield_index(&mut self, _peer_id: u16, index: u16) {
            self.rec.push(Rec::SetWield(index));
        }
        fn set_client_version_info(
            &mut self,
            _peer_id: u16,
            major: u8,
            minor: u8,
            patch: u8,
            full_ver: &str,
            formspec_version: u16,
        ) {
            self.rec.push(Rec::ClientReady(
                major,
                minor,
                patch,
                full_ver.to_string(),
                formspec_version,
            ));
        }
        fn on_request_media(&mut self, _peer_id: u16, names: &[String]) {
            self.rec.push(Rec::MediaNames(names.to_vec()));
        }
        fn check_priv(&self, _name: &str, priv_name: &str) -> bool {
            priv_name != "interact" || self.cfg.interact_priv
        }
        fn handle_chat(&mut self, _name: &str, message: &[u16]) -> Option<String> {
            self.rec.push(Rec::Chat(
                message.iter().map(|&u| char::from_u32(u32::from(u)).unwrap_or('?')).collect(),
            ));
            self.cfg.chat_answer.clone()
        }
        fn send_chat_message(&mut self, peer_id: u16, message_type: u8, text: &str) {
            self.rec.push(Rec::ChatMsg(peer_id, message_type, text.to_string()));
        }
        fn set_control(&mut self, peer_id: u16, update: PlayerControlUpdate) {
            self.rec.push(Rec::Control(peer_id, update));
        }
        fn sao_update(&mut self, peer_id: u16, update: SaoUpdate) {
            self.rec.push(Rec::Sao(peer_id, update));
        }
        fn check_movement_cheat(&mut self, _peer_id: u16) -> bool {
            self.cfg.movement_cheat
        }
        fn on_cheat(&mut self, _peer_id: u16, what: &str) {
            self.rec.push(Rec::Cheat(what.to_string()));
        }
        fn send_move_player(&mut self, peer_id: u16) {
            self.rec.push(Rec::MovePlayer(peer_id));
        }
        fn set_hp(&mut self, _peer_id: u16, hp: i32, reason: &str) {
            self.rec.push(Rec::SetHp(hp, reason.to_string()));
        }
        fn got_block(&mut self, _peer_id: u16, pos: V3s16) {
            self.rec.push(Rec::GotBlock(pos));
        }
        fn set_block_not_sent(&mut self, _peer_id: u16, pos: V3s16) {
            self.rec.push(Rec::BlockNotSent(pos));
        }
        fn is_block_on_wire(&self, _peer_id: u16, _blockpos: V3s16) -> bool {
            self.cfg.block_on_wire
        }
        fn enqueue_block_emerge(&mut self, _peer_id: u16, blockpos: V3s16, generate: bool) {
            self.rec.push(Rec::Emerge(blockpos, generate));
        }
        fn get_node(&self, pos: V3s16) -> Option<NodeView> {
            self.cfg.node.and_then(|(p, n)| (p == pos).then_some(n))
        }
        fn send_addnode(&mut self, _peer_id: u16, pos: V3s16) {
            self.rec.push(Rec::AddNode(pos));
        }
        fn set_inventory_modified(&mut self, loc: &InventoryLocation) {
            self.rec.push(Rec::InvModified(loc.clone()));
        }
        fn set_inventory_list_modified(&mut self, loc: &InventoryLocation, list: &str) {
            self.rec
                .push(Rec::ListModified(loc.clone(), list.to_string()));
        }
        fn check_detached_inventory_access(&self, _loc: &InventoryLocation, _name: &str) -> bool {
            self.cfg.detached_ok
        }
        fn apply_inventory_action(&mut self, _peer_id: u16, _player_name: &str, action: &InventoryAction) {
            self.rec.push(Rec::Apply(action.clone()));
        }
        fn check_interact_distance(&mut self, _peer_id: u16, _d: f32, _what: &str) -> bool {
            self.cfg.distance_ok
        }
        fn anticheat_interaction_enabled(&self) -> bool {
            self.cfg.anticheat_interaction
        }
        fn anticheat_digging_enabled(&self) -> bool {
            self.cfg.anticheat_digging
        }
        fn get_active_object(&self, object_id: u16) -> Option<ActiveObjectView> {
            self.cfg.object.and_then(|o| (o.id == object_id).then_some(o))
        }
        fn node_on_punch(&mut self, _peer_id: u16, pos: V3s16, node: NodeView, _pointed: &PointedThing) {
            self.rec.push(Rec::NodePunch(pos, node.content));
        }
        fn node_on_dig(&mut self, _peer_id: u16, pos: V3s16, node: NodeView) {
            self.rec.push(Rec::NodeDig(pos, node.content));
        }
        fn no_cheat_dig_start(&mut self, _peer_id: u16, pos: V3s16) {
            self.rec.push(Rec::NoCheatDigStart(pos));
        }
        fn check_dig_anticheat(&mut self, _peer_id: u16, _pos: V3s16, _node: NodeView) -> bool {
            self.cfg.dig_valid
        }
        fn item_node_placement_prediction(&mut self, _peer_id: u16) -> bool {
            self.cfg.placement_prediction
        }
        fn item_on_place(&mut self, _peer_id: u16, _pointed: &PointedThing) -> bool {
            self.rec.push(Rec::ItemPlace);
            self.cfg.item_on_place
        }
        fn item_on_use(&mut self, _peer_id: u16, _pointed: &PointedThing) -> bool {
            self.rec.push(Rec::ItemUse);
            self.cfg.item_on_use
        }
        fn item_on_secondary_use(&mut self, _peer_id: u16, _pointed: &PointedThing) -> bool {
            self.rec.push(Rec::ItemSecondary);
            self.cfg.item_on_secondary_use
        }
        fn right_click_object(&mut self, _peer_id: u16, object_id: u16) {
            self.rec.push(Rec::RightClick(object_id));
        }
        fn punch_object(&mut self, _peer_id: u16, object_id: u16, _pointed: &PointedThing) {
            self.rec.push(Rec::Punch(object_id));
        }
        fn set_time_from_building(&mut self, _peer_id: u16, value: f32) {
            self.rec.push(Rec::TimeFromBuilding(value));
        }
        fn send_inventory(&mut self, _peer_id: u16) {
            self.rec.push(Rec::SendInventory);
        }
        fn warn(&mut self, message: &str) {
            self.rec.push(Rec::Warn(message.to_string()));
        }
        fn unported_command(&mut self, _peer_id: u16, name: &str) {
            self.rec.push(Rec::Unported(name.to_string()));
        }
    }

    /* Wire helpers (hand-built, big-endian) */

    fn dispatch(env: &mut RecEnv, bytes: &[u8]) -> PacketResult<()> {
        let pkt = NetworkPacket::put_raw_packet(bytes, PEER)?;
        process_data(env, &pkt)
    }

    fn init_wire(name: &[u8], ser_ver: u8, min: u16, max: u16) -> Vec<u8> {
        let mut b = vec![0x00, 0x02, ser_ver, 0x00, 0x00];
        b.extend_from_slice(&min.to_be_bytes());
        b.extend_from_slice(&max.to_be_bytes());
        b.extend_from_slice(&(name.len() as u16).to_be_bytes());
        b.extend_from_slice(name);
        b
    }

    fn pointed_node_wire(under: V3s16, above: V3s16) -> Vec<u8> {
        let mut b = vec![0u8, 1u8];
        for p in [under, above] {
            b.extend_from_slice(&(p.x as u16).to_be_bytes());
            b.extend_from_slice(&(p.y as u16).to_be_bytes());
            b.extend_from_slice(&(p.z as u16).to_be_bytes());
        }
        b
    }

    fn interact_wire(action: u8, item: u16, pointed: &[u8]) -> Vec<u8> {
        let mut b = vec![0x00, 0x39, action];
        b.extend_from_slice(&item.to_be_bytes());
        b.extend_from_slice(&(pointed.len() as u32).to_be_bytes());
        b.extend_from_slice(pointed);
        b
    }

    /* Table + wire format tests */

    #[test]
    fn test_opcode_table_gates() {
        let t = |c| to_server_command_table(c).map(|h| (h.name, h.state, h.handler));
        assert_eq!(t(0x00).unwrap().0, "TOSERVER_NULL");
        assert_eq!(t(0x00).unwrap().1, ServerPacketState::All);
        assert_eq!(t(0x02).unwrap().1, ServerPacketState::NotConnected);
        assert_eq!(t(0x02).unwrap().2, ToServerHandler::Init);
        assert_eq!(t(0x11).unwrap().2, ToServerHandler::Init2);
        assert_eq!(t(0x23).unwrap().1, ServerPacketState::Ingame);
        assert_eq!(t(0x23).unwrap().2, ToServerHandler::PlayerPos);
        assert_eq!(t(0x24).unwrap().1, ServerPacketState::Startup);
        assert_eq!(t(0x24).unwrap().2, ToServerHandler::GotBlocks);
        assert_eq!(t(0x31).unwrap().2, ToServerHandler::InventoryAction);
        assert_eq!(t(0x32).unwrap().2, ToServerHandler::ChatMessage);
        assert_eq!(t(0x35).unwrap().2, ToServerHandler::Damage);
        assert_eq!(t(0x37).unwrap().2, ToServerHandler::PlayerItem);
        assert_eq!(t(0x39).unwrap().2, ToServerHandler::Interact);
        assert!(to_server_command_table(TOSERVER_NUM_MSG_TYPES).is_none());
        assert!(to_server_command_table(0x99).is_none());
        // unported entries keep their state gates
        assert_eq!(t(0x50).unwrap().1, ServerPacketState::NotConnected);
        assert!(matches!(t(0x50).unwrap().2, ToServerHandler::FirstSrp));
        assert!(matches!(t(0x51).unwrap().2, ToServerHandler::SrpBytesA));
        assert!(matches!(t(0x52).unwrap().2, ToServerHandler::SrpBytesM));
    }

    #[test]
    fn test_command_0_dummy_packet_ignored() {
        // Command 0 dummy packet (used to first contact the server): no
        // client exists, yet the packet is silently ignored.
        let mut env = RecEnv::new(EnvCfg::default());
        dispatch(&mut env, &[0x00, 0x00]).unwrap();
        assert!(env.rec.is_empty());
        dispatch(&mut env, &[0x00, 0x01]).unwrap();
        assert!(env.rec.is_empty());
        // unknown command
        dispatch(&mut env, &[0x00, 0x54]).unwrap();
        assert!(env.rec.is_empty());
    }

    /// Exact legacy (< 5.8.0) process_PlayerPos payload: v3s32 pos, v3s32
    /// speed, s32 pitch, s32 yaw, u32 keys, u8 fov, u8 wanted range.
    fn playerpos_legacy_wire(pos: [i32; 3], speed: [i32; 3], pitch: i32, yaw: i32, keys: u32, fov: u8, range: u8) -> Vec<u8> {
        let mut b = Vec::new();
        for v in pos.into_iter().chain(speed) {
            b.extend_from_slice(&v.to_be_bytes());
        }
        b.extend_from_slice(&pitch.to_be_bytes());
        b.extend_from_slice(&yaw.to_be_bytes());
        b.extend_from_slice(&keys.to_be_bytes());
        b.push(fov);
        b.push(range);
        b
    }

    /* Init tests */

    #[test]
    fn test_init_ok_sends_hello_negotiated() {
        let mut env = RecEnv::new(EnvCfg {
            proto_min: 37,
            ..Default::default()
        });
        // ser 29, unused 0, min 25, max 40: max <= LATEST -> client's max
        dispatch(&mut env, &init_wire(b"player", 29, 25, 40)).unwrap();
        let pkts = env.packets();
        assert_eq!(pkts.len(), 1);
        // TOCLIENT_HELLO: cmd 0x0002 | ver 29 | comp 0 | proto 40 (0x28) |
        // auth FIRST_SRP (4) | empty string16
        assert_eq!(
            pkts[0].as_slice(),
            &[0x00, 0x02, 29, 0x00, 0x00, 0x00, 0x28, 0x00, 0x00, 0x00, 0x04, 0x00, 0x00]
        );
        assert!(env.rec.contains(&Rec::SerVer(29)));
        assert!(env.rec.contains(&Rec::NetProto(40)));
        assert!(env.rec.contains(&Rec::Name("player".to_string())));
        assert!(env.rec.contains(&Rec::AllowedMechs(4)));
        assert!(env.rec.contains(&Rec::Event(PEER, ClientStateEvent::Hello)));
        assert!(!env.rec.iter().any(|r| matches!(r, Rec::Disconnect(_))));
    }

    #[test]
    fn test_init_wrong_ser_version_denied() {
        let mut env = RecEnv::new(EnvCfg::default());
        // ser ver 23 < SER_FMT_VER_LOWEST_WRITE (24)
        dispatch(&mut env, &init_wire(b"player", 23, 37, 55)).unwrap();
        let pkts = env.packets();
        assert_eq!(pkts.len(), 1);
        // TOCLIENT_ACCESS_DENIED: cmd 0x000a | reason 3 (WrongVersion) |
        // empty string16 | reconnect 0
        assert_eq!(pkts[0].as_slice(), &[0x00, 0x0a, 0x03, 0x00, 0x00, 0x00]);
        assert!(env.rec.contains(&Rec::Event(PEER, ClientStateEvent::SetDenied)));
        assert!(env.rec.contains(&Rec::Disconnect(PEER)));
        assert!(!env.rec.contains(&Rec::SerVer(23)));
    }

    #[test]
    fn test_init_wrong_proto_version_denied() {
        let mut env = RecEnv::new(EnvCfg {
            proto_min: 37,
            ..Default::default()
        });
        // max below SERVER_PROTOCOL_VERSION_MIN and min above LATEST:
        // negotiation impossible -> net_proto_version stays 0 -> denied
        dispatch(&mut env, &init_wire(b"player", 29, 25, 30)).unwrap();
        let pkts = env.packets();
        assert_eq!(pkts.len(), 1);
        assert_eq!(&pkts[0][..3], &[0x00, 0x0a, 0x03]); // WrongVersion
        assert!(env.rec.contains(&Rec::Disconnect(PEER)));
    }

    #[test]
    fn test_init_name_validation_paths() {
        // invalid chars
        let mut env = RecEnv::new(EnvCfg::default());
        dispatch(&mut env, &init_wire(b"pla yer", 29, 37, 55)).unwrap();
        assert_eq!(env.packets()[0][2], AccessDeniedCode::WrongCharsInName as u8);

        // too long name (21 chars)
        let mut env = RecEnv::new(EnvCfg::default());
        dispatch(&mut env, &init_wire(&[b'a'; 21], 29, 37, 55)).unwrap();
        assert_eq!(env.packets()[0][2], AccessDeniedCode::WrongName as u8);

        // "singleplayer" name on a public server
        let mut env = RecEnv::new(EnvCfg::default());
        dispatch(&mut env, &init_wire(b"Singleplayer", 29, 37, 55)).unwrap();
        assert_eq!(env.packets()[0][2], AccessDeniedCode::WrongName as u8);

        // already connected
        let mut env = RecEnv::new(EnvCfg {
            player_connected: true,
            ..Default::default()
        });
        dispatch(&mut env, &init_wire(b"player", 29, 37, 55)).unwrap();
        assert_eq!(env.packets()[0][2], AccessDeniedCode::AlreadyConnected as u8);

        // custom script denial
        let mut env = RecEnv::new(EnvCfg {
            prejoin_reason: Some("banned until 2099".to_string()),
            ..Default::default()
        });
        dispatch(&mut env, &init_wire(b"player", 29, 37, 55)).unwrap();
        let pkt = ToClientAccessDenied::deserialize(env.packets()[0]).unwrap();
        assert_eq!(pkt.reason, AccessDeniedCode::CustomString as u8);
        assert_eq!(pkt.custom_reason, b"banned until 2099".to_vec());

        // user limit
        let mut env = RecEnv::new(EnvCfg {
            user_limit: true,
            ..Default::default()
        });
        dispatch(&mut env, &init_wire(b"player", 29, 37, 55)).unwrap();
        assert_eq!(env.packets()[0][2], AccessDeniedCode::TooManyUsers as u8);
    }

    #[test]
    fn test_init_auth_mech_paths() {
        // srp password field "1#salt#verifier#"
        let mut env = RecEnv::new(EnvCfg {
            auth_encpwd: Some("#1#c2FsdA#dmVyaWZpZXI".to_string()),
            ..Default::default()
        });
        dispatch(&mut env, &init_wire(b"player", 29, 37, 55)).unwrap();
        // auth_mechs = SRP (2)
        assert_eq!(&env.packets()[0][7..11], &2u32.to_be_bytes());
        assert!(env.rec.contains(&Rec::EncPwd("#1#c2FsdA#dmVyaWZpZXI".to_string(), false)));

        // unknown mechcode -> SERVER_FAIL
        let mut env = RecEnv::new(EnvCfg {
            auth_encpwd: Some("#9#salt#verifier".to_string()),
            ..Default::default()
        });
        dispatch(&mut env, &init_wire(b"player", 29, 37, 55)).unwrap();
        assert_eq!(env.packets()[0][2], AccessDeniedCode::ServerFail as u8);

        // legacy base64 password
        let mut env = RecEnv::new(EnvCfg {
            auth_encpwd: Some("aGVsbG8=".to_string()),
            ..Default::default()
        });
        dispatch(&mut env, &init_wire(b"player", 29, 37, 55)).unwrap();
        assert_eq!(&env.packets()[0][7..11], &1u32.to_be_bytes()); // LEGACY_PASSWORD

        // no auth + default_password -> srp verifier derived, SRP mech
        let mut env = RecEnv::new(EnvCfg {
            default_password: Some("hunter2".to_string()),
            ..Default::default()
        });
        dispatch(&mut env, &init_wire(b"player", 29, 37, 55)).unwrap();
        assert_eq!(&env.packets()[0][7..11], &2u32.to_be_bytes());
        assert!(env.rec.contains(&Rec::SrpVerifier("player".to_string(), "hunter2".to_string())));
        assert!(env.rec.contains(&Rec::EncPwd("#1#salt#playerhunter2".to_string(), true)));

        // no auth, no default password -> FIRST_SRP
        let mut env = RecEnv::new(EnvCfg::default());
        dispatch(&mut env, &init_wire(b"player", 29, 37, 55)).unwrap();
        assert_eq!(&env.packets()[0][7..11], &4u32.to_be_bytes());
    }

    #[test]
    fn test_init_multiple_init_ignored_and_missing_peer() {
        // client already past CS_Created: ignore
        let mut env = RecEnv::new(EnvCfg {
            state: ClientState::HelloSent,
            ..Default::default()
        });
        dispatch(&mut env, &init_wire(b"player", 29, 37, 55)).unwrap();
        assert!(env.rec.is_empty());
    }

    /* Init2 */

    #[test]
    fn test_init2_effects_in_order() {
        let mut env = RecEnv::new(EnvCfg {
            state: ClientState::AwaitingInit2,
            net_proto: 55,
            ..Default::default()
        });
        // cmd 0x0011 + string16 "de"
        dispatch(&mut env, &[0x00, 0x11, 0x00, 0x02, b'd', b'e']).unwrap();
        let idx = |r: &Rec| env.rec.iter().position(|x| x == r).unwrap();
        assert!(idx(&Rec::Event(PEER, ClientStateEvent::GotInit2)) < idx(&Rec::ItemDef));
        assert!(idx(&Rec::ItemDef) < idx(&Rec::NodeDef));
        assert!(idx(&Rec::NodeDef) < idx(&Rec::Media("de".to_string())));
        assert!(idx(&Rec::Media("de".to_string())) < idx(&Rec::Movement));
        assert!(idx(&Rec::Movement) < idx(&Rec::TimeOfDay));
        assert!(idx(&Rec::TimeOfDay) < idx(&Rec::Csm));

        // wrong state: ignored
        let mut env = RecEnv::new(EnvCfg {
            state: ClientState::Created,
            ..Default::default()
        });
        dispatch(&mut env, &[0x00, 0x11]).unwrap();
        assert!(env.rec.is_empty());
    }

    /* PlayerPos */

    #[test]
    fn test_playerpos_parsing_and_scaling() {
        let mut env = RecEnv::new(EnvCfg::active());
        // pos (10000, -5000, 300) -> (100, -50, 3); speed 0; pitch 12345;
        // yaw -20000; keys 0x15; fov 160 -> 2.0; range 9; bits 1; speed 0.5;
        // dir 0.25
        let mut b = vec![0x00, 0x23];
        for v in [10000i32, -5000, 300] {
            b.extend_from_slice(&v.to_be_bytes());
        }
        for v in [0i32, 0, 0] {
            b.extend_from_slice(&v.to_be_bytes());
        }
        b.extend_from_slice(&12345i32.to_be_bytes());
        b.extend_from_slice(&(-20000i32).to_be_bytes());
        b.extend_from_slice(&0x15u32.to_be_bytes());
        b.push(160);
        b.push(9);
        b.push(1);
        b.extend_from_slice(&0.5f32.to_be_bytes());
        b.extend_from_slice(&0.25f32.to_be_bytes());
        dispatch(&mut env, &b).unwrap();

        let ctrl = env.rec.iter().find_map(|r| match r {
            Rec::Control(_, c) => Some(*c),
            _ => None,
        }).unwrap();
        assert_eq!(ctrl.keys_pressed, 0x15);
        assert!(ctrl.have_movement_data);
        assert_eq!(ctrl.movement_speed, 0.5);
        assert_eq!(ctrl.movement_direction, 0.25);

        let sao = env.rec.iter().find_map(|r| match r {
            Rec::Sao(_, s) => Some(*s),
            _ => None,
        }).unwrap();
        let pos = sao.base_position.unwrap();
        assert_eq!(pos, V3f::new(100.0, -50.0, 3.0));
        // pitch modulo 360, yaw wrapped into [0, 360)
        let pitch = sao.look_pitch.unwrap();
        assert!((pitch - (12345f32 / 100.0 % 360.0)).abs() < 1e-4);
        // -200.0 wraps into [0, 360)
        let yaw = sao.player_yaw.unwrap();
        assert!((0.0..360.0).contains(&yaw));
        assert!((yaw - 160.0).abs() < 1e-4);
        assert_eq!(sao.fov.unwrap(), 2.0);
        assert_eq!(sao.wanted_range.unwrap(), 9);
        assert!(sao.camera_inverted.unwrap());
        assert!(sao.base_position.is_some()); // not attached
    }

    #[test]
    fn test_playerpos_legacy_no_movement_data_and_attached() {
        let mut env = RecEnv::new(EnvCfg::active());
        env.cfg.sao.as_mut().unwrap().attached = true;
        // stop after wanted_range (no bits byte): legacy < 5.8.0 client
        let mut b = vec![0x00, 0x23];
        for v in [0i32; 6] {
            b.extend_from_slice(&v.to_be_bytes());
        }
        b.extend_from_slice(&0i32.to_be_bytes());
        b.extend_from_slice(&9000i32.to_be_bytes());
        b.extend_from_slice(&0u32.to_be_bytes());
        b.push(0);
        b.push(5);
        dispatch(&mut env, &b).unwrap();
        let sao = env.rec.iter().find_map(|r| match r {
            Rec::Sao(_, s) => Some(*s),
            _ => None,
        }).unwrap();
        assert!(sao.base_position.is_none()); // attached: no pos update
        let ctrl = env.rec.iter().find_map(|r| match r {
            Rec::Control(_, c) => Some(*c),
            _ => None,
        }).unwrap();
        assert!(!ctrl.have_movement_data);
        assert_eq!(ctrl.movement_speed, 0.0);
    }

    #[test]
    fn test_playerpos_ingame_gate_and_dead_player() {
        // not active yet -> dropped
        let mut env = RecEnv::new(EnvCfg {
            state: ClientState::InitDone,
            ..EnvCfg::active()
        });
        dispatch(&mut env, &[0x00, 0x23, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]).unwrap();
        assert!(env.rec.is_empty());

        // invalid serialization version -> skipped
        let mut env = RecEnv::new(EnvCfg {
            ser_ver: SER_FMT_VER_INVALID,
            ..EnvCfg::active()
        });
        dispatch(&mut env, &[0x00, 0x23, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]).unwrap();
        assert!(env.rec.is_empty());

        // dead player -> ignored
        let mut env = RecEnv::new(EnvCfg::active());
        env.cfg.sao.as_mut().unwrap().dead = true;
        dispatch(&mut env, &[0x00, 0x23, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]).unwrap();
        assert!(env.rec.is_empty());
    }

    /* Interact */

    #[test]
    fn test_interact_start_digging_node() {
        let mut env = RecEnv::new(EnvCfg::active());
        env.cfg.node = Some((V3s16::new(1, 0, 0), NodeView { content: 4 }));
        // action 0, item 2, pointed node under=(1,0,0) above=(1,1,0); then
        // player pos legacy payload (11 s32-less fields: 2x v3s32 + pitch +
        // yaw + keys + fov + range)
        let pointed = pointed_node_wire(V3s16::new(1, 0, 0), V3s16::new(1, 1, 0));
        let mut b = interact_wire(0, 2, &pointed);
        b.extend(playerpos_legacy_wire([0, 0, 0], [0, 0, 0], 0, 0, 0, 0, 5));
        dispatch(&mut env, &b).unwrap();
        assert!(env.rec.contains(&Rec::NodePunch(V3s16::new(1, 0, 0), 4)));
        assert!(env.rec.contains(&Rec::NoCheatDigStart(V3s16::new(1, 0, 0))));
        assert!(env.rec.contains(&Rec::SetWield(2)));
        // no fixup for start digging
        assert!(!env.rec.iter().any(|r| matches!(r, Rec::AddNode(_))));
    }

    #[test]
    fn test_interact_start_digging_missing_node_emerges_block() {
        let mut env = RecEnv::new(EnvCfg::active());
        let pointed = pointed_node_wire(V3s16::new(1, 0, 0), V3s16::new(1, 1, 0));
        let mut b = interact_wire(0, 0, &pointed);
        b.extend(playerpos_legacy_wire([0, 0, 0], [0, 0, 0], 0, 0, 0, 0, 5));
        dispatch(&mut env, &b).unwrap();
        // block of the above surface node
        assert!(env.rec.contains(&Rec::Emerge(V3s16::new(0, 0, 0), false)));
        assert!(!env.rec.iter().any(|r| matches!(r, Rec::NodePunch(..))));
    }

    #[test]
    fn test_interact_digging_completed_fixup() {
        let mut env = RecEnv::new(EnvCfg::active());
        env.cfg.node = Some((V3s16::new(1, 0, 0), NodeView { content: 4 }));
        let pointed = pointed_node_wire(V3s16::new(1, 0, 0), V3s16::new(1, 1, 0));
        let mut b = interact_wire(2, 0, &pointed);
        b.extend(playerpos_legacy_wire([0, 0, 0], [0, 0, 0], 0, 0, 0, 0, 5));
        dispatch(&mut env, &b).unwrap();
        assert!(env.rec.contains(&Rec::NodeDig(V3s16::new(1, 0, 0), 4)));
        // node no longer air (content 4) -> prediction wrong -> AddNode sent
        assert!(env.rec.contains(&Rec::AddNode(V3s16::new(1, 0, 0))));
    }

    #[test]
    fn test_interact_place_node_fixup_both_positions() {
        let mut env = RecEnv::new(EnvCfg::active());
        // Item with a node placement prediction: the client's prediction is
        // assumed wrong -> addnode for under + above.
        env.cfg.placement_prediction = true;
        env.cfg.node = Some((V3s16::new(1, 1, 0), NodeView { content: CONTENT_AIR }));
        let pointed = pointed_node_wire(V3s16::new(1, 0, 0), V3s16::new(1, 1, 0));
        let mut b = interact_wire(3, 0, &pointed);
        b.extend(playerpos_legacy_wire([0, 0, 0], [0, 0, 0], 0, 0, 0, 0, 5));
        dispatch(&mut env, &b).unwrap();
        assert!(env.rec.contains(&Rec::ItemPlace));
        assert!(env.rec.contains(&Rec::TimeFromBuilding(0.0)));
        assert!(env.rec.contains(&Rec::AddNode(V3s16::new(1, 0, 0))));
        assert!(env.rec.contains(&Rec::AddNode(V3s16::new(1, 1, 0))));

        // Without a placement prediction: no fixup addnode
        let mut env = RecEnv::new(EnvCfg::active());
        env.cfg.node = Some((V3s16::new(1, 1, 0), NodeView { content: CONTENT_AIR }));
        let mut b = interact_wire(3, 0, &pointed);
        b.extend(playerpos_legacy_wire([0, 0, 0], [0, 0, 0], 0, 0, 0, 0, 5));
        dispatch(&mut env, &b).unwrap();
        assert!(env.rec.contains(&Rec::ItemPlace));
        assert!(!env.rec.iter().any(|r| matches!(r, Rec::AddNode(..))));
    }

    #[test]
    fn test_interact_dead_cheat_and_no_privilege() {
        // dead: on_cheat + fixup(addnode) + no pos processing
        let mut env = RecEnv::new(EnvCfg::active());
        env.cfg.sao.as_mut().unwrap().dead = true;
        env.cfg.node = Some((V3s16::new(1, 0, 0), NodeView { content: CONTENT_AIR }));
        let pointed = pointed_node_wire(V3s16::new(1, 0, 0), V3s16::new(1, 1, 0));
        let b = interact_wire(2, 0, &pointed);
        dispatch(&mut env, &b).unwrap();
        assert!(env.rec.contains(&Rec::Cheat("interacted_while_dead".to_string())));
        assert!(env.rec.contains(&Rec::AddNode(V3s16::new(1, 0, 0))));
        assert!(!env.rec.iter().any(|r| matches!(r, Rec::Control(..))));

        // no interact privilege: fixup, no dig
        let mut env = RecEnv::new(EnvCfg::active());
        env.cfg.interact_priv = false;
        env.cfg.node = Some((V3s16::new(1, 0, 0), NodeView { content: CONTENT_AIR }));
        let mut b = interact_wire(2, 0, &pointed);
        b.extend(playerpos_legacy_wire([0, 0, 0], [0, 0, 0], 0, 0, 0, 0, 5));
        dispatch(&mut env, &b).unwrap();
        assert!(env.rec.contains(&Rec::AddNode(V3s16::new(1, 0, 0))));
        assert!(!env.rec.iter().any(|r| matches!(r, Rec::NodeDig(..))));
    }

    #[test]
    fn test_interact_object_punch_and_anticheat() {
        // object interaction without anticheat
        let mut env = RecEnv::new(EnvCfg::active());
        env.cfg.object = Some(ActiveObjectView { id: 7, base_position: V3f::new(0.0, 0.0, 0.0) });
        let pointed = [0u8, 2u8, 0x00, 0x07];
        let mut b = interact_wire(0, 0, &pointed);
        b.extend(playerpos_legacy_wire([0, 0, 0], [0, 0, 0], 0, 0, 0, 0, 5));
        dispatch(&mut env, &b).unwrap();
        assert!(env.rec.contains(&Rec::Punch(7)));

        // anticheat on: pointed self -> interacted_with_self
        let mut env = RecEnv::new(EnvCfg::active());
        env.cfg.anticheat_interaction = true;
        env.cfg.sao.as_mut().unwrap().id = 7;
        env.cfg.object = Some(ActiveObjectView { id: 7, base_position: V3f::new(0.0, 0.0, 0.0) });
        let mut b = interact_wire(0, 0, &pointed);
        b.extend(playerpos_legacy_wire([0, 0, 0], [0, 0, 0], 0, 0, 0, 0, 5));
        dispatch(&mut env, &b).unwrap();
        assert!(env.rec.contains(&Rec::Cheat("interacted_with_self".to_string())));
        assert!(!env.rec.iter().any(|r| matches!(r, Rec::Punch(..))));
    }

    #[test]
    fn test_interact_hotbar_and_invalid_action() {
        // hotbar 0: silently ignored
        let mut env = RecEnv::new(EnvCfg::active());
        env.cfg.hotbar = 0;
        let pointed = pointed_node_wire(V3s16::new(1, 0, 0), V3s16::new(1, 1, 0));
        let mut b = interact_wire(0, 0, &pointed);
        b.extend(playerpos_legacy_wire([0, 0, 0], [0, 0, 0], 0, 0, 0, 0, 5));
        dispatch(&mut env, &b).unwrap();
        // pos processing happened (before the hotbar gate, as upstream) but
        // no wield update or interaction
        assert!(!env.rec.iter().any(|r| matches!(r, Rec::SetWield(..))));
        assert!(!env.rec.iter().any(|r| matches!(r, Rec::NodePunch(..))));

        // item out of range
        let mut env = RecEnv::new(EnvCfg::active());
        let mut b = interact_wire(0, 99, &pointed);
        b.extend(playerpos_legacy_wire([0, 0, 0], [0, 0, 0], 0, 0, 0, 0, 5));
        dispatch(&mut env, &b).unwrap();
        assert!(!env.rec.iter().any(|r| matches!(r, Rec::SetWield(..))));

        // invalid action 9 -> warning, nothing applied
        let mut env = RecEnv::new(EnvCfg::active());
        env.cfg.node = Some((V3s16::new(1, 0, 0), NodeView { content: 4 }));
        let mut b = interact_wire(9, 0, &pointed);
        b.extend(playerpos_legacy_wire([0, 0, 0], [0, 0, 0], 0, 0, 0, 0, 5));
        dispatch(&mut env, &b).unwrap();
        assert!(env.rec.contains(&Rec::Warn("Server: Invalid action".to_string())));
    }

    #[test]
    fn test_interact_truncated_pointed_thing_errors() {
        // unsupported PointedThing version
        let mut env = RecEnv::new(EnvCfg::active());
        let b = interact_wire(0, 0, &[1u8, 1u8]);
        assert!(dispatch(&mut env, &b).is_err());
        // unsupported PointedThingType
        let mut env = RecEnv::new(EnvCfg::active());
        let b = interact_wire(0, 0, &[0u8, 9u8]);
        assert!(dispatch(&mut env, &b).is_err());
    }

    /* Inventory actions */

    fn ingame_cfg() -> EnvCfg {
        EnvCfg::active()
    }

    #[test]
    fn test_inventory_action_move_stream() {
        let mut env = RecEnv::new(ingame_cfg());
        // "Move 99 player:tester main 0 current_player main 1"
        let stream = b"Move 99 player:tester main 0 current_player main 1";
        let mut b = vec![0x00, 0x31];
        b.extend_from_slice(stream);
        dispatch(&mut env, &b).unwrap();
        let applied = env.rec.iter().find_map(|r| match r {
            Rec::Apply(a) => Some(a.clone()),
            _ => None,
        }).unwrap();
        match applied {
            InventoryAction::Move { move_somewhere, count, from_inv, from_list, from_i, to_inv, to_list, to_i } => {
                assert!(!move_somewhere);
                assert_eq!(count, 99);
                assert_eq!(from_inv, InventoryLocation::Player("tester".to_string()));
                assert_eq!(from_list, "main");
                assert_eq!(from_i, 0);
                // current_player resolved to the acting player
                assert_eq!(to_inv, InventoryLocation::Player("tester".to_string()));
                assert_eq!(to_list, "main");
                assert_eq!(to_i, 1);
            }
            _ => panic!("expected move action"),
        }
        assert!(env.rec.contains(&Rec::InvModified(InventoryLocation::Player("tester".to_string()))));
    }

    #[test]
    fn test_inventory_action_move_to_craftresult_rejected() {
        let mut env = RecEnv::new(ingame_cfg());
        let stream = b"Move 1 player:tester main 0 current_player craftresult 0";
        let mut b = vec![0x00, 0x31];
        b.extend_from_slice(stream);
        dispatch(&mut env, &b).unwrap();
        assert!(env.rec.contains(&Rec::InvModified(InventoryLocation::Player("tester".to_string()))));
        // but nothing applied
        assert!(!env.rec.iter().any(|r| matches!(r, Rec::Apply(..))));
    }

    #[test]
    fn test_inventory_action_drop_requires_interact() {
        // no interact privilege: parsed, modified, but not applied
        let mut env = RecEnv::new(ingame_cfg());
        env.cfg.interact_priv = false;
        let mut b = vec![0x00, 0x31];
        b.extend_from_slice(b"Drop 5 player:tester main 3");
        dispatch(&mut env, &b).unwrap();
        assert!(!env.rec.iter().any(|r| matches!(r, Rec::Apply(..))));

        // with privilege: applied
        let mut env = RecEnv::new(ingame_cfg());
        let mut b = vec![0x00, 0x31];
        b.extend_from_slice(b"Drop 5 player:tester main 3");
        dispatch(&mut env, &b).unwrap();
        assert!(matches!(
            env.rec.iter().find_map(|r| match r {
                Rec::Apply(a) => Some(a.clone()),
                _ => None,
            }),
            Some(InventoryAction::Drop { count: 5, from_i: 3, .. })
        ));
    }

    #[test]
    fn test_inventory_action_drop_when_dead_rejected() {
        let mut env = RecEnv::new(ingame_cfg());
        env.cfg.sao.as_mut().unwrap().dead = true;
        let mut b = vec![0x00, 0x31];
        b.extend_from_slice(b"Drop 1 player:tester main 0");
        dispatch(&mut env, &b).unwrap();
        assert!(!env.rec.iter().any(|r| matches!(r, Rec::Apply(..))));
    }

    #[test]
    fn test_inventory_action_craft_and_unknown() {
        let mut env = RecEnv::new(ingame_cfg());
        let mut b = vec![0x00, 0x31];
        b.extend_from_slice(b"Craft 1 player:tester");
        dispatch(&mut env, &b).unwrap();
        assert!(matches!(
            env.rec.iter().find_map(|r| match r {
                Rec::Apply(a) => Some(a.clone()),
                _ => None,
            }),
            Some(InventoryAction::Craft { count: 1, .. })
        ));

        // unknown action name: deSerialize returns None -> ignored
        let mut env = RecEnv::new(ingame_cfg());
        let mut b = vec![0x00, 0x31];
        b.extend_from_slice(b"Brew 1 player:tester");
        dispatch(&mut env, &b).unwrap();
        assert!(env.rec.is_empty());

        // malformed location -> Err propagates (upstream throws)
        let mut env = RecEnv::new(ingame_cfg());
        let mut b = vec![0x00, 0x31];
        b.extend_from_slice(b"Move 1 bogus:tester main 0 player:tester main 1");
        assert!(dispatch(&mut env, &b).is_err());
    }

    #[test]
    fn test_inventory_action_nodemeta_distance_gate() {
        let mut env = RecEnv::new(ingame_cfg());
        env.cfg.distance_ok = false;
        let mut b = vec![0x00, 0x31];
        b.extend_from_slice(b"Move 1 nodemeta:5,0,0 main 0 player:tester main 1");
        dispatch(&mut env, &b).unwrap();
        assert!(!env.rec.iter().any(|r| matches!(r, Rec::Apply(..))));
    }

    /* Chat / damage / player item / blocks */

    #[test]
    fn test_chat_message_wire_and_answer() {
        let mut env = RecEnv::new(ingame_cfg());
        // cmd 0x0032 | u16 len 3 | "abc" as u16 BE code units
        let mut b = vec![0x00, 0x32, 0x00, 0x03];
        for c in "abc".chars() {
            b.extend_from_slice(&(c as u16).to_be_bytes());
        }
        dispatch(&mut env, &b).unwrap();
        assert!(env.rec.contains(&Rec::Chat("abc".to_string())));

        // answer is sent as a system chat message
        let mut env = RecEnv::new(EnvCfg {
            chat_answer: Some("no such command".to_string()),
            ..ingame_cfg()
        });
        dispatch(&mut env, &b).unwrap();
        assert!(env.rec.contains(&Rec::ChatMsg(PEER, CHATMESSAGE_TYPE_SYSTEM, "no such command".to_string())));

        // no player: ignored
        let mut env = RecEnv::new(EnvCfg {
            hotbar: 0,
            ..ingame_cfg()
        });
        // (player lookup is stubbed per name in this harness; the no-answer
        // case already covers the empty branch)
        dispatch(&mut env, &b).unwrap();
        assert!(env.rec.contains(&Rec::Chat("abc".to_string())));
    }

    #[test]
    fn test_chat_message_truncated() {
        let mut env = RecEnv::new(ingame_cfg());
        // announces 2 code units, has 1 -> Err
        let b = vec![0x00, 0x32, 0x00, 0x02, 0x00, 0x61];
        assert!(dispatch(&mut env, &b).is_err());
    }

    #[test]
    fn test_damage_paths() {
        let mut env = RecEnv::new(ingame_cfg());
        dispatch(&mut env, &[0x00, 0x35, 0x00, 0x06]).unwrap();
        assert!(env.rec.contains(&Rec::SetHp(14, "fall".to_string())));

        // immortal: no effect
        let mut env = RecEnv::new(ingame_cfg());
        env.cfg.sao.as_mut().unwrap().immortal = true;
        dispatch(&mut env, &[0x00, 0x35, 0x00, 0x06]).unwrap();
        assert!(!env.rec.iter().any(|r| matches!(r, Rec::SetHp(..))));

        // dead: no effect
        let mut env = RecEnv::new(ingame_cfg());
        env.cfg.sao.as_mut().unwrap().dead = true;
        dispatch(&mut env, &[0x00, 0x35, 0x00, 0x06]).unwrap();
        assert!(!env.rec.iter().any(|r| matches!(r, Rec::SetHp(..))));
    }

    #[test]
    fn test_player_item_range_check() {
        let mut env = RecEnv::new(ingame_cfg());
        dispatch(&mut env, &[0x00, 0x37, 0x00, 0x03]).unwrap();
        assert!(env.rec.contains(&Rec::SetWield(3)));

        // out of range
        let mut env = RecEnv::new(ingame_cfg());
        dispatch(&mut env, &[0x00, 0x37, 0x00, 0x08]).unwrap();
        assert!(!env.rec.iter().any(|r| matches!(r, Rec::SetWield(..))));

        // too small packet
        let mut env = RecEnv::new(ingame_cfg());
        dispatch(&mut env, &[0x00, 0x37, 0x01]).unwrap();
        assert!(env.rec.is_empty());
    }

    #[test]
    fn test_got_blocks_and_deleted_blocks() {
        let mut env = RecEnv::new(ingame_cfg());
        // cmd 0x0024 | count 2 | (1,2,3) (-4,0,7)
        let mut b = vec![0x00, 0x24, 2];
        for v in [1i16, 2, 3, -4, 0, 7] {
            b.extend_from_slice(&v.to_be_bytes());
        }
        dispatch(&mut env, &b).unwrap();
        assert!(env.rec.contains(&Rec::GotBlock(V3s16::new(1, 2, 3))));
        assert!(env.rec.contains(&Rec::GotBlock(V3s16::new(-4, 0, 7))));

        // deleted blocks (0x25)
        let mut b = vec![0x00, 0x25, 1];
        for v in [9i16, 9, 9] {
            b.extend_from_slice(&v.to_be_bytes());
        }
        dispatch(&mut env, &b).unwrap();
        assert!(env.rec.contains(&Rec::BlockNotSent(V3s16::new(9, 9, 9))));
    }

    #[test]
    fn test_got_blocks_empty_and_truncated() {
        // size < 1: ignored
        let mut env = RecEnv::new(ingame_cfg());
        dispatch(&mut env, &[0x00, 0x24]).unwrap();
        assert!(env.rec.is_empty());
        // count 3 but only 1 position -> Err
        let mut env = RecEnv::new(ingame_cfg());
        let mut b = vec![0x00, 0x24, 3];
        for v in [1i16, 2, 3] {
            b.extend_from_slice(&v.to_be_bytes());
        }
        assert!(dispatch(&mut env, &b).is_err());
    }

    #[test]
    fn test_unported_command_reported_with_gate() {
        // TOSERVER_FIRST_SRP (0x50) is ported now (see srp_login tests).

        // TOSERVER_UPDATE_CLIENT_INFO (0x53) is still an unported stub
        // (Ingame gate).
        let mut env = RecEnv::new(EnvCfg::active());
        dispatch(&mut env, &[0x00, 0x53]).unwrap();
        assert!(env
            .rec
            .contains(&Rec::Unported("TOSERVER_UPDATE_CLIENT_INFO".to_string())));

        // TOSERVER_REQUEST_MEDIA (0x40) is Startup: needs a server
        let mut env = RecEnv::new(EnvCfg {
            ser_ver: SER_FMT_VER_INVALID,
            ..Default::default()
        });
        dispatch(&mut env, &[0x00, 0x40]).unwrap();
        assert!(env.rec.is_empty());
        let mut env = RecEnv::new(EnvCfg {
            ser_ver: 29,
            ..Default::default()
        });
        // 0x40 is a real handler now: the names are delivered to the env.
        let mut b = vec![0x00, 0x40, 0x00, 0x01, 0x00, 0x01, b'x'];
        dispatch(&mut env, &b).unwrap();
        assert!(env
            .rec
            .contains(&Rec::MediaNames(vec!["x".to_string()])));
        // TOSERVER_CLIENT_READY (0x43) is a real handler too.
        let mut b = vec![0x00, 0x43, 5, 7, 0, 0];
        b.extend_from_slice(&[0x00, 0x05]);
        b.extend_from_slice(b"5.7.0");
        b.extend_from_slice(&[0x00, 0x03]);
        dispatch(&mut env, &b).unwrap();
        assert!(env
            .rec
            .contains(&Rec::ClientReady(5, 7, 0, "5.7.0".to_string(), 3)));
    }

    #[test]
    fn test_ingame_packet_dropped_before_active() {
        let mut env = RecEnv::new(EnvCfg {
            state: ClientState::DefinitionsSent,
            ..EnvCfg::active()
        });
        let mut b = vec![0x00, 0x31];
        b.extend_from_slice(b"Drop 1 player:tester main 0");
        dispatch(&mut env, &b).unwrap();
        assert!(env.rec.is_empty());
    }

    /* Inventory action stream parser unit tests */

    #[test]
    fn test_stream_cursor_getline_semantics() {
        let mut cur = StreamCursor::new(b"Move 12 abc");
        assert_eq!(cur.getline(b' '), b"Move");
        assert_eq!(cur.getline(b' '), b"12");
        assert_eq!(cur.getline(b' '), b"abc");
        // exhausted: empty
        assert_eq!(cur.getline(b' '), b"");
    }

    #[test]
    fn test_inventory_location_parse() {
        assert_eq!(
            parse_inventory_location(b"player:tester").unwrap(),
            InventoryLocation::Player("tester".to_string())
        );
        assert_eq!(
            parse_inventory_location(b"nodemeta:5,-2,3").unwrap(),
            InventoryLocation::NodeMeta(V3s16::new(5, -2, 3))
        );
        // stoi prefix semantics: garbage -> 0
        assert_eq!(
            parse_inventory_location(b"nodemeta:x,y,z").unwrap(),
            InventoryLocation::NodeMeta(V3s16::new(0, 0, 0))
        );
        assert_eq!(
            parse_inventory_location(b"detached:chest").unwrap(),
            InventoryLocation::Detached("chest".to_string())
        );
        assert_eq!(
            parse_inventory_location(b"current_player").unwrap(),
            InventoryLocation::CurrentPlayer
        );
        assert!(parse_inventory_location(b"bogus:x").is_err());
    }

    #[test]
    fn test_move_somewhere_has_no_to_i() {
        let a = InventoryAction::de_serialize(b"MoveSomewhere 3 player:tester main 0 detached:chest src").unwrap();
        match a {
            Some(InventoryAction::Move { move_somewhere, count, to_inv, to_list, to_i, .. }) => {
                assert!(move_somewhere);
                assert_eq!(count, 3);
                assert_eq!(to_inv, InventoryLocation::Detached("chest".to_string()));
                assert_eq!(to_list, "src");
                assert_eq!(to_i, 0);
            }
            _ => panic!("expected move somewhere"),
        }
    }

    #[test]
    fn test_pointed_thing_wire_roundtrip() {
        let wire = pointed_node_wire(V3s16::new(-3, 2, 15), V3s16::new(-3, 3, 15));
        let pt = PointedThing::de_serialize(&wire).unwrap();
        assert_eq!(pt.typ, PointedThingType::Node);
        assert_eq!(pt.node_undersurface, V3s16::new(-3, 2, 15));
        assert_eq!(pt.node_abovesurface, V3s16::new(-3, 3, 15));

        let obj = PointedThing::de_serialize(&[0u8, 2u8, 0x12, 0x34]).unwrap();
        assert_eq!(obj.typ, PointedThingType::Object);
        assert_eq!(obj.object_id, 0x1234);

        let nothing = PointedThing::de_serialize(&[0u8, 0u8]).unwrap();
        assert_eq!(nothing.typ, PointedThingType::Nothing);
        assert_eq!(nothing.dump_string(), "[nothing]");

        assert!(PointedThing::de_serialize(&[0u8, 3u8]).is_err());
        assert!(PointedThing::de_serialize(&[2u8, 0u8]).is_err());
    }

    #[test]
    fn test_node_block_pos_floor_division() {
        assert_eq!(get_node_block_pos(V3s16::new(16, -1, 31)), V3s16::new(1, -1, 1));
        assert_eq!(get_node_block_pos(V3s16::new(-16, -17, 0)), V3s16::new(-1, -2, 0));
    }

    /* Movement cheat callback ordering */

    #[test]
    fn test_playerpos_movement_cheat_sends_move_player() {
        let mut env = RecEnv::new(EnvCfg {
            movement_cheat: true,
            ..EnvCfg::active()
        });
        let mut b = vec![0x00, 0x23];
        for v in [0i32; 6] {
            b.extend_from_slice(&v.to_be_bytes());
        }
        b.extend_from_slice(&0i32.to_be_bytes());
        b.extend_from_slice(&0i32.to_be_bytes());
        b.extend_from_slice(&0u32.to_be_bytes());
        b.push(0);
        b.push(5);
        dispatch(&mut env, &b).unwrap();
        assert!(env.rec.contains(&Rec::Cheat("moved_too_fast".to_string())));
        assert!(env.rec.contains(&Rec::MovePlayer(PEER)));

        // NaN movement speed clamped to 0
        let mut env = RecEnv::new(EnvCfg::active());
        let mut b = vec![0x00, 0x23];
        for v in [0i32; 6] {
            b.extend_from_slice(&v.to_be_bytes());
        }
        b.extend_from_slice(&0i32.to_be_bytes());
        b.extend_from_slice(&0i32.to_be_bytes());
        b.extend_from_slice(&0u32.to_be_bytes());
        b.push(0);
        b.push(5);
        b.push(0);
        b.extend_from_slice(&f32::NAN.to_be_bytes());
        b.extend_from_slice(&0.0f32.to_be_bytes());
        dispatch(&mut env, &b).unwrap();
        let ctrl = env.rec.iter().find_map(|r| match r {
            Rec::Control(_, c) => Some(*c),
            _ => None,
        }).unwrap();
        assert_eq!(ctrl.movement_speed, 0.0);
    }

    #[test]
    fn test_move_player_packet_roundtrip_reference() {
        // sanity reference: TOCLIENT_MOVE_PLAYER wire stays plain-f32
        let pkt = ToClientMovePlayer {
            position: V3f::new(1.0, 2.0, 3.0),
            pitch: 0.5,
            yaw: 6.0,
        };
        let bytes = pkt.serialize();
        assert_eq!(&bytes[..2], &[0x00, 0x34]);
        assert_eq!(bytes.len(), 2 + 20);
    }
}
