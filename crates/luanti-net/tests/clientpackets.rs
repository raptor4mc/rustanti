// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2015 nerzhul, Loic Blot <loic.blot@unix-experience.fr>
//
// Byte-exact forged-packet tests for the TOCLIENT_* parse surface
// (clientpackets.rs, port of clientpackethandler.cpp).

#![allow(clippy::unwrap_used, clippy::expect_used)]
#![allow(clippy::field_reassign_with_default)]

use luanti_net::clientpackets::*;
use luanti_net::serverhandler::{AccessDeniedCode, AuthMechanism};
use luanti_net::serverpackets::{
    PacketResult, ToClientHello, ToClientMovePlayer,
};
use luanti_util::vector::{V2f, V3f, V3s16};

/* Recording sink (like ServerPacketHandlerEnv test envs) */

#[derive(Default)]
struct RecordingSink {
    proto_ver: u16,
    chosen_mech: u32,
    allow_login_or_register: u8,
    log: Vec<String>,
    hello: Option<ToClientHello>,
    auth_accept: Option<luanti_net::serverpackets::ToClientAuthAccept>,
    access_denied: Vec<AccessDeniedInfo>,
    srp: Option<(Vec<u8>, Vec<u8>)>,
    block: Option<(V3s16, Vec<u8>)>,
    inventory: Option<(Vec<u8>, bool)>,
    chat: Vec<ChatMessageWire>,
    move_player: Option<ToClientMovePlayer>,
    item_def: Option<Vec<u8>>,
    node_def: Option<Vec<u8>>,
    media_announce: Option<(Vec<MediaFileAnnounce>, Vec<String>)>,
    media: Option<(u16, u16, Vec<MediaFileData>)>,
    formspec: Option<(Vec<u8>, Vec<u8>)>,
    play_sound: Option<PlaySoundParams>,
    hud_add: Option<HudAddParams>,
    hud_rm: Option<u32>,
    sky: Option<SkyboxParams>,
    sun: Option<SunParams>,
    moon: Option<MoonParams>,
    stars: Option<StarParams>,
    clouds: Option<CloudParams>,
    spawner: Option<(ParticleSpawnerParams, u32, u16)>,
    particle: Option<ParticleParams>,
    deathscreen: bool,
    disconnected: bool,
    init2_lang: Option<String>,
}

impl ClientPacketSink for RecordingSink {
    fn net_proto_version(&self) -> u16 {
        self.proto_ver
    }
    fn chosen_auth_mech(&self) -> u32 {
        self.chosen_mech
    }
    fn allow_login_or_register(&self) -> u8 {
        self.allow_login_or_register
    }
    fn warn(&mut self, message: &str) {
        self.log.push(format!("warn: {message}"));
    }
    fn disconnect(&mut self) {
        self.disconnected = true;
    }
    fn start_auth(&mut self, mech: u32) {
        self.log.push(format!("start_auth {}", mech));
    }
    fn send_init2(&mut self, lang: &str) {
        self.init2_lang = Some(lang.to_string());
    }
    fn set_state_lc_init(&mut self) {
        self.log.push("state LC_Init".into());
    }
    fn hello(&mut self, pkt: &ToClientHello) {
        self.hello = Some(pkt.clone());
    }
    fn auth_accept(&mut self, pkt: &luanti_net::serverpackets::ToClientAuthAccept) {
        self.auth_accept = Some(pkt.clone());
    }
    fn access_denied(&mut self, info: &AccessDeniedInfo) {
        self.access_denied.push(info.clone());
    }
    fn srp_bytes_s_b(&mut self, salt: &[u8], bytes_b: &[u8]) {
        self.srp = Some((salt.to_vec(), bytes_b.to_vec()));
    }
    fn block_data(&mut self, pos: V3s16, mapblock: &[u8]) {
        self.block = Some((pos, mapblock.to_vec()));
    }
    fn inventory(&mut self, inventory: &[u8], skip_wield_anim: bool) {
        self.inventory = Some((inventory.to_vec(), skip_wield_anim));
    }
    fn chat_message(&mut self, msg: &ChatMessageWire) {
        self.chat.push(msg.clone());
    }
    fn move_player(&mut self, pkt: &ToClientMovePlayer) {
        self.move_player = Some(pkt.clone());
    }
    fn deathscreen_legacy(&mut self) {
        self.deathscreen = true;
    }
    fn item_def(&mut self, decompressed: &[u8]) {
        self.item_def = Some(decompressed.to_vec());
    }
    fn node_def(&mut self, decompressed: &[u8]) {
        self.node_def = Some(decompressed.to_vec());
    }
    fn announce_media(&mut self, files: &[MediaFileAnnounce], remote_servers: &[String]) {
        self.media_announce = Some((files.to_vec(), remote_servers.to_vec()));
    }
    fn media(&mut self, num_bunches: u16, bunch_i: u16, files: &[MediaFileData]) {
        self.media = Some((num_bunches, bunch_i, files.to_vec()));
    }
    fn show_formspec(&mut self, formspec: &[u8], formname: &[u8]) {
        self.formspec = Some((formspec.to_vec(), formname.to_vec()));
    }
    fn play_sound(&mut self, spec: &PlaySoundParams) {
        self.play_sound = Some(spec.clone());
    }
    fn hud_add(&mut self, hud: &HudAddParams) {
        self.hud_add = Some(hud.clone());
    }
    fn hud_remove(&mut self, server_id: u32) {
        self.hud_rm = Some(server_id);
    }
    fn set_sky(&mut self, sky: &SkyboxParams) {
        self.sky = Some(sky.clone());
    }
    fn set_sun(&mut self, sun: &SunParams) {
        self.sun = Some(sun.clone());
    }
    fn set_moon(&mut self, moon: &MoonParams) {
        self.moon = Some(moon.clone());
    }
    fn set_stars(&mut self, stars: &StarParams) {
        self.stars = Some(stars.clone());
    }
    fn cloud_params(&mut self, params: &CloudParams) {
        self.clouds = Some(*params);
    }
    fn spawn_particle(&mut self, particle: &ParticleParams) {
        self.particle = Some(particle.clone());
    }
    fn add_particle_spawner(&mut self, params: &ParticleSpawnerParams, server_id: u32, attached_id: u16) {
        self.spawner = Some((params.clone(), server_id, attached_id));
    }
}

