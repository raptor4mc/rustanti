// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2015 nerzhul, Loic Blot <loic.blot@unix-experience.fr>
//
// Rust port of upstream `src/network/clientpackethandler.cpp`: the
// `toClientCommandTable` opcode match table (clientopcodes.cpp) and the
// per-packet argument parsing of the TOCLIENT_* handlers. All game effects
// (client environment updates, events, sound/map/inventory application) are
// delegated to the [`ClientPacketSink`] trait — the same parse-only pattern
// as [`crate::serverhandler::ServerPacketHandlerEnv`].
//
// Also ports the wire formats these handlers read on the fly:
// - `deserializeString16Array` (util/serialize.cpp) — TOCLIENT_ANNOUNCE_MEDIA
// - `decompressZlib` / `decompressZstd` (serialization.cpp) — item/node def
//   bulk receive and media
// - `ChatMessage` wide (u16 code unit) strings (chatmessage.{h,cpp})
// - `blockpos_over_max_limit` (mapblock.h)
// - `ParticleParameters` / `ParticleSpawnerParameters` / `TileAnimationParams`
//   (particles.{h,cpp}, tileanimation.{h,cpp}) — parse core
//
// Omissions (fields parsed but ignored, or tails left unparsed — the byte
// offsets of any remaining bytes are exposed so callers can see them):
// - TOCLIENT_SPAWN_PARTICLE / TOCLIENT_ADD_PARTICLESPAWNER: the trailing
//   `ServerParticleTexture::deSerialize` tail (texture flags / tweened alpha
//   + scale / texpool / attractors / drag-jitter-bounce of the spawner) is
//   left in `trailing`; the version-quirk cores (<42 legacy ranges, biases,
//   node params) are parsed.
// - TOCLIENT_NODEDEF / TOCLIENT_ITEMDEF: the decompressed blob is handed to
//   the sink verbatim (nodedef/itemdef deserialization is out of scope).

use crate::serverhandler::{AccessDeniedCode, AuthMechanism};
use crate::serverpackets::{
    NetworkPacket, PacketError, PacketResult, ToClientAuthAccept, ToClientHello, ToClientMovePlayer,
};
use luanti_util::base64::base64_decode;
use luanti_util::serialize::{read_v2f32, read_v2s32};
use luanti_util::string::wide_to_utf8;
use luanti_util::vector::{V2f, V3f, V3s16};

/* Constants (networkprotocol.h, serialization.h, chatmessage.h, constants.h) */

pub const LATEST_PROTOCOL_VERSION: u16 = 55;
/// Protocol version at which zstd replaces zlib for bulk definitions / media.
pub const PROTOCOL_VERSION_48: u16 = 48;
/// Protocol versions gating the hud size / sky v2 formats.
pub const PROTOCOL_VERSION_52: u16 = 52;
pub const PROTOCOL_VERSION_39: u16 = 39;
pub const SER_FMT_VER_HIGHEST_READ: u8 = 29;
pub const SER_FMT_VER_LOWEST_READ: u8 = 0;
pub const CHATMESSAGE_TYPE_RAW: u8 = 0;
pub const CHATMESSAGE_TYPE_NORMAL: u8 = 1;
pub const CHATMESSAGE_TYPE_ANNOUNCE: u8 = 2;
pub const CHATMESSAGE_TYPE_SYSTEM: u8 = 3;
pub const CHATMESSAGE_TYPE_MAX: u8 = 4;
/// `MAX_MAP_GENERATION_LIMIT / MAP_BLOCKSIZE` (constants.h, mapblock.h)
const MAX_LIMIT_BP: i16 = 31007 / 16;
/// sha1 raw length used by TOCLIENT_ANNOUNCE_MEDIA
pub const SHA1_LEN: usize = 20;

pub const TOCLIENT_HELLO: u16 = 0x02;
pub const TOCLIENT_AUTH_ACCEPT: u16 = 0x03;
pub const TOCLIENT_ACCEPT_SUDO_MODE: u16 = 0x04;
pub const TOCLIENT_DENY_SUDO_MODE: u16 = 0x05;
pub const TOCLIENT_ACCESS_DENIED: u16 = 0x0A;
pub const TOCLIENT_BLOCKDATA: u16 = 0x20;
pub const TOCLIENT_INVENTORY: u16 = 0x27;
pub const TOCLIENT_CHAT_MESSAGE: u16 = 0x2F;
pub const TOCLIENT_MOVE_PLAYER: u16 = 0x34;
pub const TOCLIENT_ACCESS_DENIED_LEGACY: u16 = 0x35;
pub const TOCLIENT_DEATHSCREEN_LEGACY: u16 = 0x37;
pub const TOCLIENT_MEDIA: u16 = 0x38;
pub const TOCLIENT_NODEDEF: u16 = 0x3a;
pub const TOCLIENT_ANNOUNCE_MEDIA: u16 = 0x3c;
pub const TOCLIENT_ITEMDEF: u16 = 0x3d;
pub const TOCLIENT_PLAY_SOUND: u16 = 0x3f;
pub const TOCLIENT_SHOW_FORMSPEC: u16 = 0x44;
pub const TOCLIENT_SPAWN_PARTICLE: u16 = 0x46;
pub const TOCLIENT_ADD_PARTICLESPAWNER: u16 = 0x47;
pub const TOCLIENT_HUDADD: u16 = 0x49;
pub const TOCLIENT_HUDRM: u16 = 0x4a;
pub const TOCLIENT_SET_SKY: u16 = 0x4f;
pub const TOCLIENT_CLOUD_PARAMS: u16 = 0x54;
pub const TOCLIENT_SET_SUN: u16 = 0x5a;
pub const TOCLIENT_SET_MOON: u16 = 0x5b;
pub const TOCLIENT_SET_STARS: u16 = 0x5c;
pub const TOCLIENT_SRP_BYTES_S_B: u16 = 0x60;

/// `SoundLocation` (client/sound.h ordering: Local, Position, Object)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SoundLocation {
    Local = 0,
    Position,
    Object,
}

/* Access denied (accessDeniedStrings + reason mapping quirks) */

/// Result of `Client::handleCommand_AccessDenied` (+ legacy variant).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccessDeniedInfo {
    /// `None` for the legacy wide-string variant.
    pub deny_code: Option<u8>,
    /// `m_access_denied_reason` after mapping (empty string is preserved
    /// only for `SERVER_ACCESSDENIED_CUSTOM_STRING` without payload).
    pub reason: String,
    /// `m_access_denied_reconnect` (always true for TOO_MANY_USERS).
    pub reconnect: bool,
}

