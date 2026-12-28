// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2015 nerzhul, Loic Blot <loic.blot@unix-experience.fr>
//
// Rust port of upstream `src/network/networkpacket.{h,cpp}` plus the typed
// packet layouts documented in `src/network/networkprotocol.h`. Upstream has
// no dedicated `serverpackets.{h,cpp}` in this snapshot: these wire formats
// live as comments on the `ToClientCommand`/`ToServerCommand` enums and are
// written/ read inline by `serverpackethandler.cpp` /
// `clientpackethandler.cpp`. This module captures them as typed structs with
// byte-exact serialize/parse, preserving upstream quirks (e.g. MOVE_PLAYER
// and AUTH_ACCEPT write plain f32 despite "f1000"/"v3f1000" comments).

use luanti_util::serialize::{
    read_f32, read_s16, read_s32, read_u16, read_u32, read_u64, read_u8,
    read_v3f32, read_v3s16, serialize_string16, serialize_string32, write_f32, write_s16,
    write_s32, write_u16, write_u32, write_u64, write_u8, write_v3f32, write_v3s16,
    LONG_STRING_MAX_LEN, SerializationError, STRING_MAX_LEN,
};
use luanti_util::vector::{V3f, V3s16};

/// Wire format errors (`PacketError`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PacketError(pub String);

impl std::fmt::Display for PacketError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl std::error::Error for PacketError {}

impl From<SerializationError> for PacketError {
    fn from(e: SerializationError) -> Self {
        PacketError(e.0)
    }
}

pub type PacketResult<T> = Result<T, PacketError>;

/* Command codes (networkprotocol.h) */

/// `ToClientCommand` subset used by the packet structs below.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u16)]
pub enum ToClientCommand {
    Hello = 0x02,
    AuthAccept = 0x03,
    AcceptSudoMode = 0x04,
    DenySudoMode = 0x05,
    AccessDenied = 0x0A,
    BlockData = 0x20,
    AddNode = 0x21,
    RemoveNode = 0x22,
    Inventory = 0x27,
    CsmRestrictionFlags = 0x2A,
    MovePlayer = 0x34,
    Movement = 0x45,
    NodeDef = 0x3a,
    AnnounceMedia = 0x3c,
    ItemDef = 0x3d,
    SrpBytesSB = 0x60,
}

/// `ToServerCommand` subset used by the packet structs below.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u16)]
pub enum ToServerCommand {
    Init = 0x02,
    Init2 = 0x11,
}

/// Port of `NetworkPacket` (networkpacket.{h,cpp}): u16 command (LE) + data,
/// with a combined read/write offset and `operator>>`/`operator<<` semantics.
#[derive(Debug, Clone, Default)]
pub struct NetworkPacket {
    data: Vec<u8>,
    read_offset: usize,
    command: u16,
    peer_id: u16,
}

impl NetworkPacket {
    pub fn new(command: u16) -> Self {
        NetworkPacket {
            command,
            ..Default::default()
        }
    }

    /// `NetworkPacket::putRawPacket()`: split command and data
    /// (m_datasize = datasize - 2).
    pub fn put_raw_packet(data: &[u8], peer_id: u16) -> PacketResult<Self> {
        if data.len() < 2 {
            return Err(PacketError("raw packet too small".into()));
        }
        let command = read_u16(&data[0..2]);
        Ok(NetworkPacket {
            command,
            data: data[2..].to_vec(),
            read_offset: 0,
            peer_id,
        })
    }

    pub fn get_size(&self) -> u32 {
        self.data.len() as u32
    }

    pub fn get_peer_id(&self) -> u16 {
        self.peer_id
    }

    pub fn get_command(&self) -> u16 {
        self.command
    }

    pub fn get_offset(&self) -> u32 {
        self.read_offset as u32
    }

    /// `getRemainingNoCopy()`: bytes from the read offset to the end.
    pub fn get_remaining_slice(&self) -> &[u8] {
        &self.data[self.read_offset..]
    }

    /// `hasRemainingBytes()`
    pub fn has_remaining_bytes(&self) -> bool {
        self.read_offset < self.data.len()
    }

    fn check_read_offset(&self, from_offset: usize, field_size: usize) -> PacketResult<usize> {
        let sum = from_offset + field_size;
        if sum > self.data.len() {
            return Err(PacketError(format!(
                "Reading outside packet: cmd={} offset={} size={}",
                self.command, from_offset, self.data.len()
            )));
        }
        Ok(sum)
    }

    fn check_data_size(&mut self, field_size: usize) {
        if self.read_offset + field_size > self.data.len() {
            self.data.resize(self.read_offset + field_size, 0);
        }
    }

    /* operator<< equivalents */

    pub fn put_u8(&mut self, src: u8) -> &mut Self {
        self.check_data_size(1);
        write_u8(&mut self.data[self.read_offset..], src);
        self.read_offset += 1;
        self
    }

    pub fn put_u16(&mut self, src: u16) -> &mut Self {
        self.check_data_size(2);
        write_u16(&mut self.data[self.read_offset..], src);
        self.read_offset += 2;
        self
    }

    pub fn put_u32(&mut self, src: u32) -> &mut Self {
        self.check_data_size(4);
        write_u32(&mut self.data[self.read_offset..], src);
        self.read_offset += 4;
        self
    }

    pub fn put_u64(&mut self, src: u64) -> &mut Self {
        self.check_data_size(8);
        write_u64(&mut self.data[self.read_offset..], src);
        self.read_offset += 8;
        self
    }

    pub fn put_s16(&mut self, src: i16) -> &mut Self {
        self.check_data_size(2);
        write_s16(&mut self.data[self.read_offset..], src);
        self.read_offset += 2;
        self
    }

    pub fn put_s32(&mut self, src: i32) -> &mut Self {
        self.check_data_size(4);
        write_s32(&mut self.data[self.read_offset..], src);
        self.read_offset += 4;
        self
    }

    pub fn put_f32(&mut self, src: f32) -> &mut Self {
        self.check_data_size(4);
        write_f32(&mut self.data[self.read_offset..], src);
        self.read_offset += 4;
        self
    }