/* Forge helpers (hand-built buffers) */

fn forge(command: u16, payload: &[u8]) -> Vec<u8> {
    let mut out = command.to_be_bytes().to_vec();
    out.extend_from_slice(payload);
    out
}

fn put_u8(b: &mut Vec<u8>, v: u8) {
    b.push(v);
}
fn put_u16(b: &mut Vec<u8>, v: u16) {
    b.extend_from_slice(&v.to_be_bytes());
}
fn put_s16(b: &mut Vec<u8>, v: i16) {
    b.extend_from_slice(&v.to_be_bytes());
}
fn put_u32(b: &mut Vec<u8>, v: u32) {
    b.extend_from_slice(&v.to_be_bytes());
}
fn put_u64(b: &mut Vec<u8>, v: u64) {
    b.extend_from_slice(&v.to_be_bytes());
}
fn put_f32(b: &mut Vec<u8>, v: f32) {
    b.extend_from_slice(&v.to_be_bytes());
}
fn put_string16(b: &mut Vec<u8>, s: &[u8]) {
    put_u16(b, s.len() as u16);
    b.extend_from_slice(s);
}
fn put_wstring(b: &mut Vec<u8>, s: &[u16]) {
    put_u16(b, s.len() as u16);
    for &c in s {
        put_u16(b, c);
    }
}
fn put_long_string(b: &mut Vec<u8>, s: &[u8]) {
    put_u32(b, s.len() as u32);
    b.extend_from_slice(s);
}

fn run(sink: &mut RecordingSink, command: u16, payload: &[u8]) -> PacketResult<()> {
    let pkt = luanti_net::serverpackets::NetworkPacket::put_raw_packet(
        &forge(command, payload),
        1,
    )?;
    handle_command(sink, &pkt)
}

/* Hello */

#[test]
fn test_hello() {
    let mut payload = Vec::new();
    put_u8(&mut payload, 29); // serialization_ver
    put_u16(&mut payload, 0); // unused compression mode
    put_u16(&mut payload, 55); // proto_ver
    put_u32(&mut payload, AuthMechanism::SRP.bits());
    put_string16(&mut payload, b"bob");

    let mut sink = RecordingSink::default();
    run(&mut sink, TOCLIENT_HELLO, &payload).unwrap();
    let hello = sink.hello.unwrap();
    assert_eq!(hello.serialization_ver, 29);
    assert_eq!(hello.proto_ver, 55);
    assert_eq!(hello.auth_mechs, AuthMechanism::SRP.bits());
    assert_eq!(hello.unused, b"bob".to_vec());
    // choseAuthMech: SRP bit set -> start auth with SRP
    assert_eq!(sink.log, vec!["start_auth 2"]);
    assert!(!sink.disconnected);
}

#[test]
fn test_hello_unsupported_ser_ver_ignored() {
    let mut payload = Vec::new();
    put_u8(&mut payload, 30); // > SER_FMT_VER_HIGHEST_READ
    put_u16(&mut payload, 0);
    put_u16(&mut payload, 55);
    put_u32(&mut payload, AuthMechanism::SRP.bits());
    put_string16(&mut payload, b"");

    let mut sink = RecordingSink::default();
    run(&mut sink, TOCLIENT_HELLO, &payload).unwrap();
    assert!(sink.hello.is_none());
    assert!(sink
        .log
        .iter()
        .any(|l| l.contains("unsupported serialization_ver=30")));
}

#[test]
fn test_hello_no_auth_mech_disconnects() {
    let mut payload = Vec::new();
    put_u8(&mut payload, 29);
    put_u16(&mut payload, 0);
    put_u16(&mut payload, 55);
    put_u32(&mut payload, 0); // no mechanisms
    put_string16(&mut payload, b"");

    let mut sink = RecordingSink::default();
    run(&mut sink, TOCLIENT_HELLO, &payload).unwrap();
    assert!(sink.disconnected);
    assert_eq!(
        sink.access_denied.last().unwrap().reason,
        "Unknown"
    );
}

/* AuthAccept */

#[test]
fn test_auth_accept() {
    let mut payload = Vec::new();
    // v3f unused (BE f32s)
    put_f32(&mut payload, 1.0);
    put_f32(&mut payload, 2.0);
    put_f32(&mut payload, 3.0);
    put_u64(&mut payload, 0x1234_5678_9abc_def0); // map seed
    put_f32(&mut payload, 0.1); // recommended send interval
    put_u32(&mut payload, AuthMechanism::FIRST_SRP.bits()); // sudo mechs

    let mut sink = RecordingSink::default();
    run(&mut sink, TOCLIENT_AUTH_ACCEPT, &payload).unwrap();
    let auth = sink.auth_accept.unwrap();
    assert_eq!(auth.map_seed, 0x1234_5678_9abc_def0);
    assert!((auth.recommended_send_interval - 0.1).abs() < 1e-6);
    assert_eq!(auth.auth_mechs_sudo, 4);
    assert_eq!(sink.init2_lang.as_deref(), Some(""));
    assert!(sink.log.contains(&"state LC_Init".to_string()));
}

/* AccessDenied (+ all reason codes) */