/// `accessDeniedStrings[SERVER_ACCESSDENIED_MAX]` (gettext markers dropped).
pub fn access_denied_string(code: u8) -> Option<&'static str> {
    match code {
        0 => Some("Invalid password"),
        1 => Some("Your client sent something the server didn't expect.  Try reconnecting or updating your client."),
        2 => Some("The server is running in singleplayer mode.  You cannot connect."),
        3 => Some("Your client's version is not supported.\nPlease contact the server administrator."),
        4 => Some("Player name contains disallowed characters"),
        5 => Some("Player name not allowed"),
        6 => Some("Too many users"),
        7 => Some("Empty passwords are disallowed.  Set a password and try again."),
        8 => Some("Another client is connected with this name.  If your client closed unexpectedly, try again in a minute."),
        9 => Some("Internal server error"),
        10 => Some(""), // SERVER_ACCESSDENIED_CUSTOM_STRING
        11 => Some("Server shutting down"),
        12 => Some("The server has experienced an internal error.  You will now be disconnected."),
        _ => None,
    }
}

/* Chat (chatmessage.{h,cpp} wire form) */

/// `ChatMessage` as received on the wire. `sender`/`message` are u16
/// code-unit wstrings (`operator>>(std::wstring)`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatMessageWire {
    pub message_type: u8,
    pub sender: Vec<u16>,
    pub message: Vec<u16>,
    pub timestamp: u64,
}

impl ChatMessageWire {
    pub fn sender_utf8(&self) -> String {
        wide_to_utf8(&self.sender.iter().map(|&c| c as u32).collect::<Vec<u32>>())
    }
    pub fn message_utf8(&self) -> String {
        wide_to_utf8(&self.message.iter().map(|&c| c as u32).collect::<Vec<u32>>())
    }
}

/* Media */

/// One announced media file: name + raw (20-byte) sha1.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaFileAnnounce {
    pub name: Vec<u8>,
    pub sha1_raw: Vec<u8>,
}

/// One file bunch of TOCLIENT_MEDIA.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaFileData {
    pub name: Vec<u8>,
    pub data: Vec<u8>,
}

/* Sound */

/// Parsed TOCLIENT_PLAY_SOUND (`SoundSpec` + the positional fields).
#[derive(Debug, Clone, PartialEq)]
pub struct PlaySoundParams {
    pub server_id: i32,
    pub name: Vec<u8>,
    pub gain: f32,
    pub location: u8,
    /// Position in BS-space (upstream divides by BS after parsing).
    pub pos: V3f,
    pub object_id: u16,
    pub loop_: bool,
    pub fade: f32,
    pub pitch: f32,
    /// >= 5.2.0-dev
    pub ephemeral: bool,
    /// >= 5.8.0-dev
    pub start_time: f32,
}

impl PlaySoundParams {
    /// SoundLocation from the raw byte (`None` = unknown, upstream removes
    /// the sound again immediately).
    pub fn location_kind(&self) -> Option<SoundLocation> {
        match self.location {
            0 => Some(SoundLocation::Local),
            1 => Some(SoundLocation::Position),
            2 => Some(SoundLocation::Object),
            _ => None,
        }
    }
}

/* HUD */

/// Parsed TOCLIENT_HUDADD (`ClientEventHudAdd` fields).
#[derive(Debug, Clone, PartialEq)]
pub struct HudAddParams {
    pub server_id: u32,
    pub type_: u8,
    pub pos: V2f,
    pub name: Vec<u8>,
    pub scale: V2f,
    pub text: Vec<u8>,
    pub number: u32,
    pub item: u32,
    pub dir: u32,
    pub align: V2f,
    pub offset: V2f,
    pub world_pos: V3f,
    pub size: V2f,
    pub z_index: i16,
    pub text2: Vec<u8>,
    pub style: u32,
    /// `flags % 2` — upstream stores `hideable` only.
    pub hideable: u8,
}