    pub fn put_v3f32(&mut self, src: V3f) -> &mut Self {
        self.check_data_size(12);
        write_v3f32(&mut self.data[self.read_offset..], src);
        self.read_offset += 12;
        self
    }

    pub fn put_v3s16(&mut self, src: V3s16) -> &mut Self {
        self.check_data_size(6);
        write_v3s16(&mut self.data[self.read_offset..], src);
        self.read_offset += 6;
        self
    }

    pub fn put_bool(&mut self, src: bool) -> &mut Self {
        self.put_u8(u8::from(src))
    }

    /// `putRawString()`
    pub fn put_raw_string(&mut self, src: &[u8]) -> &mut Self {
        self.check_data_size(src.len());
        self.data[self.read_offset..self.read_offset + src.len()].copy_from_slice(src);
        self.read_offset += src.len();
        self
    }

    /// `operator<<(std::string)`: u16 length + bytes (`string16`)
    pub fn put_string16(&mut self, src: &[u8]) -> PacketResult<&mut Self> {
        if src.len() as u32 > STRING_MAX_LEN {
            return Err(PacketError("String too long".into()));
        }
        let msgsize = src.len() as u16;
        self.put_u16(msgsize);
        self.put_raw_string(src);
        Ok(self)
    }

    /// `putLongString()`: u32 length + bytes (`long string`)
    pub fn put_long_string(&mut self, src: &[u8]) -> PacketResult<&mut Self> {
        if src.len() as u32 > LONG_STRING_MAX_LEN {
            return Err(PacketError("String too long".into()));
        }
        let msgsize = src.len() as u32;
        self.put_u32(msgsize);
        self.put_raw_string(src);
        Ok(self)
    }

    /* operator>> equivalents */

    pub fn get_u8(&mut self) -> PacketResult<u8> {
        let end = self.check_read_offset(self.read_offset, 1)?;
        let v = read_u8(&self.data[self.read_offset..end]);
        self.read_offset = end;
        Ok(v)
    }

    pub fn get_u16(&mut self) -> PacketResult<u16> {
        let end = self.check_read_offset(self.read_offset, 2)?;
        let v = read_u16(&self.data[self.read_offset..end]);
        self.read_offset = end;
        Ok(v)
    }

    pub fn get_u32(&mut self) -> PacketResult<u32> {
        let end = self.check_read_offset(self.read_offset, 4)?;
        let v = read_u32(&self.data[self.read_offset..end]);
        self.read_offset = end;
        Ok(v)
    }

    pub fn get_u64(&mut self) -> PacketResult<u64> {
        let end = self.check_read_offset(self.read_offset, 8)?;
        let v = read_u64(&self.data[self.read_offset..end]);
        self.read_offset = end;
        Ok(v)
    }

    pub fn get_s16(&mut self) -> PacketResult<i16> {
        let end = self.check_read_offset(self.read_offset, 2)?;
        let v = read_s16(&self.data[self.read_offset..end]);
        self.read_offset = end;
        Ok(v)
    }

    pub fn get_s32(&mut self) -> PacketResult<i32> {
        let end = self.check_read_offset(self.read_offset, 4)?;
        let v = read_s32(&self.data[self.read_offset..end]);
        self.read_offset = end;
        Ok(v)
    }

    pub fn get_f32(&mut self) -> PacketResult<f32> {
        let end = self.check_read_offset(self.read_offset, 4)?;
        let v = read_f32(&self.data[self.read_offset..end]);
        self.read_offset = end;
        Ok(v)
    }

    pub fn get_v3f32(&mut self) -> PacketResult<V3f> {
        let end = self.check_read_offset(self.read_offset, 12)?;
        let v = read_v3f32(&self.data[self.read_offset..end]);
        self.read_offset = end;
        Ok(v)
    }

    pub fn get_v3s16(&mut self) -> PacketResult<V3s16> {
        let end = self.check_read_offset(self.read_offset, 6)?;
        let v = read_v3s16(&self.data[self.read_offset..end]);
        self.read_offset = end;
        Ok(v)
    }

    pub fn get_bool(&mut self) -> PacketResult<bool> {
        Ok(self.get_u8()? != 0)
    }

    /// `readRawString()`
    pub fn get_raw_string(&mut self, len: u32) -> PacketResult<Vec<u8>> {
        let end = self.check_read_offset(self.read_offset, len as usize)?;
        let v = self.data[self.read_offset..end].to_vec();
        self.read_offset = end;
        Ok(v)
    }

    /// `operator>>(std::string)`: u16 length + bytes
    pub fn get_string16(&mut self) -> PacketResult<Vec<u8>> {
        let str_len = self.get_u16()?;
        if str_len == 0 {
            return Ok(Vec::new());
        }
        self.get_raw_string(str_len as u32)
    }

    /// `readLongString()`: u32 length + bytes, length-limited
    pub fn get_long_string(&mut self) -> PacketResult<Vec<u8>> {
        let str_len = self.get_u32()?;
        if str_len == 0 {
            return Ok(Vec::new());
        }
        if str_len > LONG_STRING_MAX_LEN {
            return Err(PacketError("String too long".into()));
        }
        self.get_raw_string(str_len)
    }

    /// `NetworkPacket::oldForgePacket()`: u16 command (LE) + data
    pub fn old_forge_packet(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.data.len() + 2);
        out.extend_from_slice(&self.command.to_be_bytes());
        out.extend_from_slice(&self.data);
        out
    }

    /// `NetworkPacket::clear()`
    pub fn clear(&mut self) {
        self.data.clear();
        self.read_offset = 0;
        self.command = 0;
        self.peer_id = 0;
    }
}

/* Typed packets (layouts as documented in networkprotocol.h and written by
   serverpackethandler.cpp / clientpackethandler.cpp) */

/// `TOCLIENT_HELLO` (0x02)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToClientHello {
    pub serialization_ver: u8,
    /// unused (network compression, never implemented)
    pub unused_compression_mode: u16,
    pub proto_ver: u16,
    pub auth_mechs: u32,
    /// unused (used to be username)
    pub unused: Vec<u8>,
}