#[test]
fn test_access_denied_all_reason_codes() {
    let mut sink = RecordingSink::default();
    for code in 0u8..AccessDeniedCode::Max as u8 {
        // custom string (10) carries a payload; others rely on the table
        let mut payload = Vec::new();
        if code == AccessDeniedCode::CustomString as u8 {
            put_u8(&mut payload, code);
            put_string16(&mut payload, b"custom reason here");
            put_u8(&mut payload, 1);
        } else {
            put_u8(&mut payload, code);
        }
        run(&mut sink, TOCLIENT_ACCESS_DENIED, &payload).unwrap();
    }

    for (i, info) in sink.access_denied.iter().enumerate() {
        let code = i as u8;
        assert_eq!(info.deny_code, Some(code));
        if code == AccessDeniedCode::CustomString as u8 {
            assert_eq!(info.reason, "custom reason here");
            assert!(info.reconnect);
        } else {
            assert_eq!(
                info.reason,
                access_denied_string(code).unwrap(),
                "code {code}"
            );
        }
    }
    // TooManyUsers always reconnects
    assert!(sink.access_denied[AccessDeniedCode::TooManyUsers as usize].reconnect);
    // and reconnect = 1 (needs an empty custom string before the flag)
    let mut payload = Vec::new();
    put_u8(&mut payload, AccessDeniedCode::WrongPassword as u8);
    put_string16(&mut payload, b"");
    put_u8(&mut payload, 1);
    run(&mut sink, TOCLIENT_ACCESS_DENIED, &payload).unwrap();
    let info = sink.access_denied.last().unwrap();
    assert_eq!(info.reason, "Invalid password");
    assert!(info.reconnect);
    // and reconnect = 0
    let mut payload = Vec::new();
    put_u8(&mut payload, AccessDeniedCode::WrongPassword as u8);
    put_string16(&mut payload, b"");
    put_u8(&mut payload, 0);
    run(&mut sink, TOCLIENT_ACCESS_DENIED, &payload).unwrap();
    assert!(!sink.access_denied.last().unwrap().reconnect);
}

#[test]
fn test_access_denied_unknown_code() {
    let mut payload = Vec::new();
    put_u8(&mut payload, AccessDeniedCode::Max as u8 + 3);
    let mut sink = RecordingSink::default();
    run(&mut sink, TOCLIENT_ACCESS_DENIED, &payload).unwrap();
    assert_eq!(
        sink.access_denied.last().unwrap().reason,
        "Unknown disconnect reason."
    );
}

#[test]
fn test_access_denied_legacy_wide_string() {
    // TOCLIENT_ACCESS_DENIED_LEGACY (0x35): u16 length + u16 code units
    let msg: Vec<u16> = "ACCESSDENIED".encode_utf16().collect();
    let mut payload = Vec::new();
    put_wstring(&mut payload, &msg);

    let mut sink = RecordingSink::default();
    run(&mut sink, TOCLIENT_ACCESS_DENIED_LEGACY, &payload).unwrap();
    let info = sink.access_denied.last().unwrap();
    assert_eq!(info.deny_code, None);
    assert_eq!(info.reason, "ACCESSDENIED");
}

/* SRP bytes S_B */

#[test]
fn test_srp_bytes_s_b() {
    let mut payload = Vec::new();
    let salt = vec![0xde_u8, 0xad, 0xbe, 0xef, 0x01, 0x23, 0x45, 0x67];
    let bytes_b: Vec<u8> = (0u8..=31).collect();
    put_string16(&mut payload, &salt);
    put_string16(&mut payload, &bytes_b);

    let mut sink = RecordingSink::default();
    sink.chosen_mech = AuthMechanism::SRP.bits();
    run(&mut sink, TOCLIENT_SRP_BYTES_S_B, &payload).unwrap();
    assert_eq!(sink.srp.as_ref().unwrap().0, salt);
    assert_eq!(sink.srp.as_ref().unwrap().1, bytes_b);

    // gated: must be ignored when no auth was chosen
    let mut sink = RecordingSink::default();
    sink.chosen_mech = AuthMechanism::NONE.bits();
    run(&mut sink, TOCLIENT_SRP_BYTES_S_B, &payload).unwrap();
    assert!(sink.srp.is_none());
    assert!(sink
        .log
        .iter()
        .any(|l| l.contains("wasn't supposed to")));
}

/* MovePlayer */

#[test]
fn test_move_player() {
    // v38+ (well before): plain f32 position bits quirk
    let mut payload = Vec::new();
    put_f32(&mut payload, 16.0); // pos.x (BS-space)
    put_f32(&mut payload, -32.5);
    put_f32(&mut payload, 1.0);
    put_f32(&mut payload, 0.75); // pitch
    put_f32(&mut payload, -180.0); // yaw

    let mut sink = RecordingSink::default();
    run(&mut sink, TOCLIENT_MOVE_PLAYER, &payload).unwrap();
    let mp = sink.move_player.unwrap();
    assert_eq!(mp.position, V3f::new(16.0, -32.5, 1.0));
    assert!((mp.pitch - 0.75).abs() < 1e-6);
    assert!((mp.yaw + 180.0).abs() < 1e-6);
}

/* ChatMessage */

#[test]
fn test_chat_message_wstring_wire() {
    let mut payload = Vec::new();
    put_u8(&mut payload, 1); // version
    put_u8(&mut payload, CHATMESSAGE_TYPE_NORMAL);
    put_wstring(&mut payload, &[0x53, 0x6f, 0x6d, 0x65]); // "Some"
    put_wstring(
        &mut payload,
        // "héllo" as u16 code units (non-ASCII exercises the BE code units)
        &[0x68, 0xe9, 0x6c, 0x6c, 0x6f],
    );
    put_u64(&mut payload, 1_760_000_000);

    let mut sink = RecordingSink::default();
    run(&mut sink, TOCLIENT_CHAT_MESSAGE, &payload).unwrap();
    let msg = sink.chat.last().unwrap();
    assert_eq!(msg.message_type, CHATMESSAGE_TYPE_NORMAL);
    assert_eq!(msg.sender_utf8(), "Some");
    assert_eq!(msg.message_utf8(), "h\u{e9}llo");
    assert_eq!(msg.timestamp, 1_760_000_000);
}