/* Sky / celestial bodies / clouds (skyparams.h) */

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct SkyColor {
    pub day_sky: u32,
    pub day_horizon: u32,
    pub dawn_sky: u32,
    pub dawn_horizon: u32,
    pub night_sky: u32,
    pub night_horizon: u32,
    pub indoors: u32,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct SkyboxParams {
    pub bgcolor: u32,
    pub type_: Vec<u8>,
    pub clouds: bool,
    pub sky_color: SkyColor,
    pub body_orbit_tilt: f32,
    pub fog_sun_tint: u32,
    pub fog_moon_tint: u32,
    pub fog_tint_type: Vec<u8>,
    pub fog_distance: f32,
    pub fog_start: f32,
    pub fog_color: u32,
    pub auto_dim_skybox: bool,
    pub textures: Vec<Vec<u8>>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct SunParams {
    pub visible: bool,
    pub texture: Vec<u8>,
    pub tonemap: Vec<u8>,
    pub sunrise: Vec<u8>,
    pub sunrise_visible: bool,
    pub scale: f32,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct MoonParams {
    pub visible: bool,
    pub texture: Vec<u8>,
    pub tonemap: Vec<u8>,
    pub scale: f32,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct StarParams {
    pub visible: bool,
    pub count: u32,
    pub starcolor: u32,
    pub scale: f32,
    pub day_opacity: f32,
    pub star_seed: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct CloudParams {
    pub density: f32,
    pub color_bright: u32,
    pub color_ambient: u32,
    pub color_shadow: u32,
    pub height: f32,
    pub thickness: f32,
    pub speed: V2f,
}

/// `SkyboxDefaults` (skyparams.h) — needed by the protocol < 39 legacy
/// TOCLIENT_SET_SKY path which fabricates sun/moon/star params.
pub mod skybox_defaults {
    use super::*;

    pub fn sun_defaults() -> SunParams {
        SunParams {
            visible: true,
            texture: b"sun.png".to_vec(),
            tonemap: b"sun_tonemap.png".to_vec(),
            sunrise: b"sunrisebg.png".to_vec(),
            sunrise_visible: true,
            scale: 1.0,
        }
    }
    pub fn moon_defaults() -> MoonParams {
        MoonParams {
            visible: true,
            texture: b"moon.png".to_vec(),
            tonemap: b"moon_tonemap.png".to_vec(),
            scale: 1.0,
        }
    }
    pub fn star_defaults() -> StarParams {
        StarParams {
            visible: true,
            count: 1000,
            starcolor: 0x69EBEBFF, // SColor(105, 235, 235, 255)
            scale: 1.0,
            day_opacity: 0.0,
            star_seed: 0,
        }
    }
    pub fn sky_color_defaults() -> SkyColor {
        SkyColor {
            day_horizon: 0xFF90D3F6, // SColor(255, 144, 211, 246)
            indoors: 0xFF646464,     // SColor(255, 100, 100, 100)
            dawn_horizon: 0xFFBAC1F0, // SColor(255, 186, 193, 240)
            night_horizon: 0xFF4090FF, // SColor(255, 64, 144, 255)
            day_sky: 0xFF61B5F5,     // SColor(255, 97, 181, 245)
            dawn_sky: 0xFFB4BAFA,    // SColor(255, 180, 186, 250)
            night_sky: 0xFF006BFF,   // SColor(255, 0, 107, 255)
        }
    }
}

/* Particles (particles.{h,cpp}, tileanimation.{h,cpp}) */

/// `RangedParameter<T>` (min, max, bias)
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct RangeF32 {
    pub min: f32,
    pub max: f32,
    pub bias: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct RangeV3f {
    pub min: V3f,
    pub max: V3f,
    pub bias: f32,
}

/// `TileAnimationParams` (wire: u8 type, then per-type payload; unknown
/// types reset to TAT_NONE like upstream).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct TileAnimationParams {
    pub type_: u8,
    pub vertical_frames_aspect_w: u16,
    pub vertical_frames_aspect_h: u16,
    pub vertical_frames_length: f32,
    pub sheet_2d_frames_w: u8,
    pub sheet_2d_frames_h: u8,
    pub sheet_2d_frame_length: f32,
}

pub const TAT_NONE: u8 = 0;
pub const TAT_VERTICAL_FRAMES: u8 = 1;
pub const TAT_SHEET_2D: u8 = 2;

/// `ParticleParameters` (spawn core; trailing texture-property tail left in
/// `trailing`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ParticleParams {
    pub pos: V3f,
    pub vel: V3f,
    pub acc: V3f,
    pub expirationtime: f32,
    pub size: f32,
    pub collisiondetection: bool,
    pub texture: Vec<u8>,
    pub vertical: bool,
    pub collision_removal: bool,
    pub animation: TileAnimationParams,
    pub glow: u8,
    pub object_collision: bool,
    pub node_param0: u16,
    pub node_param2: u8,
    pub node_tile: u8,
    /// bytes of the unparsed >= 5.6.0-dev tail
    pub trailing: usize,
}

/// `ParticleSpawnerParameters` parse core (amount .. node params / legacy
/// biases + end values); texture properties, drag/jitter/bounce, attractors
/// and the texpool are left in `trailing`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ParticleSpawnerParams {
    pub amount: u16,
    pub time: f32,
    pub pos: RangeV3f,
    pub vel: RangeV3f,
    pub acc: RangeV3f,
    pub exptime: RangeF32,
    pub size: RangeF32,
    pub collisiondetection: bool,
    pub texture: Vec<u8>,
    pub vertical: bool,
    pub collision_removal: bool,
    pub animation: TileAnimationParams,
    pub glow: u8,
    pub object_collision: bool,
    pub node_param0: u16,
    pub node_param2: u8,
    pub node_tile: u8,
    /// bytes of the unparsed tail (texture properties, texpool, ...)
    pub trailing: usize,
}

/* Low-level read helpers (mirroring NetworkPacket operator>>) */

/// `operator>>(std::wstring)`: u16 length + u16 BE code units.
fn get_wstring(pkt: &mut NetworkPacket) -> PacketResult<Vec<u16>> {
    let str_len = pkt.get_u16()?;
    let mut out = Vec::with_capacity(str_len as usize);
    for _ in 0..str_len {
        out.push(pkt.get_u16()?);
    }
    Ok(out)
}

fn get_v2f(pkt: &mut NetworkPacket) -> PacketResult<V2f> {
    let b = pkt.get_raw_string(8)?;
    Ok(read_v2f32(&b))
}

fn get_v2s32(pkt: &mut NetworkPacket) -> PacketResult<luanti_util::vector::V2s32> {
    let b = pkt.get_raw_string(8)?;
    Ok(read_v2s32(&b))
}

fn string_lossy(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

fn trim_ascii(s: &str) -> &str {
    s.trim()
}

/// `decompressZlib` (serialization.cpp): zlib-wrapped inflate.
pub fn decompress_zlib(data: &[u8]) -> PacketResult<Vec<u8>> {
    use flate2::read::ZlibDecoder;
    use std::io::Read;

    let mut decoder = ZlibDecoder::new(data);
    let mut out = Vec::new();
    decoder
        .read_to_end(&mut out)
        .map_err(|e| PacketError(format!("decompressZlib: {e}")))?;
    if out.len() > (1 << 30) {
        return Err(PacketError("decompressZlib: too much output".into()));
    }
    Ok(out)
}

/// `decompressZstd`
pub fn decompress_zstd(data: &[u8]) -> PacketResult<Vec<u8>> {
    zstd::decode_all(std::io::Cursor::new(data))
        .map_err(|e| PacketError(format!("decompressZstd: {e}")))
}

/// Bulk definition / media decompression: zstd from protocol 48 on,
/// zlib before (`Client::handleCommand_ItemDef` / `NodeDef` / `Media`).
pub fn decompress_bulk(data: &[u8], proto_ver: u16) -> PacketResult<Vec<u8>> {
    if proto_ver >= PROTOCOL_VERSION_48 {
        decompress_zstd(data)
    } else {
        decompress_zlib(data)
    }
}

/// `deserializeString16Array` (util/serialize.cpp): u32 count then
/// (u16 size + bytes) entries.
fn deserialize_string16_array(data: &[u8]) -> PacketResult<Vec<Vec<u8>>> {
    use luanti_util::serialize::{read_u16, read_u32};
    if data.len() < 4 {
        return Err(PacketError("deserializeString16Array: count not read".into()));
    }
    let count = read_u32(data);
    let mut off = 4usize;
    let mut out = Vec::with_capacity(count as usize);
    for _ in 0..count {
        if data.len() < off + 2 {
            return Err(PacketError("deserializeString16Array: size not read".into()));
        }
        let size = read_u16(&data[off..]) as usize;
        off += 2;
        if data.len() < off + size {
            return Err(PacketError("deserializeString16Array: truncated".into()));
        }
        out.push(data[off..off + size].to_vec());
        off += size;
    }
    Ok(out)
}

fn read_f32_range(pkt: &mut NetworkPacket) -> PacketResult<RangeF32> {
    Ok(RangeF32 {
        min: pkt.get_f32()?,
        max: pkt.get_f32()?,
        bias: pkt.get_f32()?,
    })
}

fn read_v3f_range(pkt: &mut NetworkPacket) -> PacketResult<RangeV3f> {
    Ok(RangeV3f {
        min: pkt.get_v3f32()?,
        max: pkt.get_v3f32()?,
        bias: pkt.get_f32()?,
    })
}

/// `TileAnimationParams::deSerialize`
fn read_tile_animation(pkt: &mut NetworkPacket, proto_ver: u16) -> PacketResult<TileAnimationParams> {
    let _ = proto_ver;
    let mut a = TileAnimationParams::default();
    a.type_ = pkt.get_u8()?;
    match a.type_ {
        TAT_VERTICAL_FRAMES => {
            a.vertical_frames_aspect_w = pkt.get_u16()?;
            a.vertical_frames_aspect_h = pkt.get_u16()?;
            a.vertical_frames_length = pkt.get_f32()?;
        }
        TAT_SHEET_2D => {
            a.sheet_2d_frames_w = pkt.get_u8()?;
            a.sheet_2d_frames_h = pkt.get_u8()?;
            a.sheet_2d_frame_length = pkt.get_f32()?;
        }
        _ => a.type_ = TAT_NONE,
    }
    Ok(a)
}

fn read_particle_core(pkt: &mut NetworkPacket, proto_ver: u16) -> PacketResult<ParticleParams> {
    let mut p = ParticleParams::default();
    p.pos = pkt.get_v3f32()?;
    p.vel = pkt.get_v3f32()?;
    p.acc = pkt.get_v3f32()?;
    p.expirationtime = pkt.get_f32()?;
    p.size = pkt.get_f32()?;
    p.collisiondetection = pkt.get_bool()?;
    let tex_len = pkt.get_u32()?;
    p.texture = pkt.get_raw_string(tex_len)?;
    p.vertical = pkt.get_bool()?;
    p.collision_removal = pkt.get_bool()?;
    p.animation = read_tile_animation(pkt, proto_ver)?;
    p.glow = pkt.get_u8()?;
    p.object_collision = pkt.get_bool()?;

    if !pkt.has_remaining_bytes() {
        return Ok(p);
    }
    // >= 5.3.0-dev
    p.node_param0 = pkt.get_u16()?;
    p.node_param2 = pkt.get_u8()?;
    p.node_tile = pkt.get_u8()?;
    p.trailing = (pkt.get_size() as usize).saturating_sub(pkt.get_offset() as usize);
    Ok(p)
}

/* ClientPacketSink — effect delegation interface */

/// Client state queries/effects the TOCLIENT_* handlers need
/// (`Client::` fields in clientpackethandler.cpp).
pub trait ClientPacketSink {
    // --- client state ---
    /// `m_proto_ver` (LATEST_PROTOCOL_VERSION when unset, like upstream).
    fn net_proto_version(&self) -> u16 {
        LATEST_PROTOCOL_VERSION
    }
    /// `m_chosen_auth_mech`
    fn chosen_auth_mech(&self) -> u32 {
        AuthMechanism::NONE.bits()
    }
    /// `m_allow_login_or_register` — `Some(mode)` restricts; the value is
    /// `0 = Login, 1 = Register, 2 = Any` (`ELoginRegister`).
    fn allow_login_or_register(&self) -> u8 {
        2
    }
    /// `gettext_get_lang_code()`
    fn lang_code(&self) -> String {
        String::new()
    }

    // --- effects ---
    fn warn(&mut self, _message: &str) {}
    /// `handleCommand_Deprecated`
    fn deprecated_command(&mut self, _command: u16) {}
    /// `m_con->Disconnect()`
    fn disconnect(&mut self) {}
    /// `startAuth(mech)` (AuthMechanism bits)
    fn start_auth(&mut self, _mech: u32) {}
    /// the TOSERVER_INIT2 reply sent from AuthAccept
    fn send_init2(&mut self, _lang: &str) {}
    /// `m_state = LC_Init`
    fn set_state_lc_init(&mut self) {}

    // --- parsed packets ---
    fn hello(&mut self, _pkt: &ToClientHello) {}
    fn auth_accept(&mut self, _pkt: &ToClientAuthAccept) {}
    fn accept_sudo_mode(&mut self, _sudo_auth_mechs: u32) {}
    fn deny_sudo_mode(&mut self) {}
    fn access_denied(&mut self, _info: &AccessDeniedInfo) {}
    fn srp_bytes_s_b(&mut self, _salt: &[u8], _bytes_b: &[u8]) {}
    fn block_data(&mut self, _pos: V3s16, _mapblock: &[u8]) {}
    fn inventory(&mut self, _inventory: &[u8], _skip_wield_anim: bool) {}
    fn chat_message(&mut self, _msg: &ChatMessageWire) {}
    fn move_player(&mut self, _pkt: &ToClientMovePlayer) {}
    fn deathscreen_legacy(&mut self) {}
    fn node_def(&mut self, _decompressed: &[u8]) {}
    fn item_def(&mut self, _decompressed: &[u8]) {}
    fn announce_media(&mut self, _files: &[MediaFileAnnounce], _remote_servers: &[String]) {}
    fn media(
        &mut self,
        _num_bunches: u16,
        _bunch_i: u16,
        _files: &[MediaFileData],
    ) {
    }
    fn show_formspec(&mut self, _formspec: &[u8], _formname: &[u8]) {}
    fn play_sound(&mut self, _spec: &PlaySoundParams) {}
    fn hud_add(&mut self, _hud: &HudAddParams) {}
    fn hud_remove(&mut self, _server_id: u32) {}
    fn set_sky(&mut self, _sky: &SkyboxParams) {}
    fn set_sun(&mut self, _sun: &SunParams) {}
    fn set_moon(&mut self, _moon: &MoonParams) {}
    fn set_stars(&mut self, _stars: &StarParams) {}
    fn cloud_params(&mut self, _params: &CloudParams) {}
    fn spawn_particle(&mut self, _particle: &ParticleParams) {}
    fn add_particle_spawner(
        &mut self,
        _params: &ParticleSpawnerParams,
        _server_id: u32,
        _attached_id: u16,
    ) {
    }
    fn delete_particle_spawner(&mut self, _server_id: u32) {}
}

/* Dispatch (Client::handleCommand opcode table) */

/// Parse the payload of one TOCLIENT_* packet and report it to the sink.
/// Unknown / deprecated opcodes are ignored like upstream (`ProcessData`
/// drops unknown commands; deprecated ones log). Parse errors are returned
/// (upstream lets the PacketError propagate).
pub fn handle_command<E: ClientPacketSink>(sink: &mut E, pkt: &NetworkPacket) -> PacketResult<()> {
    match pkt.get_command() {
        TOCLIENT_HELLO => handle_hello(sink, pkt),
        TOCLIENT_AUTH_ACCEPT => handle_auth_accept(sink, pkt),
        TOCLIENT_ACCEPT_SUDO_MODE => handle_accept_sudo_mode(sink, pkt),
        TOCLIENT_DENY_SUDO_MODE => handle_deny_sudo_mode(sink, pkt),
        TOCLIENT_ACCESS_DENIED => handle_access_denied(sink, pkt),
        TOCLIENT_BLOCKDATA => handle_block_data(sink, pkt),
        TOCLIENT_INVENTORY => handle_inventory(sink, pkt),
        TOCLIENT_CHAT_MESSAGE => handle_chat_message(sink, pkt),
        TOCLIENT_MOVE_PLAYER => handle_move_player(sink, pkt),
        TOCLIENT_ACCESS_DENIED_LEGACY => handle_access_denied_legacy(sink, pkt),
        TOCLIENT_DEATHSCREEN_LEGACY => handle_deathscreen_legacy(sink, pkt),
        TOCLIENT_MEDIA => handle_media(sink, pkt),
        TOCLIENT_NODEDEF => handle_nodedef(sink, pkt),
        TOCLIENT_ANNOUNCE_MEDIA => handle_announce_media(sink, pkt),
        TOCLIENT_ITEMDEF => handle_itemdef(sink, pkt),
        TOCLIENT_PLAY_SOUND => handle_play_sound(sink, pkt),
        TOCLIENT_SHOW_FORMSPEC => handle_show_formspec(sink, pkt),
        TOCLIENT_SPAWN_PARTICLE => handle_spawn_particle(sink, pkt),
        TOCLIENT_ADD_PARTICLESPAWNER => handle_add_particle_spawner(sink, pkt),
        TOCLIENT_HUDADD => handle_hudadd(sink, pkt),
        TOCLIENT_HUDRM => handle_hudrm(sink, pkt),
        TOCLIENT_SET_SKY => handle_set_sky(sink, pkt),
        TOCLIENT_CLOUD_PARAMS => handle_cloud_params(sink, pkt),
        TOCLIENT_SET_SUN => handle_set_sun(sink, pkt),
        TOCLIENT_SET_MOON => handle_set_moon(sink, pkt),
        TOCLIENT_SET_STARS => handle_set_stars(sink, pkt),
        TOCLIENT_SRP_BYTES_S_B => handle_srp_bytes_s_b(sink, pkt),
        _ => {
            sink.deprecated_command(pkt.get_command());
            Ok(())
        }
    }
}

/* Handlers (Client::handleCommand_*) */

fn handle_hello<E: ClientPacketSink>(sink: &mut E, pkt: &NetworkPacket) -> PacketResult<()> {
    if pkt.get_size() < 1 {
        return Ok(());
    }
    let hello = ToClientHello::deserialize(&pkt.old_forge_packet())?;

    // ser_ver_supported_read(serialization_ver). SER_FMT_VER_LOWEST_READ
    // is the u8 minimum, so the upstream lower bound is trivially true
    // and only the upper bound is checked (clippy
    // absurd_extreme_comparisons).
    let _ = SER_FMT_VER_LOWEST_READ;
    if hello.serialization_ver > SER_FMT_VER_HIGHEST_READ {
        sink.warn(&format!(
            "Client: TOCLIENT_HELLO: Server sent unsupported serialization_ver={}",
            hello.serialization_ver
        ));
        return Ok(());
    }
    sink.hello(&hello);

    // choseAuthMech(): FIRST_SRP > SRP > LEGACY_PASSWORD
    let mechs = AuthMechanism(hello.auth_mechs);
    let chosen = if (mechs.bits() & AuthMechanism::FIRST_SRP.bits()) != 0 {
        AuthMechanism::FIRST_SRP
    } else if (mechs.bits() & AuthMechanism::SRP.bits()) != 0 {
        AuthMechanism::SRP
    } else if (mechs.bits() & AuthMechanism::LEGACY_PASSWORD.bits()) != 0 {
        AuthMechanism::LEGACY_PASSWORD
    } else {
        AuthMechanism::NONE
    };

    if chosen.bits() == AuthMechanism::NONE.bits() {
        sink.access_denied(&AccessDeniedInfo {
            deny_code: None,
            reason: "Unknown".to_string(),
            reconnect: false,
        });
        sink.disconnect();
        return Ok(());
    }

    let is_register = chosen.bits() == AuthMechanism::FIRST_SRP.bits();
    let allow = sink.allow_login_or_register();
    // ELoginRegister::Any == 2
    if allow != 2 && allow != if is_register { 1 } else { 0 } {
        sink.access_denied(&AccessDeniedInfo {
            deny_code: None,
            reason: if allow == 0 {
                // ELoginRegister::Login
                "Name is not registered. To create an account on this server, click 'Register'"
                    .to_string()
            } else {
                "Name is taken. Please choose another name".to_string()
            },
            reconnect: false,
        });
        sink.disconnect();
        return Ok(());
    }
    sink.start_auth(chosen.bits());
    Ok(())
}

fn handle_auth_accept<E: ClientPacketSink>(sink: &mut E, pkt: &NetworkPacket) -> PacketResult<()> {
    let auth = ToClientAuthAccept::deserialize(&pkt.old_forge_packet())?;
    sink.auth_accept(&auth);
    // Reply TOCLIENT... err TOSERVER_INIT2 with the lang code
    sink.send_init2(&sink.lang_code());
    sink.set_state_lc_init();
    Ok(())
}

fn handle_accept_sudo_mode<E: ClientPacketSink>(
    sink: &mut E,
    pkt: &NetworkPacket,
) -> PacketResult<()> {
    let mut pkt = pkt.clone();
    let sudo_auth_mechs = pkt.get_u32()?;
    sink.accept_sudo_mode(sudo_auth_mechs);
    Ok(())
}

fn handle_deny_sudo_mode<E: ClientPacketSink>(sink: &mut E, _pkt: &NetworkPacket) -> PacketResult<()> {
    sink.deny_sudo_mode();
    Ok(())
}

fn handle_access_denied<E: ClientPacketSink>(
    sink: &mut E,
    pkt: &NetworkPacket,
) -> PacketResult<()> {
    if pkt.get_size() < 1 {
        return Ok(());
    }
    let mut pkt = pkt.clone();
    let deny_code = pkt.get_u8()?;

    // Reliably available since 5.10.0-dev
    let mut custom_reason: Vec<u8> = Vec::new();
    if pkt.has_remaining_bytes() {
        custom_reason = pkt.get_string16()?;
    }
    let mut reconnect = 0u8;
    if pkt.has_remaining_bytes() {
        reconnect = pkt.get_u8()?;
    }

    let mut reason = string_lossy(&custom_reason);
    if reason.is_empty() {
        reason = match access_denied_string(deny_code) {
            Some(s) if deny_code != AccessDeniedCode::CustomString as u8 => s.to_string(),
            Some(_) => String::new(), // custom string, no payload: stays empty
            None => "Unknown disconnect reason.".to_string(),
        };
    }

    let reconnect = if deny_code == AccessDeniedCode::TooManyUsers as u8 {
        true
    } else {
        reconnect & 1 != 0
    };
    sink.access_denied(&AccessDeniedInfo {
        deny_code: Some(deny_code),
        reason,
        reconnect,
    });
    Ok(())
}

fn handle_access_denied_legacy<E: ClientPacketSink>(
    sink: &mut E,
    pkt: &NetworkPacket,
) -> PacketResult<()> {
    // Servers older than 5.6 send a wide-string reason.
    if pkt.get_size() >= 2 {
        let mut pkt = pkt.clone();
        let wide_reason = get_wstring(&mut pkt)?;
        sink.access_denied(&AccessDeniedInfo {
            deny_code: None,
            reason: wide_to_utf8(&wide_reason.iter().map(|&c| c as u32).collect::<Vec<u32>>()),
            reconnect: false,
        });
    }
    Ok(())
}

fn handle_block_data<E: ClientPacketSink>(sink: &mut E, pkt: &NetworkPacket) -> PacketResult<()> {
    // Ignore too small packet
    if pkt.get_size() < 6 {
        return Ok(());
    }
    let mut pkt = pkt.clone();
    let pos = pkt.get_v3s16()?;

    // blockpos_over_max_limit
    if pos.x < -MAX_LIMIT_BP
        || pos.x > MAX_LIMIT_BP
        || pos.y < -MAX_LIMIT_BP
        || pos.y > MAX_LIMIT_BP
        || pos.z < -MAX_LIMIT_BP
        || pos.z > MAX_LIMIT_BP
    {
        sink.warn(&format!(
            "Client: Ignoring block data at invalid position {} {} {}",
            pos.x, pos.y, pos.z
        ));
        return Ok(());
    }

    let remaining = (pkt.get_size() as usize).saturating_sub(pkt.get_offset() as usize);
    let mapblock = pkt.get_raw_string(remaining as u32)?;
    sink.block_data(pos, &mapblock);
    Ok(())
}

fn handle_inventory<E: ClientPacketSink>(sink: &mut E, pkt: &NetworkPacket) -> PacketResult<()> {
    if pkt.get_size() < 1 {
        return Ok(());
    }
    let mut pkt = pkt.clone();
    if sink.net_proto_version() > 51 {
        let datastring = pkt.get_long_string()?;
        let skip_wield_anim = pkt.get_bool()?;
        sink.inventory(&datastring, skip_wield_anim);
    } else {
        let remaining = (pkt.get_size() as usize).saturating_sub(pkt.get_offset() as usize);
        let datastring = pkt.get_raw_string(remaining as u32)?;
        sink.inventory(&datastring, false);
    }
    Ok(())
}

fn handle_chat_message<E: ClientPacketSink>(sink: &mut E, pkt: &NetworkPacket) -> PacketResult<()> {
    let mut pkt = pkt.clone();
    let version = pkt.get_u8()?;
    let message_type = pkt.get_u8()?;

    if version != 1 || message_type >= CHATMESSAGE_TYPE_MAX {
        return Ok(());
    }

    let sender = get_wstring(&mut pkt)?;
    let message = get_wstring(&mut pkt)?;
    let timestamp = pkt.get_u64()?;

    sink.chat_message(&ChatMessageWire {
        message_type,
        sender,
        message,
        timestamp,
    });
    Ok(())
}

fn handle_move_player<E: ClientPacketSink>(sink: &mut E, pkt: &NetworkPacket) -> PacketResult<()> {
    let mp = ToClientMovePlayer::deserialize(&pkt.old_forge_packet())?;
    sink.move_player(&mp);
    Ok(())
}

fn handle_deathscreen_legacy<E: ClientPacketSink>(
    sink: &mut E,
    _pkt: &NetworkPacket,
) -> PacketResult<()> {
    sink.deathscreen_legacy();
    Ok(())
}

fn handle_nodedef<E: ClientPacketSink>(sink: &mut E, pkt: &NetworkPacket) -> PacketResult<()> {
    let mut pkt = pkt.clone();
    let compressed = pkt.get_long_string()?;
    let decompressed = decompress_bulk(&compressed, sink.net_proto_version())?;
    sink.node_def(&decompressed);
    Ok(())
}

fn handle_itemdef<E: ClientPacketSink>(sink: &mut E, pkt: &NetworkPacket) -> PacketResult<()> {
    let mut pkt = pkt.clone();
    let compressed = pkt.get_long_string()?;
    let decompressed = decompress_bulk(&compressed, sink.net_proto_version())?;
    sink.item_def(&decompressed);
    Ok(())
}

fn handle_announce_media<E: ClientPacketSink>(
    sink: &mut E,
    pkt: &NetworkPacket,
) -> PacketResult<()> {
    let mut pkt = pkt.clone();
    let mut files: Vec<MediaFileAnnounce> = Vec::new();

    if sink.net_proto_version() >= PROTOCOL_VERSION_48 {
        // compressed table of media names
        let compressed = pkt.get_long_string()?;
        let decompressed = decompress_zstd(&compressed)?;
        let names = deserialize_string16_array(&decompressed)?;

        // raw hash for each media file
        for name in names {
            let sha1_raw = pkt.get_raw_string(SHA1_LEN as u32)?;
            files.push(MediaFileAnnounce { name, sha1_raw });
        }
    } else {
        let num_files = pkt.get_u16()?;
        for _ in 0..num_files {
            let name = pkt.get_string16()?;
            let sha1_base64 = string_lossy(&pkt.get_string16()?);
            let sha1_raw = base64_decode(&sha1_base64);
            files.push(MediaFileAnnounce { name, sha1_raw });
        }
    }

    // Remote media servers (comma-separated string)
    let str_remote = string_lossy(&pkt.get_string16()?);
    let remote_servers: Vec<String> = luanti_util::string::str_split(&str_remote, ',')
        .into_iter()
        .map(|s| trim_ascii(&s).to_string())
        .filter(|s| !s.is_empty())
        .collect();

    sink.announce_media(&files, &remote_servers);
    Ok(())
}

fn handle_media<E: ClientPacketSink>(sink: &mut E, pkt: &NetworkPacket) -> PacketResult<()> {
    let mut pkt = pkt.clone();
    let num_bunches = pkt.get_u16()?;
    let bunch_i = pkt.get_u16()?;
    let num_files = pkt.get_u32()?;

    if num_files == 0 {
        return Ok(());
    }

    let mut files = Vec::with_capacity(num_files as usize);
    for _ in 0..num_files {
        let name = pkt.get_string16()?;
        let mut data = pkt.get_long_string()?;
        if sink.net_proto_version() >= PROTOCOL_VERSION_48 {
            data = decompress_zstd(&data)?;
        }
        files.push(MediaFileData { name, data });
    }

    sink.media(num_bunches, bunch_i, &files);
    Ok(())
}

fn handle_show_formspec<E: ClientPacketSink>(
    sink: &mut E,
    pkt: &NetworkPacket,
) -> PacketResult<()> {
    let mut pkt = pkt.clone();
    let formspec = pkt.get_long_string()?;
    let formname = pkt.get_string16()?;
    sink.show_formspec(&formspec, &formname);
    Ok(())
}

fn handle_play_sound<E: ClientPacketSink>(sink: &mut E, pkt: &NetworkPacket) -> PacketResult<()> {
    let mut pkt = pkt.clone();
    let server_id = pkt.get_s32()?;
    let name = pkt.get_string16()?;
    let gain = pkt.get_f32()?;
    let location = pkt.get_u8()?;
    let pos = pkt.get_v3f32()?;
    let object_id = pkt.get_u16()?;
    let loop_ = pkt.get_bool()?;
    let fade = pkt.get_f32()?;
    let pitch = pkt.get_f32()?;

    let mut ephemeral = false;
    let mut start_time = 0.0f32;
    if pkt.has_remaining_bytes() {
        // >= 5.2.0-dev
        ephemeral = pkt.get_bool()?;
        if pkt.has_remaining_bytes() {
            // >= 5.8.0-dev
            start_time = pkt.get_f32()?;
        }
    }

    sink.play_sound(&PlaySoundParams {
        server_id,
        name,
        gain,
        location,
        pos,
        object_id,
        loop_,
        fade,
        pitch,
        ephemeral,
        start_time,
    });
    Ok(())
}

fn handle_hudadd<E: ClientPacketSink>(sink: &mut E, pkt: &NetworkPacket) -> PacketResult<()> {
    let mut pkt = pkt.clone();
    let server_id = pkt.get_u32()?;
    let type_ = pkt.get_u8()?;
    let pos = get_v2f(&mut pkt)?;
    let name = pkt.get_string16()?;
    let scale = get_v2f(&mut pkt)?;
    let text = pkt.get_string16()?;
    let number = pkt.get_u32()?;
    let item = pkt.get_u32()?;
    let dir = pkt.get_u32()?;
    let align = get_v2f(&mut pkt)?;
    let offset = get_v2f(&mut pkt)?;
    let world_pos = pkt.get_v3f32()?;

    let size = if sink.net_proto_version() >= PROTOCOL_VERSION_52 {
        get_v2f(&mut pkt)?
    } else {
        let old = get_v2s32(&mut pkt)?;
        V2f::new(old.x as f32, old.y as f32)
    };

    let mut z_index = 0i16;
    let mut text2: Vec<u8> = Vec::new();
    let mut style = 0u32;
    let mut flags = 1u8;
    if pkt.has_remaining_bytes() {
        // >= 5.2.0-dev
        z_index = pkt.get_s16()?;
        if pkt.has_remaining_bytes() {
            // >= 5.3.0-dev
            text2 = pkt.get_string16()?;
            if pkt.has_remaining_bytes() {
                // >= 5.5.0-dev
                style = pkt.get_u32()?;
                if pkt.has_remaining_bytes() {
                    // >= 5.17.0-dev
                    flags = pkt.get_u8()?;
                }
            }
        }
    }

    sink.hud_add(&HudAddParams {
        server_id,
        type_,
        pos,
        name,
        scale,
        text,
        number,
        item,
        dir,
        align,
        offset,
        world_pos,
        size,
        z_index,
        text2,
        style,
        hideable: flags % 2,
    });
    Ok(())
}

fn handle_hudrm<E: ClientPacketSink>(sink: &mut E, pkt: &NetworkPacket) -> PacketResult<()> {
    let mut pkt = pkt.clone();
    let server_id = pkt.get_u32()?;
    sink.hud_remove(server_id);
    Ok(())
}

fn handle_set_sky<E: ClientPacketSink>(sink: &mut E, pkt: &NetworkPacket) -> PacketResult<()> {
    if sink.net_proto_version() < PROTOCOL_VERSION_39 {
        // Protocol 38 and below: old set_sky with fabricated sun/moon/stars.
        let mut pkt = pkt.clone();
        let mut sky = SkyboxParams::default();
        sky.bgcolor = pkt.get_u32()?; // readARGB8
        sky.type_ = pkt.get_string16()?;
        let count = pkt.get_u16()?;
        for _ in 0..count {
            sky.textures.push(pkt.get_string16()?);
        }
        sky.clouds = pkt.get_bool()? != false;

        let mut sun = skybox_defaults::sun_defaults();
        let mut moon = skybox_defaults::moon_defaults();
        let mut stars = skybox_defaults::star_defaults();

        if sky.type_ == b"regular" {
            sky.sky_color = skybox_defaults::sky_color_defaults();
            sky.fog_tint_type = b"default".to_vec();
            sky.fog_moon_tint = 0xFFFFFFFF;
            sky.fog_sun_tint = 0xFFFFFFFF;
        } else {
            sun.visible = false;
            sun.sunrise_visible = false;
            moon.visible = false;
            stars.visible = false;
        }

        sink.set_sky(&sky);
        sink.set_sun(&sun);
        sink.set_moon(&moon);
        sink.set_stars(&stars);
        return Ok(());
    }

    let mut pkt = pkt.clone();
    let mut sky = SkyboxParams::default();
    sky.bgcolor = pkt.get_u32()?;
    sky.type_ = pkt.get_string16()?;
    sky.clouds = pkt.get_bool()?;
    sky.fog_sun_tint = pkt.get_u32()?;
    sky.fog_moon_tint = pkt.get_u32()?;
    sky.fog_tint_type = pkt.get_string16()?;

    if sky.type_ == b"skybox" {
        let texture_count = pkt.get_u16()?;
        for _ in 0..texture_count {
            sky.textures.push(pkt.get_string16()?);
        }
    } else if sky.type_ == b"regular" {
        sky.sky_color.day_sky = pkt.get_u32()?;
        sky.sky_color.day_horizon = pkt.get_u32()?;
        sky.sky_color.dawn_sky = pkt.get_u32()?;
        sky.sky_color.dawn_horizon = pkt.get_u32()?;
        sky.sky_color.night_sky = pkt.get_u32()?;
        sky.sky_color.night_horizon = pkt.get_u32()?;
        sky.sky_color.indoors = pkt.get_u32()?;
    }

    if pkt.has_remaining_bytes() {
        // >= 5.7.0-dev
        sky.body_orbit_tilt = pkt.get_f32()?;
        if pkt.has_remaining_bytes() {
            // >= 5.8.0-dev
            sky.fog_distance = pkt.get_f32()?;
            sky.fog_start = pkt.get_f32()?;
            if pkt.has_remaining_bytes() {
                // >= 5.9.0-dev
                sky.fog_color = pkt.get_u32()?;
                if pkt.has_remaining_bytes() {
                    // >= 5.16.0-dev
                    sky.auto_dim_skybox = pkt.get_bool()?;
                }
            }
        }
    }

    sink.set_sky(&sky);
    Ok(())
}

fn handle_set_sun<E: ClientPacketSink>(sink: &mut E, pkt: &NetworkPacket) -> PacketResult<()> {
    let mut pkt = pkt.clone();
    let mut sun = SunParams::default();
    sun.visible = pkt.get_bool()?;
    sun.texture = pkt.get_string16()?;
    sun.tonemap = pkt.get_string16()?;
    sun.sunrise = pkt.get_string16()?;
    sun.sunrise_visible = pkt.get_bool()?;
    sun.scale = pkt.get_f32()?;
    sink.set_sun(&sun);
    Ok(())
}

fn handle_set_moon<E: ClientPacketSink>(sink: &mut E, pkt: &NetworkPacket) -> PacketResult<()> {
    let mut pkt = pkt.clone();
    let mut moon = MoonParams::default();
    moon.visible = pkt.get_bool()?;
    moon.texture = pkt.get_string16()?;
    moon.tonemap = pkt.get_string16()?;
    moon.scale = pkt.get_f32()?;
    sink.set_moon(&moon);
    Ok(())
}

fn handle_set_stars<E: ClientPacketSink>(sink: &mut E, pkt: &NetworkPacket) -> PacketResult<()> {
    let mut pkt = pkt.clone();
    let mut stars = skybox_defaults::star_defaults();
    stars.visible = pkt.get_bool()?;
    stars.count = pkt.get_u32()?;
    stars.starcolor = pkt.get_u32()?;
    stars.scale = pkt.get_f32()?;
    if pkt.has_remaining_bytes() {
        // >= 5.6.0-dev
        stars.day_opacity = pkt.get_f32()?;
        if pkt.has_remaining_bytes() {
            // >= 5.15.0-dev
            stars.star_seed = pkt.get_u64()?;
        }
    }
    sink.set_stars(&stars);
    Ok(())
}

fn handle_cloud_params<E: ClientPacketSink>(sink: &mut E, pkt: &NetworkPacket) -> PacketResult<()> {
    let mut pkt = pkt.clone();
    let mut c = CloudParams::default();
    c.density = pkt.get_f32()?;
    c.color_bright = pkt.get_u32()?;
    c.color_ambient = pkt.get_u32()?;
    c.height = pkt.get_f32()?;
    c.thickness = pkt.get_f32()?;
    c.speed = get_v2f(&mut pkt)?;

    if pkt.has_remaining_bytes() {
        // >= 5.10.0-dev
        c.color_shadow = pkt.get_u32()?;
    } else {
        c.color_shadow = 0xFFCCCCCC; // SColor(255, 204, 204, 204)
    }

    sink.cloud_params(&c);
    Ok(())
}

fn handle_spawn_particle<E: ClientPacketSink>(sink: &mut E, pkt: &NetworkPacket) -> PacketResult<()> {
    let mut pkt = pkt.clone();
    let p = read_particle_core(&mut pkt, sink.net_proto_version())?;
    sink.spawn_particle(&p);
    Ok(())
}

fn handle_add_particle_spawner<E: ClientPacketSink>(
    sink: &mut E,
    pkt: &NetworkPacket,
) -> PacketResult<()> {
    let mut pkt = pkt.clone();
    let proto_ver = sink.net_proto_version();
    let mut p = ParticleSpawnerParams::default();

    p.amount = pkt.get_u16()?;
    p.time = pkt.get_f32()?;
    if p.time < 0.0 {
        return Err(PacketError("particle spawner time < 0".into()));
    }

    if proto_ver >= 42 {
        // All tweenable parameters
        p.pos = read_v3f_range(&mut pkt)?;
        p.vel = read_v3f_range(&mut pkt)?;
        p.acc = read_v3f_range(&mut pkt)?;
        p.exptime = read_f32_range(&mut pkt)?;
        p.size = read_f32_range(&mut pkt)?;
    } else {
        // legacy: start values only, no bias
        let legacy = |pkt: &mut NetworkPacket| -> PacketResult<(V3f, V3f)> {
            Ok((pkt.get_v3f32()?, pkt.get_v3f32()?))
        };
        let (pos_min, pos_max) = legacy(&mut pkt)?;
        p.pos = RangeV3f { min: pos_min, max: pos_max, bias: 0.0 };
        let (vel_min, vel_max) = legacy(&mut pkt)?;
        p.vel = RangeV3f { min: vel_min, max: vel_max, bias: 0.0 };
        let (acc_min, acc_max) = legacy(&mut pkt)?;
        p.acc = RangeV3f { min: acc_min, max: acc_max, bias: 0.0 };
        let (ex_min, ex_max) = (pkt.get_f32()?, pkt.get_f32()?);
        p.exptime = RangeF32 { min: ex_min, max: ex_max, bias: 0.0 };
        let (sz_min, sz_max) = (pkt.get_f32()?, pkt.get_f32()?);
        p.size = RangeF32 { min: sz_min, max: sz_max, bias: 0.0 };
    }

    p.collisiondetection = pkt.get_bool()?;
    let tex_len = pkt.get_u32()?;
    p.texture = pkt.get_raw_string(tex_len)?;
    let server_id = pkt.get_u32()?;
    p.vertical = pkt.get_bool()?;
    p.collision_removal = pkt.get_bool()?;
    let attached_id = pkt.get_u16()?;
    p.animation = read_tile_animation(&mut pkt, proto_ver)?;
    p.glow = pkt.get_u8()?;
    p.object_collision = pkt.get_bool()?;

    if pkt.has_remaining_bytes() {
        // >= 5.3.0-dev
        p.node_param0 = pkt.get_u16()?;
        p.node_param2 = pkt.get_u8()?;
        p.node_tile = pkt.get_u8()?;

        if proto_ver < 42 {
            // v >= 5.6.0: biases stored separately to preserve backwards
            // compatibility, then the end values.
            if !pkt.has_remaining_bytes() {
                sink.add_particle_spawner(&p, server_id, attached_id);
                return Ok(());
            }
            p.pos.bias = pkt.get_f32()?;
            p.vel.bias = pkt.get_f32()?;
            p.acc.bias = pkt.get_f32()?;
            p.exptime.bias = pkt.get_f32()?;
            p.size.bias = pkt.get_f32()?;

            p.pos.max = pkt.get_v3f32()?;
            p.vel.max = pkt.get_v3f32()?;
            p.acc.max = pkt.get_v3f32()?;
            p.exptime.max = pkt.get_f32()?;
            p.size.max = pkt.get_f32()?;
        }
        // else: fields already read by the ranges above

        p.trailing = (pkt.get_size() as usize).saturating_sub(pkt.get_offset() as usize);
    }

    sink.add_particle_spawner(&p, server_id, attached_id);
    Ok(())
}

fn handle_srp_bytes_s_b<E: ClientPacketSink>(sink: &mut E, pkt: &NetworkPacket) -> PacketResult<()> {
    let mech = sink.chosen_auth_mech();
    if mech != AuthMechanism::SRP.bits() && mech != AuthMechanism::LEGACY_PASSWORD.bits() {
        sink.warn(&format!(
            "Client: Received SRP S_B login message, but wasn't supposed to (chosen_mech={mech})."
        ));
        return Ok(());
    }

    let mut pkt = pkt.clone();
    let s = pkt.get_string16()?;
    let b = pkt.get_string16()?;
    sink.srp_bytes_s_b(&s, &b);
    Ok(())
}