impl ToClientHello {
    pub const COMMAND: u16 = ToClientCommand::Hello as u16;

    pub fn serialize(&self) -> PacketResult<Vec<u8>> {
        let mut pkt = NetworkPacket::new(Self::COMMAND);
        pkt.put_u8(self.serialization_ver)
            .put_u16(self.unused_compression_mode)
            .put_u16(self.proto_ver)
            .put_u32(self.auth_mechs);
        pkt.put_string16(&self.unused)?;
        Ok(pkt.old_forge_packet())
    }

    pub fn deserialize(data: &[u8]) -> PacketResult<Self> {
        let mut pkt = NetworkPacket::put_raw_packet(data, 0)?;
        Ok(ToClientHello {
            serialization_ver: pkt.get_u8()?,
            unused_compression_mode: pkt.get_u16()?,
            proto_ver: pkt.get_u16()?,
            auth_mechs: pkt.get_u32()?,
            unused: pkt.get_string16()?,
        })
    }
}

/// `TOCLIENT_AUTH_ACCEPT` (0x03)
///
/// Upstream quirk: the wire layout is documented as `v3f unused / u64 map
/// seed / f1000 recommended send interval / u32 auth methods`, but
/// `Server::acceptAuth()` writes plain f32/v3f (`resp_pkt << v3f() << ...`),
/// so the recommended send interval is serialized as f32, not f1000.
#[derive(Debug, Clone, PartialEq)]
pub struct ToClientAuthAccept {
    pub unused_pos: V3f,
    pub map_seed: u64,
    /// written as plain f32 (see struct doc)
    pub recommended_send_interval: f32,
    pub auth_mechs_sudo: u32,
}

impl ToClientAuthAccept {
    pub const COMMAND: u16 = ToClientCommand::AuthAccept as u16;

    pub fn serialize(&self) -> Vec<u8> {
        let mut pkt = NetworkPacket::new(Self::COMMAND);
        pkt.put_v3f32(self.unused_pos)
            .put_u64(self.map_seed)
            .put_f32(self.recommended_send_interval)
            .put_u32(self.auth_mechs_sudo);
        pkt.old_forge_packet()
    }

    pub fn deserialize(data: &[u8]) -> PacketResult<Self> {
        let mut pkt = NetworkPacket::put_raw_packet(data, 0)?;
        Ok(ToClientAuthAccept {
            unused_pos: pkt.get_v3f32()?,
            map_seed: pkt.get_u64()?,
            recommended_send_interval: pkt.get_f32()?,
            auth_mechs_sudo: pkt.get_u32()?,
        })
    }
}

/// `TOCLIENT_ACCESS_DENIED` (0x0A)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToClientAccessDenied {
    pub reason: u8,
    pub custom_reason: Vec<u8>,
    pub reconnect: bool,
}

impl ToClientAccessDenied {
    pub const COMMAND: u16 = ToClientCommand::AccessDenied as u16;

    pub fn serialize(&self) -> PacketResult<Vec<u8>> {
        let mut pkt = NetworkPacket::new(Self::COMMAND);
        pkt.put_u8(self.reason);
        pkt.put_string16(&self.custom_reason)?;
        pkt.put_bool(self.reconnect);
        Ok(pkt.old_forge_packet())
    }

    pub fn deserialize(data: &[u8]) -> PacketResult<Self> {
        let mut pkt = NetworkPacket::put_raw_packet(data, 0)?;
        Ok(ToClientAccessDenied {
            reason: pkt.get_u8()?,
            custom_reason: pkt.get_string16()?,
            reconnect: pkt.get_bool()?,
        })
    }
}

/// `TOCLIENT_SRP_BYTES_S_B` (0x60): the SRP challenge — salt and B,
/// `resp_pkt << salt << bytes_B` (two string16s).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToClientSrpBytesSB {
    pub salt: Vec<u8>,
    pub bytes_b: Vec<u8>,
}

impl ToClientSrpBytesSB {
    pub const COMMAND: u16 = ToClientCommand::SrpBytesSB as u16;

    pub fn serialize(&self) -> PacketResult<Vec<u8>> {
        let mut pkt = NetworkPacket::new(Self::COMMAND);
        pkt.put_string16(&self.salt)?;
        pkt.put_string16(&self.bytes_b)?;
        Ok(pkt.old_forge_packet())
    }

    pub fn deserialize(data: &[u8]) -> PacketResult<Self> {
        let mut pkt = NetworkPacket::put_raw_packet(data, 0)?;
        Ok(ToClientSrpBytesSB {
            salt: pkt.get_string16()?,
            bytes_b: pkt.get_string16()?,
        })
    }
}

/// `TOCLIENT_ACCEPT_SUDO_MODE` (0x04): sudo auth mechs (upstream sends
/// AUTH_MECHANISM_FIRST_SRP only).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToClientAcceptSudoMode {
    pub sudo_auth_mechs: u32,
}

impl ToClientAcceptSudoMode {
    pub const COMMAND: u16 = ToClientCommand::AcceptSudoMode as u16;

    pub fn serialize(&self) -> Vec<u8> {
        let mut pkt = NetworkPacket::new(Self::COMMAND);
        pkt.put_u32(self.sudo_auth_mechs);
        pkt.old_forge_packet()
    }

    pub fn deserialize(data: &[u8]) -> PacketResult<Self> {
        let mut pkt = NetworkPacket::put_raw_packet(data, 0)?;
        Ok(ToClientAcceptSudoMode {
            sudo_auth_mechs: pkt.get_u32()?,
        })
    }
}

/// `TOCLIENT_BLOCKDATA` (0x20): v3s16 position + serialized MapBlock blob.
#[derive(Debug, Clone, PartialEq)]
pub struct ToClientBlockData {
    pub pos: V3s16,
    pub mapblock: Vec<u8>,
}

impl ToClientBlockData {
    pub const COMMAND: u16 = ToClientCommand::BlockData as u16;

    pub fn serialize(&self) -> Vec<u8> {
        let mut pkt = NetworkPacket::new(Self::COMMAND);
        pkt.put_v3s16(self.pos).put_raw_string(&self.mapblock);
        pkt.old_forge_packet()
    }