#[test]
fn test_chat_message_version_gate() {
    let mut payload = Vec::new();
    put_u8(&mut payload, 2); // wrong version
    put_u8(&mut payload, CHATMESSAGE_TYPE_NORMAL);
    let mut sink = RecordingSink::default();
    run(&mut sink, TOCLIENT_CHAT_MESSAGE, &payload).unwrap();
    assert!(sink.chat.is_empty());

    let mut payload = Vec::new();
    put_u8(&mut payload, 1);
    put_u8(&mut payload, CHATMESSAGE_TYPE_MAX); // out of range type
    let mut sink = RecordingSink::default();
    run(&mut sink, TOCLIENT_CHAT_MESSAGE, &payload).unwrap();
    assert!(sink.chat.is_empty());
}

/* ItemDef bulk (zlib blob, hand-compressed) */

fn zlib_compress(data: &[u8]) -> Vec<u8> {
    use flate2::write::ZlibEncoder;
    use std::io::Write;
    let mut e = ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    e.write_all(data).unwrap();
    e.finish().unwrap()
}

#[test]
fn test_itemdef_bulk_zlib_and_zstd_selection() {
    let blob = b"ItemDef blob\x01\x02\x00\xff binary-ish";

    // proto < 48 -> zlib
    let mut payload = Vec::new();
    put_long_string(&mut payload, &zlib_compress(blob));
    let mut sink = RecordingSink::default();
    sink.proto_ver = 39;
    run(&mut sink, TOCLIENT_ITEMDEF, &payload).unwrap();
    assert_eq!(sink.item_def.as_ref().unwrap(), &blob.to_vec());

    // proto >= 48 -> zstd
    let compressed = zstd::encode_all(std::io::Cursor::new(blob), 3).unwrap();
    let mut payload = Vec::new();
    put_long_string(&mut payload, &compressed);
    let mut sink = RecordingSink::default();
    sink.proto_ver = 55;
    run(&mut sink, TOCLIENT_ITEMDEF, &payload).unwrap();
    assert_eq!(sink.item_def.as_ref().unwrap(), &blob.to_vec());

    // nodedef follows the same selection
    let mut payload = Vec::new();
    put_long_string(&mut payload, &zlib_compress(blob));
    let mut sink = RecordingSink::default();
    sink.proto_ver = 40;
    run(&mut sink, TOCLIENT_NODEDEF, &payload).unwrap();
    assert_eq!(sink.node_def.as_ref().unwrap(), &blob.to_vec());
}

/* Inventory */

#[test]
fn test_inventory() {
    let inv = b"main 9 1\n0 default:stick 3";
    // proto > 51: long string + bool
    let mut payload = Vec::new();
    put_long_string(&mut payload, inv);
    put_u8(&mut payload, 1);
    let mut sink = RecordingSink::default();
    sink.proto_ver = 55;
    run(&mut sink, TOCLIENT_INVENTORY, &payload).unwrap();
    assert_eq!(sink.inventory.as_ref().unwrap(), &(inv.to_vec(), true));

    // proto <= 51: raw remainder, no bool
    let mut sink = RecordingSink::default();
    sink.proto_ver = 37;
    run(&mut sink, TOCLIENT_INVENTORY, inv).unwrap();
    assert_eq!(sink.inventory.as_ref().unwrap(), &(inv.to_vec(), false));
}

/* ShowFormSpec */

#[test]
fn test_show_formspec() {
    let mut payload = Vec::new();
    let fs = b"size[8,9]list[current_player;main;0,4;8,4;]";
    put_long_string(&mut payload, fs);
    put_string16(&mut payload, b"mymod:chest");

    let mut sink = RecordingSink::default();
    run(&mut sink, TOCLIENT_SHOW_FORMSPEC, &payload).unwrap();
    assert_eq!(sink.formspec.as_ref().unwrap().0, fs.to_vec());
    assert_eq!(sink.formspec.as_ref().unwrap().1, b"mymod:chest".to_vec());
}

/* BlockData header */

#[test]
fn test_block_data_header() {
    let mut payload = Vec::new();
    put_u16(&mut payload, 0xFFFD); // -3 as u16 (BE v3s16 wire)
    put_u16(&mut payload, 0);
    put_u16(&mut payload, 10);
    let mapblock: Vec<u8> = (0u8..=199).collect();
    payload.extend_from_slice(&mapblock);

    let mut sink = RecordingSink::default();
    run(&mut sink, TOCLIENT_BLOCKDATA, &payload).unwrap();
    let (pos, blob) = sink.block.as_ref().unwrap();
    assert_eq!(*pos, V3s16::new(-3, 0, 10));
    assert_eq!(blob, &mapblock);
}

#[test]
fn test_block_data_too_small_ignored() {
    let mut sink = RecordingSink::default();
    run(&mut sink, TOCLIENT_BLOCKDATA, &[0u8; 5]).unwrap();
    assert!(sink.block.is_none());
}

#[test]
fn test_block_data_over_max_limit_ignored() {
    let mut payload = Vec::new();
    put_u16(&mut payload, 40000 / 16 + 1); // beyond MAX_MAP_GENERATION_LIMIT/BS
    put_u16(&mut payload, 0);
    put_u16(&mut payload, 0);
    payload.extend_from_slice(&[0u8; 64]);

    let mut sink = RecordingSink::default();
    run(&mut sink, TOCLIENT_BLOCKDATA, &payload).unwrap();
    assert!(sink.block.is_none());
    assert!(sink.log.iter().any(|l| l.contains("invalid position")));
}

/* Media announcement */

#[test]
fn test_announce_media_modern() {
    // proto >= 48: zstd-compressed name table (u32 count + string16s)
    let mut names_blob = Vec::new();
    put_u32(&mut names_blob, 2);
    put_string16(&mut names_blob, b"default_stone.png");
    put_string16(&mut names_blob, b"default_dirt.png");
    let compressed = zstd::encode_all(std::io::Cursor::new(&names_blob), 3).unwrap();

    let mut payload = Vec::new();
    put_long_string(&mut payload, &compressed);
    put_u8(&mut payload, 0xaa); // sha1[0]
    payload.extend_from_slice(&[1u8; 19]);
    put_u8(&mut payload, 0xbb);
    payload.extend_from_slice(&[2u8; 19]);
    put_string16(&mut payload, b"http://media.example.com, http://mirror.example.com");

    let mut sink = RecordingSink::default();
    sink.proto_ver = 55;
    run(&mut sink, TOCLIENT_ANNOUNCE_MEDIA, &payload).unwrap();
    let (files, servers) = sink.media_announce.as_ref().unwrap();
    assert_eq!(files.len(), 2);
    assert_eq!(files[0].name, b"default_stone.png".to_vec());
    assert_eq!(files[0].sha1_raw.len(), SHA1_LEN);
    assert_eq!(files[0].sha1_raw[0], 0xaa);
    assert_eq!(files[1].name, b"default_dirt.png".to_vec());
    assert_eq!(
        servers,
        &["http://media.example.com".to_string(), "http://mirror.example.com".to_string()]
    );
}

#[test]
fn test_announce_media_legacy_base64() {
    use luanti_util::base64::base64_encode;
    let mut payload = Vec::new();
    put_u16(&mut payload, 1); // num files
    put_string16(&mut payload, b"default_wood.png");
    put_string16(&mut payload, base64_encode(&[3u8; 20]).as_bytes());
    put_string16(&mut payload, b"");

    let mut sink = RecordingSink::default();
    sink.proto_ver = 37;
    run(&mut sink, TOCLIENT_ANNOUNCE_MEDIA, &payload).unwrap();
    let (files, servers) = sink.media_announce.as_ref().unwrap();
    assert_eq!(files[0].name, b"default_wood.png".to_vec());
    assert_eq!(files[0].sha1_raw, vec![3u8; 20]);
    assert!(servers.is_empty());
}

#[test]
fn test_media_bunch() {
    let data = b"PNGDATA\x00\x01";
    let compressed = zstd::encode_all(std::io::Cursor::new(data), 3).unwrap();

    let mut payload = Vec::new();
    put_u16(&mut payload, 3); // num_bunches
    put_u16(&mut payload, 1); // bunch_i
    put_u32(&mut payload, 1); // num_files
    put_string16(&mut payload, b"default_stone.png");
    put_long_string(&mut payload, &compressed);

    let mut sink = RecordingSink::default();
    sink.proto_ver = 55;
    run(&mut sink, TOCLIENT_MEDIA, &payload).unwrap();
    let (nb, bi, files) = sink.media.as_ref().unwrap();
    assert_eq!((*nb, *bi), (3, 1));
    assert_eq!(files[0].name, b"default_stone.png".to_vec());
    assert_eq!(files[0].data, data.to_vec());
}

/* Sound */

#[test]
fn test_play_sound() {
    let mut payload = Vec::new();
    put_u32(&mut payload, 0xffff_fffe); // server_id (s32 -2)
    put_string16(&mut payload, b"default_place_node_hard");
    put_f32(&mut payload, 0.6); // gain
    put_u8(&mut payload, 1); // SoundLocation::Position
    put_f32(&mut payload, 16.0); // pos (BS-space)
    put_f32(&mut payload, 0.0);
    put_f32(&mut payload, -48.0);
    put_u16(&mut payload, 0); // object_id
    put_u8(&mut payload, 0); // loop
    put_f32(&mut payload, 0.0); // fade
    put_f32(&mut payload, 1.0); // pitch
    put_u8(&mut payload, 1); // ephemeral (>= 5.2.0-dev)
    put_f32(&mut payload, 1.5); // start_time (>= 5.8.0-dev)

    let mut sink = RecordingSink::default();
    run(&mut sink, TOCLIENT_PLAY_SOUND, &payload).unwrap();
    let s = sink.play_sound.unwrap();
    assert_eq!(s.server_id, -2);
    assert_eq!(s.name, b"default_place_node_hard".to_vec());
    assert!((s.gain - 0.6).abs() < 1e-6);
    assert_eq!(s.location_kind(), Some(SoundLocation::Position));
    assert_eq!(s.pos, V3f::new(16.0, 0.0, -48.0));
    assert!(s.ephemeral);
    assert!((s.start_time - 1.5).abs() < 1e-6);

    // unknown location byte maps to None
    let mut payload = Vec::new();
    put_u32(&mut payload, 1);
    put_string16(&mut payload, b"x");
    put_f32(&mut payload, 1.0);
    put_u8(&mut payload, 9); // unknown SoundLocation
    put_f32(&mut payload, 0.0);
    put_f32(&mut payload, 0.0);
    put_f32(&mut payload, 0.0);
    put_u16(&mut payload, 0);
    put_u8(&mut payload, 0);
    put_f32(&mut payload, 0.0);
    put_f32(&mut payload, 1.0);
    let mut sink = RecordingSink::default();
    run(&mut sink, TOCLIENT_PLAY_SOUND, &payload).unwrap();
    assert_eq!(sink.play_sound.unwrap().location_kind(), None);
}

/* HUD */