    pub fn deserialize(data: &[u8]) -> PacketResult<Self> {
        let mut pkt = NetworkPacket::put_raw_packet(data, 0)?;
        let pos = pkt.get_v3s16()?;
        let remaining = pkt.get_size() as usize - pkt.get_offset() as usize;
        let mapblock = pkt.get_raw_string(remaining as u32)?;
        Ok(ToClientBlockData { pos, mapblock })
    }
}

/// `TOCLIENT_ADDNODE` (0x21)
///
/// Upstream quirk: documented as "serialized mapnode", but the actual wire
/// layout (Server::handleCommand_Interact / SendAddNode) is
/// `v3s16 pos, u16 param0, u8 param1, u8 param2, u8 keep_metadata`.
#[derive(Debug, Clone, PartialEq)]
pub struct ToClientAddNode {
    pub pos: V3s16,
    pub param0: u16,
    pub param1: u8,
    pub param2: u8,
    pub keep_metadata: u8,
}

impl ToClientAddNode {
    pub const COMMAND: u16 = ToClientCommand::AddNode as u16;

    pub fn serialize(&self) -> Vec<u8> {
        let mut pkt = NetworkPacket::new(Self::COMMAND);
        pkt.put_v3s16(self.pos)
            .put_u16(self.param0)
            .put_u8(self.param1)
            .put_u8(self.param2)
            .put_u8(self.keep_metadata);
        pkt.old_forge_packet()
    }

    pub fn deserialize(data: &[u8]) -> PacketResult<Self> {
        let mut pkt = NetworkPacket::put_raw_packet(data, 0)?;
        Ok(ToClientAddNode {
            pos: pkt.get_v3s16()?,
            param0: pkt.get_u16()?,
            param1: pkt.get_u8()?,
            param2: pkt.get_u8()?,
            keep_metadata: pkt.get_u8()?,
        })
    }
}

/// `TOCLIENT_REMOVENODE` (0x22)
#[derive(Debug, Clone, PartialEq)]
pub struct ToClientRemoveNode {
    pub pos: V3s16,
}

impl ToClientRemoveNode {
    pub const COMMAND: u16 = ToClientCommand::RemoveNode as u16;

    pub fn serialize(&self) -> Vec<u8> {
        let mut pkt = NetworkPacket::new(Self::COMMAND);
        pkt.put_v3s16(self.pos);
        pkt.old_forge_packet()
    }

    pub fn deserialize(data: &[u8]) -> PacketResult<Self> {
        let mut pkt = NetworkPacket::put_raw_packet(data, 0)?;
        Ok(ToClientRemoveNode {
            pos: pkt.get_v3s16()?,
        })
    }
}

/// `TOCLIENT_INVENTORY` (0x27), protocol version >= 52 form:
/// `<long string> serialized inventory` + `bool skip_wield_anim`.
/// Older clients receive the inventory as a raw string with no bool.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToClientInventory {
    pub inventory: Vec<u8>,
    pub skip_wield_anim: bool,
}

impl ToClientInventory {
    pub const COMMAND: u16 = ToClientCommand::Inventory as u16;

    pub fn serialize(&self) -> PacketResult<Vec<u8>> {
        let mut pkt = NetworkPacket::new(Self::COMMAND);
        pkt.put_long_string(&self.inventory)?;
        pkt.put_bool(self.skip_wield_anim);
        Ok(pkt.old_forge_packet())
    }

    pub fn deserialize(data: &[u8]) -> PacketResult<Self> {
        let mut pkt = NetworkPacket::put_raw_packet(data, 0)?;
        Ok(ToClientInventory {
            inventory: pkt.get_long_string()?,
            skip_wield_anim: pkt.get_bool()?,
        })
    }

    /// Legacy (protocol < 52) form: raw string, no bool.
    pub fn serialize_legacy(&self) -> Vec<u8> {
        let mut pkt = NetworkPacket::new(Self::COMMAND);
        pkt.put_raw_string(&self.inventory);
        pkt.old_forge_packet()
    }
}

/// `TOCLIENT_MOVE_PLAYER` (0x34)
///
/// Upstream quirk: documented as `v3f1000 player position / f1000 pitch /
/// f1000 yaw`, but `Server::SendMovePlayer()` writes plain f32 values
/// (`pkt << getBasePosition() << getLookPitch() << rotation.Y`).
#[derive(Debug, Clone, PartialEq)]
pub struct ToClientMovePlayer {
    /// written as plain f32 x/y/z (see struct doc)
    pub position: V3f,
    /// written as plain f32 (see struct doc)
    pub pitch: f32,
    /// written as plain f32 (see struct doc)
    pub yaw: f32,
}

impl ToClientMovePlayer {
    pub const COMMAND: u16 = ToClientCommand::MovePlayer as u16;

    pub fn serialize(&self) -> Vec<u8> {
        let mut pkt = NetworkPacket::new(Self::COMMAND);
        pkt.put_v3f32(self.position)
            .put_f32(self.pitch)
            .put_f32(self.yaw);
        pkt.old_forge_packet()
    }

    pub fn deserialize(data: &[u8]) -> PacketResult<Self> {
        let mut pkt = NetworkPacket::put_raw_packet(data, 0)?;
        Ok(ToClientMovePlayer {
            position: pkt.get_v3f32()?,
            pitch: pkt.get_f32()?,
            yaw: pkt.get_f32()?,
        })
    }
}

/// `TOCLIENT_MOVEMENT` (0x45)
///
/// Upstream quirk: documented as `f1000` scaled values, but
/// `Server::SendMovement()` writes twelve plain f32 values
/// (`pkt << g_settings->getFloat(...)`).
#[derive(Debug, Clone, PartialEq)]
pub struct ToClientMovement {
    /// movement_acceleration_default .. movement_gravity, in order
    pub values: [f32; 12],
}

impl ToClientMovement {
    pub const COMMAND: u16 = ToClientCommand::Movement as u16;