#[test]
fn test_hudadd_with_modern_size_and_tail() {
    let mut payload = Vec::new();
    put_u32(&mut payload, 7); // server_id
    put_u8(&mut payload, 0); // type (offscreen)
    put_f32(&mut payload, 0.5); // pos
    put_f32(&mut payload, 0.5);
    put_string16(&mut payload, b"crosshair");
    put_f32(&mut payload, 1.0); // scale
    put_f32(&mut payload, 1.0);
    put_string16(&mut payload, b"hp"); // text
    put_u32(&mut payload, 42); // number
    put_u32(&mut payload, 3); // item
    put_u32(&mut payload, 1); // dir
    put_f32(&mut payload, 0.0); // align
    put_f32(&mut payload, 0.0);
    put_f32(&mut payload, 0.0); // offset
    put_f32(&mut payload, 0.0);
    put_f32(&mut payload, 0.0); // world_pos (v3f)
    put_f32(&mut payload, 0.0);
    put_f32(&mut payload, 0.0);
    put_f32(&mut payload, 0.0); // size (v2f, proto >= 52)
    put_f32(&mut payload, 0.0);
    put_s16(&mut payload, -100); // z_index
    put_string16(&mut payload, b"text2"); // text2
    put_u32(&mut payload, 0x1234); // style
    put_u8(&mut payload, 3); // flags -> hideable = 1

    let mut sink = RecordingSink::default();
    sink.proto_ver = 55;
    run(&mut sink, TOCLIENT_HUDADD, &payload).unwrap();
    let h = sink.hud_add.unwrap();
    assert_eq!(h.server_id, 7);
    assert_eq!(h.pos, V2f::new(0.5, 0.5));
    assert_eq!(h.name, b"crosshair".to_vec());
    assert_eq!(h.number, 42);
    assert_eq!(h.z_index, -100);
    assert_eq!(h.text2, b"text2".to_vec());
    assert_eq!(h.style, 0x1234);
    assert_eq!(h.hideable, 1);
}

#[test]
fn test_hudadd_legacy_size_format() {
    let mut payload = Vec::new();
    put_u32(&mut payload, 1);
    put_u8(&mut payload, 2);
    put_f32(&mut payload, 0.0);
    put_f32(&mut payload, 0.0);
    put_string16(&mut payload, b"");
    put_f32(&mut payload, 0.0);
    put_f32(&mut payload, 0.0);
    put_string16(&mut payload, b"");
    put_u32(&mut payload, 0);
    put_u32(&mut payload, 0);
    put_u32(&mut payload, 0);
    put_f32(&mut payload, 0.0); // align
    put_f32(&mut payload, 0.0);
    put_f32(&mut payload, 0.0); // offset
    put_f32(&mut payload, 0.0);
    put_f32(&mut payload, 0.0); // world_pos (v3f)
    put_f32(&mut payload, 0.0);
    put_f32(&mut payload, 0.0);
    // proto < 52: size as v2s32
    put_u32(&mut payload, 100);
    put_u32(&mut payload, 200);

    let mut sink = RecordingSink::default();
    sink.proto_ver = 37;
    run(&mut sink, TOCLIENT_HUDADD, &payload).unwrap();
    let h = sink.hud_add.unwrap();
    assert_eq!(h.size, V2f::new(100.0, 200.0));
    assert_eq!(h.z_index, 0);
    assert!(h.text2.is_empty());
    assert_eq!(h.style, 0);
}

#[test]
fn test_hudrm_and_deathscreen() {
    let mut payload = Vec::new();
    put_u32(&mut payload, 555);
    let mut sink = RecordingSink::default();
    run(&mut sink, TOCLIENT_HUDRM, &payload).unwrap();
    assert_eq!(sink.hud_rm, Some(555));

    let mut sink = RecordingSink::default();
    run(&mut sink, TOCLIENT_DEATHSCREEN_LEGACY, &[]).unwrap();
    assert!(sink.deathscreen);
}

/* Sky */

#[test]
fn test_set_sky_modern_regular() {
    let mut payload = Vec::new();
    put_u32(&mut payload, 0xFF61B5F5); // bgcolor
    put_string16(&mut payload, b"regular");
    put_u8(&mut payload, 1); // clouds
    put_u32(&mut payload, 0xFFF47D1D); // fog_sun_tint
    put_u32(&mut payload, 0xFF99B3CC); // fog_moon_tint
    put_string16(&mut payload, b"default");
    put_u32(&mut payload, 0x11223344); // day_sky
    put_u32(&mut payload, 0x22334455);
    put_u32(&mut payload, 0x33445566);
    put_u32(&mut payload, 0x44556677);
    put_u32(&mut payload, 0x55667788);
    put_u32(&mut payload, 0x66778899);
    put_u32(&mut payload, 0x778899AA);
    put_f32(&mut payload, 10.5); // body_orbit_tilt (>= 5.7.0-dev)
    put_f32(&mut payload, 120.0); // fog_distance (>= 5.8.0-dev)
    put_f32(&mut payload, 0.1); // fog_start
    put_u32(&mut payload, 0x00AABBCC); // fog_color (>= 5.9.0-dev)
    put_u8(&mut payload, 0); // auto_dim_skybox (>= 5.16.0-dev)

    let mut sink = RecordingSink::default();
    sink.proto_ver = 55;
    run(&mut sink, TOCLIENT_SET_SKY, &payload).unwrap();
    let sky = sink.sky.unwrap();
    assert_eq!(sky.type_, b"regular".to_vec());
    assert!(sky.clouds);
    assert_eq!(sky.sky_color.day_sky, 0x11223344);
    assert_eq!(sky.sky_color.indoors, 0x778899AA);
    assert!((sky.body_orbit_tilt - 10.5).abs() < 1e-6);
    assert!((sky.fog_distance - 120.0).abs() < 1e-6);
    assert_eq!(sky.fog_color, 0x00AABBCC);
    assert!(!sky.auto_dim_skybox);
}

#[test]
fn test_set_sky_legacy_proto38() {
    let mut payload = Vec::new();
    put_u32(&mut payload, 0xFF0000FF); // bgcolor
    put_string16(&mut payload, b"regular");
    put_u16(&mut payload, 1); // texture count
    put_string16(&mut payload, b"skybox.png");
    put_u8(&mut payload, 1); // clouds

    let mut sink = RecordingSink::default();
    sink.proto_ver = 37;
    run(&mut sink, TOCLIENT_SET_SKY, &payload).unwrap();
    let sky = sink.sky.unwrap();
    assert_eq!(sky.textures, vec![b"skybox.png".to_vec()]);
    // "regular" keeps the default sky color + white fog tints
    assert_eq!(sky.sky_color.day_sky, skybox_defaults::sky_color_defaults().day_sky);
    assert_eq!(sky.fog_sun_tint, 0xFFFFFFFF);
    assert_eq!(sky.fog_tint_type, b"default".to_vec());
    // default (visible) sun/moon/stars
    assert!(sink.sun.as_ref().unwrap().visible);
    assert!(sink.moon.as_ref().unwrap().visible);
    assert!(sink.stars.as_ref().unwrap().visible);

    // non-regular type hides sun/moon/stars
    let mut payload = Vec::new();
    put_u32(&mut payload, 0xFF0000FF);
    put_string16(&mut payload, b"plain");
    put_u16(&mut payload, 0);
    put_u8(&mut payload, 0);
    let mut sink = RecordingSink::default();
    sink.proto_ver = 37;
    run(&mut sink, TOCLIENT_SET_SKY, &payload).unwrap();
    assert!(!sink.sun.as_ref().unwrap().visible);
    assert!(!sink.moon.as_ref().unwrap().visible);
    assert!(!sink.stars.as_ref().unwrap().visible);
}

/* Sun / Moon / Stars / Clouds */

#[test]
fn test_set_sun_moon_stars() {
    let mut payload = Vec::new();
    put_u8(&mut payload, 1); // visible
    put_string16(&mut payload, b"sun.png");
    put_string16(&mut payload, b"sun_tonemap.png");
    put_string16(&mut payload, b"sunrisebg.png");
    put_u8(&mut payload, 1); // sunrise_visible
    put_f32(&mut payload, 1.0); // scale
    let mut sink = RecordingSink::default();
    run(&mut sink, TOCLIENT_SET_SUN, &payload).unwrap();
    let sun = sink.sun.unwrap();
    assert!(sun.visible);
    assert_eq!(sun.texture, b"sun.png".to_vec());
    assert!(sun.sunrise_visible);
    assert!((sun.scale - 1.0).abs() < 1e-6);

    let mut payload = Vec::new();
    put_u8(&mut payload, 1);
    put_string16(&mut payload, b"moon.png");
    put_string16(&mut payload, b"moon_tonemap.png");
    put_f32(&mut payload, 0.5);
    let mut sink = RecordingSink::default();
    run(&mut sink, TOCLIENT_SET_MOON, &payload).unwrap();
    let moon = sink.moon.unwrap();
    assert!((moon.scale - 0.5).abs() < 1e-6);

    let mut payload = Vec::new();
    put_u8(&mut payload, 1); // visible
    put_u32(&mut payload, 1000); // count
    put_u32(&mut payload, 0x69EBEBFF); // starcolor
    put_f32(&mut payload, 1.0); // scale
    put_f32(&mut payload, 0.25); // day_opacity (>= 5.6.0-dev)
    put_u64(&mut payload, 987654321); // star_seed (>= 5.15.0-dev)
    let mut sink = RecordingSink::default();
    run(&mut sink, TOCLIENT_SET_STARS, &payload).unwrap();
    let stars = sink.stars.unwrap();
    assert!(stars.visible);
    assert_eq!(stars.count, 1000);
    assert_eq!(stars.starcolor, 0x69EBEBFF);
    assert!((stars.day_opacity - 0.25).abs() < 1e-6);
    assert_eq!(stars.star_seed, 987654321);
}

#[test]
fn test_cloud_params() {
    let mut payload = Vec::new();
    put_f32(&mut payload, 0.4); // density
    put_u32(&mut payload, 0xE5F0F0FF); // color_bright
    put_u32(&mut payload, 0x646464FF); // color_ambient
    put_f32(&mut payload, 120.0); // height
    put_f32(&mut payload, 8.0); // thickness
    put_f32(&mut payload, -0.25); // speed x
    put_f32(&mut payload, 0.5); // speed y
    put_u32(&mut payload, 0x11223344); // color_shadow (>= 5.10.0-dev)

    let mut sink = RecordingSink::default();
    run(&mut sink, TOCLIENT_CLOUD_PARAMS, &payload).unwrap();
    let c = sink.clouds.unwrap();
    assert!((c.density - 0.4).abs() < 1e-6);
    assert_eq!(c.color_bright, 0xE5F0F0FF);
    assert_eq!(c.speed, V2f::new(-0.25, 0.5));
    assert_eq!(c.color_shadow, 0x11223344);

    // without the tail the shadow color defaults
    let mut payload = Vec::new();
    put_f32(&mut payload, 0.4);
    put_u32(&mut payload, 0);
    put_u32(&mut payload, 0);
    put_f32(&mut payload, 0.0);
    put_f32(&mut payload, 0.0);
    put_f32(&mut payload, 0.0);
    put_f32(&mut payload, 0.0);
    let mut sink = RecordingSink::default();
    run(&mut sink, TOCLIENT_CLOUD_PARAMS, &payload).unwrap();
    assert_eq!(sink.clouds.unwrap().color_shadow, 0xFFCCCCCC);
}

/* Particles */