    pub fn serialize(&self) -> Vec<u8> {
        let mut pkt = NetworkPacket::new(Self::COMMAND);
        for v in &self.values {
            pkt.put_f32(*v);
        }
        pkt.old_forge_packet()
    }

    pub fn deserialize(data: &[u8]) -> PacketResult<Self> {
        let mut pkt = NetworkPacket::put_raw_packet(data, 0)?;
        let mut values = [0f32; 12];
        for v in &mut values {
            *v = pkt.get_f32()?;
        }
        Ok(ToClientMovement { values })
    }
}

/// `TOCLIENT_CSM_RESTRICTION_FLAGS` (0x2A)
///
/// `Server::SendCSMRestrictionFlags()`:
/// `pkt << m_csm_restriction_flags (u64) << m_csm_restriction_noderange (u32)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToClientCsmRestrictionFlags {
    /// `CSMRestrictionFlags` bitmask (upstream u64)
    pub flags: u64,
    /// `csm_restriction_noderange`
    pub noderange: u32,
}

impl ToClientCsmRestrictionFlags {
    pub const COMMAND: u16 = ToClientCommand::CsmRestrictionFlags as u16;

    pub fn serialize(&self) -> Vec<u8> {
        let mut pkt = NetworkPacket::new(Self::COMMAND);
        pkt.put_u64(self.flags).put_u32(self.noderange);
        pkt.old_forge_packet()
    }

    pub fn deserialize(data: &[u8]) -> PacketResult<Self> {
        let mut pkt = NetworkPacket::put_raw_packet(data, 0)?;
        Ok(ToClientCsmRestrictionFlags {
            flags: pkt.get_u64()?,
            noderange: pkt.get_u32()?,
        })
    }
}

/// `TOSERVER_INIT` (0x02)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToServerInit {
    /// serialization version (= SER_FMT_VER_HIGHEST_READ)
    pub serialization_ver: u8,
    /// unused (supported network compression modes, never implemented)
    pub unused: u16,
    pub min_proto_ver: u16,
    pub max_proto_ver: u16,
    pub player_name: Vec<u8>,
}

impl ToServerInit {
    pub const COMMAND: u16 = ToServerCommand::Init as u16;

    pub fn serialize(&self) -> PacketResult<Vec<u8>> {
        let mut pkt = NetworkPacket::new(Self::COMMAND);
        pkt.put_u8(self.serialization_ver)
            .put_u16(self.unused)
            .put_u16(self.min_proto_ver)
            .put_u16(self.max_proto_ver);
        pkt.put_string16(&self.player_name)?;
        Ok(pkt.old_forge_packet())
    }

    pub fn deserialize(data: &[u8]) -> PacketResult<Self> {
        let mut pkt = NetworkPacket::put_raw_packet(data, 0)?;
        Ok(ToServerInit {
            serialization_ver: pkt.get_u8()?,
            unused: pkt.get_u16()?,
            min_proto_ver: pkt.get_u16()?,
            max_proto_ver: pkt.get_u16()?,
            player_name: pkt.get_string16()?,
        })
    }
}

/// `TOSERVER_INIT2` (0x11): ACK for TOCLIENT_AUTH_ACCEPT. Optional trailing
/// language string (only present when the packet has payload).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToServerInit2 {
    pub lang: Option<Vec<u8>>,
}

impl ToServerInit2 {
    pub const COMMAND: u16 = ToServerCommand::Init2 as u16;

    pub fn serialize(&self) -> PacketResult<Vec<u8>> {
        let mut pkt = NetworkPacket::new(Self::COMMAND);
        if let Some(lang) = &self.lang {
            pkt.put_string16(lang)?;
        }
        Ok(pkt.old_forge_packet())
    }

    pub fn deserialize(data: &[u8]) -> PacketResult<Self> {
        let mut pkt = NetworkPacket::put_raw_packet(data, 0)?;
        let lang = if pkt.get_size() > 0 {
            Some(pkt.get_string16()?)
        } else {
            None
        };
        Ok(ToServerInit2 { lang })
    }
}

/// `TOCLIENT_ITEMDEF` (0x3d) and `TOCLIENT_NODEDEF` (0x3a): one long string
/// holding the zlib- (proto < 48) or zstd-compressed (proto >= 48) serialized
/// definition manager blob (`Server::SendItemDef` / `Server::SendNodeDef`).
/// The inner blob itself is produced by luanti-map's `ItemDefManager` /
/// `NodeDefManager` serializers (big-endian primitives, upstream
/// util/serialize.h).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToClientDefBlob {
    pub command: u16,
    /// compressed definition-manager blob
    pub defs: Vec<u8>,
}

impl ToClientDefBlob {
    pub fn item_def(defs: Vec<u8>) -> Self {
        ToClientDefBlob {
            command: ToClientCommand::ItemDef as u16,
            defs,
        }
    }

    pub fn node_def(defs: Vec<u8>) -> Self {
        ToClientDefBlob {
            command: ToClientCommand::NodeDef as u16,
            defs,
        }
    }

    pub fn serialize(&self) -> PacketResult<Vec<u8>> {
        let mut pkt = NetworkPacket::new(self.command);
        pkt.put_long_string(&self.defs)?;
        Ok(pkt.old_forge_packet())
    }

    pub fn deserialize(data: &[u8], command: u16) -> PacketResult<Self> {
        let mut pkt = NetworkPacket::put_raw_packet(data, 0)?;
        if pkt.get_command() != command {
            return Err(PacketError(format!(
                "unexpected command {:#06x}, expected {:#06x}",
                pkt.get_command(),
                command
            )));
        }
        Ok(ToClientDefBlob {
            command,
            defs: pkt.get_long_string()?,
        })
    }
}

/// `serializeString16Array` (util/serialize.cpp): u16 count + that many
/// string16s (the pre-compression media-name table).
pub fn serialize_string16_array(names: &[String]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&(names.len() as u16).to_be_bytes());
    for name in names {
        out.extend_from_slice(&(name.len() as u16).to_be_bytes());
        out.extend_from_slice(name.as_bytes());
    }
    out
}