#[test]
fn test_spawn_particle() {
    let mut payload = Vec::new();
    put_f32(&mut payload, 1.0); // pos
    put_f32(&mut payload, 2.0);
    put_f32(&mut payload, 3.0);
    put_f32(&mut payload, 0.0); // vel
    put_f32(&mut payload, 0.0);
    put_f32(&mut payload, -1.0);
    put_f32(&mut payload, 0.0); // acc
    put_f32(&mut payload, 0.0);
    put_f32(&mut payload, 9.8);
    put_f32(&mut payload, 5.0); // expirationtime
    put_f32(&mut payload, 2.5); // size
    put_u8(&mut payload, 1); // collisiondetection
    put_u32(&mut payload, 4); // string32 length
    payload.extend_from_slice(b"test");
    put_u8(&mut payload, 0); // vertical
    put_u8(&mut payload, 1); // collision_removal
    put_u8(&mut payload, TAT_SHEET_2D); // animation
    put_u8(&mut payload, 2); // frames_w
    put_u8(&mut payload, 4); // frames_h
    put_f32(&mut payload, 0.2); // frame_length
    put_u8(&mut payload, 7); // glow
    put_u8(&mut payload, 0); // object_collision

    let mut sink = RecordingSink::default();
    sink.proto_ver = 55;
    run(&mut sink, TOCLIENT_SPAWN_PARTICLE, &payload).unwrap();
    let p = sink.particle.unwrap();
    assert_eq!(p.pos, V3f::new(1.0, 2.0, 3.0));
    assert!(p.collisiondetection);
    assert_eq!(p.texture, b"test".to_vec());
    assert_eq!(p.animation.type_, TAT_SHEET_2D);
    assert_eq!(p.animation.sheet_2d_frames_w, 2);
    assert!((p.animation.sheet_2d_frame_length - 0.2).abs() < 1e-6);
    assert_eq!(p.glow, 7);
    assert!(!p.object_collision);
    assert_eq!(p.trailing, 0);
}

#[test]
fn test_add_particle_spawner_modern() {
    let mut payload = Vec::new();
    put_u16(&mut payload, 25); // amount
    put_f32(&mut payload, 10.0); // time
    // pos/vel/acc ranges (min v3f, max v3f, bias f32)
    for (mn, mx) in [(1.0, 2.0), (0.0, 0.0), (0.0, 0.0)] {
        put_f32(&mut payload, mn);
        put_f32(&mut payload, 0.0);
        put_f32(&mut payload, 0.0);
        put_f32(&mut payload, mx);
        put_f32(&mut payload, 0.0);
        put_f32(&mut payload, 0.0);
        put_f32(&mut payload, 0.0); // bias
    }
    // exptime / size ranges
    put_f32(&mut payload, 1.0);
    put_f32(&mut payload, 2.0);
    put_f32(&mut payload, 0.0);
    put_f32(&mut payload, 1.0);
    put_f32(&mut payload, 1.0);
    put_f32(&mut payload, 0.0);
    put_u8(&mut payload, 1); // collisiondetection
    put_u32(&mut payload, 6); // texture string32
    payload.extend_from_slice(b"image.");
    put_u32(&mut payload, 0xdead_beef); // server_id
    put_u8(&mut payload, 0); // vertical
    put_u8(&mut payload, 1); // collision_removal
    put_u16(&mut payload, 33); // attached_id
    put_u8(&mut payload, TAT_NONE); // animation
    put_u8(&mut payload, 5); // glow
    put_u8(&mut payload, 0); // object_collision
    put_u16(&mut payload, 126); // node param0 (>= 5.3.0-dev tail)
    put_u8(&mut payload, 2); // node param2
    put_u8(&mut payload, 1); // node_tile

    let mut sink = RecordingSink::default();
    sink.proto_ver = 55;
    run(&mut sink, TOCLIENT_ADD_PARTICLESPAWNER, &payload).unwrap();
    let (p, server_id, attached_id) = sink.spawner.as_ref().unwrap();
    assert_eq!(p.amount, 25);
    assert!((p.time - 10.0).abs() < 1e-6);
    assert_eq!(p.pos.min.x, 1.0);
    assert_eq!(p.pos.max.x, 2.0);
    assert_eq!(p.pos.bias, 0.0);
    assert!((p.exptime.max - 2.0).abs() < 1e-6);
    assert!(p.collisiondetection);
    assert_eq!(p.texture, b"image.".to_vec());
    assert_eq!(*server_id, 0xdead_beef);
    assert_eq!(*attached_id, 33);
    assert_eq!(p.animation.type_, TAT_NONE);
    assert_eq!(p.node_param0, 126);
    assert_eq!(p.node_param2, 2);
    assert_eq!(p.node_tile, 1);
    assert_eq!(p.trailing, 0);
}

#[test]
fn test_add_particle_spawner_negative_time_rejected() {
    let mut payload = Vec::new();
    put_u16(&mut payload, 1);
    put_f32(&mut payload, -1.0);
    let mut sink = RecordingSink::default();
    let err = run(&mut sink, TOCLIENT_ADD_PARTICLESPAWNER, &payload).unwrap_err();
    assert!(err.to_string().contains("particle spawner time < 0"));
}

/* Dispatch edges */

#[test]
fn test_unknown_command_is_deprecated_hook() {
    let mut sink = RecordingSink::default();
    run(&mut sink, 0x01, &[0u8]).unwrap(); // below the table
    run(&mut sink, 0x65, &[0u8]).unwrap(); // TOCLIENT_NUM_MSG_TYPES
    assert_eq!(sink.log, Vec::<String>::new());
}

#[test]
fn test_inventory_empty_ignored() {
    let mut sink = RecordingSink::default();
    run(&mut sink, TOCLIENT_INVENTORY, &[]).unwrap();
    assert!(sink.inventory.is_none());
}