/// `TOCLIENT_ANNOUNCE_MEDIA` (0x3c), protocol >= 48 form: one long string
/// holding the zstd-compressed `serializeString16Array` name table, then one
/// raw 20-byte sha1 digest per announced file, then the remote-media server
/// string (`Server::sendMediaAnnouncement`). With the empty media set the
/// table is a bare u16 count of 0 and no digests follow.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToClientAnnounceMedia {
    /// compressed string16-array of media names
    pub names_blob: Vec<u8>,
    /// one raw sha1 digest (20 bytes) per announced file
    pub sha1_digests: Vec<Vec<u8>>,
    pub remote_servers: Vec<u8>,
}

impl ToClientAnnounceMedia {
    pub const COMMAND: u16 = ToClientCommand::AnnounceMedia as u16;

    pub fn serialize(&self) -> PacketResult<Vec<u8>> {
        let mut pkt = NetworkPacket::new(Self::COMMAND);
        pkt.put_long_string(&self.names_blob)?;
        for sha1 in &self.sha1_digests {
            pkt.put_raw_string(sha1);
        }
        pkt.put_string16(&self.remote_servers)?;
        Ok(pkt.old_forge_packet())
    }

    /// Protocol < 48 form: `u16 count` then per file `string16 name` +
    /// `string16 base64(sha1)`, then the remote-media string.
    pub fn serialize_legacy(&self, names: &[(&str, &str)]) -> PacketResult<Vec<u8>> {
        let mut pkt = NetworkPacket::new(Self::COMMAND);
        pkt.put_u16(names.len() as u16);
        for (name, sha1_b64) in names {
            pkt.put_string16(name.as_bytes())?;
            pkt.put_string16(sha1_b64.as_bytes())?;
        }
        pkt.put_string16(&self.remote_servers)?;
        Ok(pkt.old_forge_packet())
    }

    pub fn deserialize(data: &[u8]) -> PacketResult<Self> {
        let mut pkt = NetworkPacket::put_raw_packet(data, 0)?;
        let names_blob = pkt.get_long_string()?;
        // The digest count is implicit: everything between the name blob and
        // the trailing remote-media string16 is raw 20-byte digests.
        let mut remaining = (pkt.get_size() - pkt.get_offset()) as usize;
        if remaining < 2 {
            return Err(PacketError("announce media truncated".into()));
        }
        // The remote-media string16 sits at the end; scan it off the raw tail.
        let end = data.len();
        let remote_len =
            u16::from_be_bytes([data[end - 2], data[end - 1]]) as usize;
        if remaining < 2 + remote_len {
            return Err(PacketError("announce media truncated".into()));
        }
        remaining -= 2 + remote_len;
        if !remaining.is_multiple_of(20) {
            return Err(PacketError(
                "announce media: trailing bytes are not whole sha1 digests".into(),
            ));
        }
        let mut sha1_digests = Vec::new();
        for _ in 0..remaining / 20 {
            sha1_digests.push(pkt.get_raw_string(20)?);
        }
        let remote_servers = pkt.get_string16()?;
        Ok(ToClientAnnounceMedia {
            names_blob,
            sha1_digests,
            remote_servers,
        })
    }
}

/// Convenience helpers around string16/long strings for external users.
pub fn serialize_string16_bytes(plain: &[u8]) -> PacketResult<Vec<u8>> {
    Ok(serialize_string16(plain)?)
}

pub fn serialize_long_string_bytes(plain: &[u8]) -> PacketResult<Vec<u8>> {
    Ok(serialize_string32(plain)?)
}

pub use luanti_util::serialize::deserialize_string16 as deserialize_string16_bytes;

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn test_def_blob_itemdef_bytes() {
        // cmd 0x003d BE | u32 BE length 3 | compressed blob 01 02 03
        let pkt = ToClientDefBlob::item_def(vec![0x01, 0x02, 0x03])
            .serialize()
            .unwrap();
        assert_eq!(
            pkt,
            vec![0x00, 0x3d, 0x00, 0x00, 0x00, 0x03, 0x01, 0x02, 0x03]
        );
        let back = ToClientDefBlob::deserialize(&pkt, ToClientCommand::ItemDef as u16)
            .unwrap();
        assert_eq!(back.defs, vec![0x01, 0x02, 0x03]);
    }

    #[test]
    fn test_def_blob_nodedef_bytes() {
        // cmd 0x003a BE | u32 BE length 0 (empty blob)
        let pkt = ToClientDefBlob::node_def(Vec::new()).serialize().unwrap();
        assert_eq!(pkt, vec![0x00, 0x3a, 0x00, 0x00, 0x00, 0x00]);
    }

    #[test]
    fn test_string16_array_bytes() {
        let table = serialize_string16_array(&["a.png".to_string()]);
        assert_eq!(table, vec![0x00, 0x01, 0x00, 0x05, b'a', b'.', b'p', b'n', b'g']);
        // empty media set: a bare u16 zero
        assert_eq!(serialize_string16_array(&[]), vec![0x00, 0x00]);
    }

    #[test]
    fn test_announce_media_bytes() {
        let pkt = ToClientAnnounceMedia {
            // pretend-compressed table: u16 count 1 + string16 "a.png"
            names_blob: serialize_string16_array(&["a.png".to_string()]),
            sha1_digests: vec![vec![0x11; 20]],
            remote_servers: b"".to_vec(),
        }
        .serialize()
        .unwrap();
        // cmd | u32 len 9 | table | 20 raw digest bytes | string16 ""
        assert_eq!(pkt[0..2], [0x00, 0x3c]);
        assert_eq!(&pkt[2..6], &[0x00, 0x00, 0x00, 0x09]);
        assert_eq!(&pkt[6..15], &[0x00, 0x01, 0x00, 0x05, b'a', b'.', b'p', b'n', b'g']);
        assert_eq!(&pkt[15..35], &[0x11u8; 20]);
        assert_eq!(&pkt[35..], &[0x00, 0x00]);
        let back = ToClientAnnounceMedia::deserialize(&pkt).unwrap();
        assert_eq!(back.sha1_digests.len(), 1);
        assert_eq!(back.remote_servers, b"");
    }

    #[test]
    fn test_announce_media_legacy_bytes() {
        let pkt = ToClientAnnounceMedia {
            names_blob: Vec::new(),
            sha1_digests: Vec::new(),
            remote_servers: b"http://example.com".to_vec(),
        }
        .serialize_legacy(&[("a.png", "QUJD")])
        .unwrap();
        // cmd | u16 count 1 | "a.png" | "QUJD" | string16 remote
        assert_eq!(
            pkt,
            [
                &[
                    0x00, 0x3c, 0x00, 0x01, 0x00, 0x05, b'a', b'.', b'p', b'n', b'g',
                    0x00, 0x04, b'Q', b'U', b'J', b'D',
                ][..],
                &[0x00, 0x12],
                b"http://example.com",
            ]
            .concat()
        );
    }

    #[test]
    fn test_hello_roundtrip_bytes() {
        // Hand-computed buffer (upstream serializes u16/u32 big-endian):
        // cmd 0x0002 | ver 29 | compression 0 | proto 39 (0x27) |
        // auth 0x00000103 | string16 len 0
        let buf = [
            0x00, 0x02, // command u16 BE
            29, // serialization_ver
            0x00, 0x00, // unused compression
            0x00, 0x27, // proto version
            0x00, 0x00, 0x01, 0x03, // auth mechs u32 BE
            0x00, 0x00, // empty string16
        ];
        let pkt = ToClientHello::deserialize(&buf).expect("parse");
        assert_eq!(pkt.serialization_ver, 29);
        assert_eq!(pkt.proto_ver, 39);
        assert_eq!(pkt.auth_mechs, 0x103);
        assert_eq!(pkt.unused, Vec::<u8>::new());
        assert_eq!(pkt.serialize().expect("serialize"), buf.to_vec());
    }

    #[test]
    fn test_hello_roundtrip_with_string() {
        let pkt = ToClientHello {
            serialization_ver: 29,
            unused_compression_mode: 0,
            proto_ver: 39,
            auth_mechs: 0x180,
            unused: b"user".to_vec(),
        };
        let buf = pkt.serialize().expect("serialize");
        assert_eq!(&buf[..2], &[0x00, 0x02]);
        // string16: len=4 BE then "user"
        assert_eq!(&buf[buf.len() - 6..], &[0x00, 0x04, b'u', b's', b'e', b'r']);
        let back = ToClientHello::deserialize(&buf).expect("parse");
        assert_eq!(back, pkt);
    }

    #[test]
    fn test_auth_accept_roundtrip_bytes() {
        // cmd 0x0003 | v3f zeros (12) | seed 0x123456789abcdef0 |
        // interval f32 0.1 (BE bits) | sudo mechs 0x01
        let mut buf = vec![0x00, 0x03];
        buf.extend_from_slice(&[0u8; 12]);
        buf.extend_from_slice(&0x1234_5678_9abc_def0u64.to_be_bytes());
        // f32 0.1 big-endian bits
        buf.extend_from_slice(&0.1f32.to_be_bytes());
        buf.extend_from_slice(&1u32.to_be_bytes());
        let pkt = ToClientAuthAccept::deserialize(&buf).expect("parse");
        assert_eq!(pkt.map_seed, 0x1234_5678_9abc_def0);
        assert!((pkt.recommended_send_interval - 0.1).abs() < 1e-9);
        assert_eq!(pkt.auth_mechs_sudo, 1);
        assert_eq!(pkt.serialize(), buf);
    }

    #[test]
    fn test_access_denied_roundtrip_bytes() {
        // cmd 0a 00 | reason 4 | string16 "no" | reconnect 1
        let buf = [0x00, 0x0a, 0x04, 0x00, 0x02, b'n', b'o', 0x01];
        let pkt = ToClientAccessDenied::deserialize(&buf).expect("parse");
        assert_eq!(pkt.reason, 4);
        assert_eq!(pkt.custom_reason, b"no".to_vec());
        assert!(pkt.reconnect);
        assert_eq!(pkt.serialize().expect("serialize"), buf.to_vec());
    }

    #[test]
    fn test_blockdata_roundtrip_bytes() {
        // cmd 20 00 | v3s16 (1,2,3) | payload
        let mut buf = vec![0x00, 0x20];
        buf.extend_from_slice(&1i16.to_be_bytes());
        buf.extend_from_slice(&2i16.to_be_bytes());
        buf.extend_from_slice(&3i16.to_be_bytes());
        buf.extend_from_slice(b"MBDATA");
        let pkt = ToClientBlockData::deserialize(&buf).expect("parse");
        assert_eq!(pkt.pos, V3s16::new(1, 2, 3));
        assert_eq!(pkt.mapblock, b"MBDATA".to_vec());
        assert_eq!(pkt.serialize(), buf);
    }

    #[test]
    fn test_addnode_roundtrip_bytes() {
        // cmd 21 00 | pos (10,-5,3) | param0 0x1234 | p1 0x7f | p2 0x80 | keep 0
        let buf = [
            0x00, 0x21, 0, 10, 0xff, 0xfb, 0, 3, 0x12, 0x34, 0x7f, 0x80, 0x00,
        ];
        let pkt = ToClientAddNode::deserialize(&buf).expect("parse");
        assert_eq!(pkt.pos, V3s16::new(10, -5, 3));
        assert_eq!(pkt.param0, 0x1234);
        assert_eq!(pkt.param1, 0x7f);
        assert_eq!(pkt.param2, 0x80);
        assert_eq!(pkt.keep_metadata, 0);
        assert_eq!(pkt.serialize(), buf.to_vec());
    }

    #[test]
    fn test_removenode_roundtrip_bytes() {
        let buf = [0x00, 0x22, 0x80, 0x00, 0x00, 0x00, 0x00, 0x07];
        let pkt = ToClientRemoveNode::deserialize(&buf).expect("parse");
        assert_eq!(pkt.pos, V3s16::new(-32768, 0, 7));
        assert_eq!(pkt.serialize(), buf.to_vec());
    }

    #[test]
    fn test_inventory_roundtrip_bytes() {
        // cmd 27 00 | u32 len LE | payload | skip_wield_anim 1
        let mut buf = vec![0x00, 0x27];
        buf.extend_from_slice(&5u32.to_be_bytes());
        buf.extend_from_slice(b"INV\0\0");
        buf.push(0x01);
        let pkt = ToClientInventory::deserialize(&buf).expect("parse");
        assert_eq!(pkt.inventory, b"INV\0\0".to_vec());
        assert!(pkt.skip_wield_anim);
        assert_eq!(pkt.serialize().expect("serialize"), buf);

        // legacy form: raw string, no bool
        let legacy = ToClientInventory {
            inventory: b"INV".to_vec(),
            skip_wield_anim: false,
        }
        .serialize_legacy();
        assert_eq!(&legacy[..2], &[0x00, 0x27]);
        assert_eq!(&legacy[2..], b"INV");
    }

    #[test]
    fn test_move_player_roundtrip_bytes() {
        // cmd 34 00 | pos f32 (1.5, 2.5, 3.5) | pitch 0.25 | yaw 6.25
        let mut buf = vec![0x00, 0x34];
        buf.extend_from_slice(&1.5f32.to_be_bytes());
        buf.extend_from_slice(&2.5f32.to_be_bytes());
        buf.extend_from_slice(&3.5f32.to_be_bytes());
        buf.extend_from_slice(&0.25f32.to_be_bytes());
        buf.extend_from_slice(&6.25f32.to_be_bytes());
        let pkt = ToClientMovePlayer::deserialize(&buf).expect("parse");
        assert_eq!(pkt.position, V3f::new(1.5, 2.5, 3.5));
        assert_eq!(pkt.pitch, 0.25);
        assert_eq!(pkt.yaw, 6.25);
        assert_eq!(pkt.serialize(), buf);
    }

    #[test]
    fn test_init_roundtrip_bytes() {
        // cmd 02 00 | ver 29 | unused 0 | min 37 | max 39 | string16 "player"
        let mut buf = vec![0x00, 0x02, 29, 0x00, 0x00, 0x00, 37, 0x00, 39, 0x00, 0x06];
        buf.extend_from_slice(b"player");
        let pkt = ToServerInit::deserialize(&buf).expect("parse");
        assert_eq!(pkt.serialization_ver, 29);
        assert_eq!(pkt.min_proto_ver, 37);
        assert_eq!(pkt.max_proto_ver, 39);
        assert_eq!(pkt.player_name, b"player".to_vec());
        assert_eq!(pkt.serialize().expect("serialize"), buf);
    }

    #[test]
    fn test_init2_roundtrip_bytes() {
        // bare form: cmd only
        let buf = [0x00, 0x11];
        let pkt = ToServerInit2::deserialize(&buf).expect("parse");
        assert_eq!(pkt.lang, None);
        assert_eq!(pkt.serialize().expect("serialize"), buf.to_vec());

        // with language string
        let buf = vec![0x00, 0x11, 0x00, 0x02, b'd', b'e'];
        let pkt = ToServerInit2::deserialize(&buf).expect("parse");
        assert_eq!(pkt.lang, Some(b"de".to_vec()));
        assert_eq!(pkt.serialize().expect("serialize"), buf);
    }

    #[test]
    fn test_movement_roundtrip_bytes() {
        // cmd 45 00 | 12 plain f32 (upstream writes plain f32, not f1000)
        let mut buf = vec![0x00, 0x45];
        let vals = [
            1.5f32, 2.0, 3.25, 4.0, 1.4, 7.0, 6.0, 6.5, 1.0, 0.5, 0.25, 9.8,
        ];
        for v in vals {
            buf.extend_from_slice(&v.to_be_bytes());
        }
        let pkt = ToClientMovement::deserialize(&buf).expect("parse");
        assert_eq!(pkt.values, vals);
        assert_eq!(pkt.serialize(), buf);
    }

    #[test]
    fn test_csm_restriction_flags_roundtrip_bytes() {
        // cmd 2A 00 | u64 flags BE | u32 noderange BE (NetworkPacket >>/<<
        // write big-endian, like every other scalar in the packet layer)
        let flags: u64 = 0x20 | 0x10; // CSM_RF_READ_PLAYERINFO | CSM_RF_LOOKUP_NODES
        let noderange: u32 = 8;
        let mut buf = vec![0x00, 0x2A];
        buf.extend_from_slice(&flags.to_be_bytes());
        buf.extend_from_slice(&noderange.to_be_bytes());
        let pkt = ToClientCsmRestrictionFlags::deserialize(&buf).expect("parse");
        assert_eq!(pkt.flags, 0x30);
        assert_eq!(pkt.noderange, 8);
        assert_eq!(pkt.serialize(), buf);
        // Upstream default settings: flags 62, noderange 0.
        let def = ToClientCsmRestrictionFlags { flags: 62, noderange: 0 };
        let def_buf = def.serialize();
        assert_eq!(&def_buf[..2], &[0x00, 0x2A]);
        assert_eq!(&def_buf[2..10], &62u64.to_be_bytes());
        assert_eq!(&def_buf[10..14], &0u32.to_be_bytes());
    }

    #[test]
    fn test_networkpacket_forge_and_raw() {
        let mut pkt = NetworkPacket::new(0x1234);
        pkt.put_u8(0xaa).put_u16(0x0102).put_f32(1.0);
        let forged = pkt.old_forge_packet();
        assert_eq!(&forged[..2], &[0x12, 0x34]);
        let mut back = NetworkPacket::put_raw_packet(&forged, 7).expect("raw");
        assert_eq!(back.get_command(), 0x1234);
        assert_eq!(back.get_peer_id(), 7);
        assert_eq!(back.get_u8().expect("u8"), 0xaa);
        assert_eq!(back.get_u16().expect("u16"), 0x0102);
        assert_eq!(back.get_f32().expect("f32"), 1.0);
    }

    #[test]
    fn test_read_outside_packet() {
        let mut pkt = NetworkPacket::new(1);
        pkt.put_u8(1);
        assert!(pkt.get_u16().is_err());
    }
}
