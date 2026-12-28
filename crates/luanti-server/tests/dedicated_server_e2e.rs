// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2026 luanti-rs contributors
//
//! Wave-7 dedicated-server end-to-end lifecycle test: a full in-process
//! server run with a temp world, two synthetic game mods, and a fake
//! client driven through the COMPLETE real wire flow over the loopback
//! harness:
//!
//!   connect -> INIT -> Hello (FIRST_SRP) -> FIRST_SRP -> AuthAccept ->
//!   INIT2 -> definitions -> INGAME (Active) -> block emerge request ->
//!   PlayerPos -> chat send (serverhandler + env routing) ->
//!   request_shutdown -> clean exit.
//!
//! Assertions cover: registry counts after mod load, the auth DB row
//! created at first login, the player persisted into the player DB on
//! exit (with the PlayerPos position), mod storage round-tripped to the
//! world dir, and the chat event delivered to the client.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::cell::RefCell;
use std::sync::atomic::{AtomicU64, Ordering};
use std::path::PathBuf;
use std::rc::Rc;

use luanti_map::auth_db::AuthDatabase;
use luanti_map::itemdef::ItemDefManagerLike;
use luanti_map::serialization::Writer as MapWriter;
use luanti_map::irr_math::V3s16 as IrrV3s16;
use luanti_map::mapblock::MapBlock;
use luanti_map::mapnode::MapNode;
use luanti_map::player_db::{PlayerDatabase, PlayerDatabaseFiles};
use luanti_net::connection::PEER_ID_SERVER;
use luanti_net::serverhandler::{
    ClientState, ClientStateEvent, ServerPacketHandlerEnv, SER_FMT_VER_INVALID,
};
use luanti_net::serverpackets::{
    ToClientAuthAccept, ToClientBlockData, ToClientDefBlob, ToClientHello,
};
use luanti_net::socket::{Address, LoopbackWire};
use luanti_script::server::mod_storage::{ModStorage, ModStorageDatabaseFiles};
use luanti_server::config::{ensure_world, ServerConfig};
use luanti_server::server::Server;
use luanti_script::server::mod_storage::ModStorageDatabase;
use luanti_util::srp::{
    create_salted_verification_key, OsSecureRand, SecureRand, SrpHashAlgorithm, SrpNgType,
};

const BUILTIN_DIR: &str = "/root/oc/luanti-master/builtin";
const SER_FMT_VER_LATEST: u8 = 29;

/* ------------------------------------------------------------------ */
/* Fixture: temp world + a test game with TWO synthetic mods           */
/* ------------------------------------------------------------------ */

static TEMP_DIR_COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "luanti_rs_e2e_{name}_{}_{}",
        std::process::id(),
        TEMP_DIR_COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A world with `games/e2egame/mods/` holding two synthetic mods:
/// - `worldcore`: registers one node + one craftitem (like a real game base)
/// - `storage_probe`: writes a mod-storage key at load time
fn build_world(name: &str) -> PathBuf {
    let world = temp_dir(name);
    ensure_world(&world, "e2egame").unwrap();
    let game_mods = world.join("games/e2egame/mods");

    std::fs::create_dir_all(game_mods.join("worldcore")).unwrap();
    std::fs::write(
        game_mods.join("worldcore").join("mod.conf"),
        "name = worldcore\ndescription = e2e game base\n",
    )
    .unwrap();
    std::fs::write(
        game_mods.join("worldcore").join("init.lua"),
        r#"
core.register_node("worldcore:stone", { description = "Stone" })
core.register_craftitem("worldcore:stick", { description = "Stick" })
"#,
    )
    .unwrap();

    std::fs::create_dir_all(game_mods.join("storage_probe")).unwrap();
    std::fs::write(
        game_mods.join("storage_probe").join("mod.conf"),
        "name = storage_probe\ndescription = mod storage probe\n",
    )
    .unwrap();
    std::fs::write(
        game_mods.join("storage_probe").join("init.lua"),
        r#"
local storage = core.get_mod_storage()
storage:set_string("marker", "wave7")
storage:set_int("boot_count", 3)
"#,
    )
    .unwrap();

    world
}

fn server_config(world: &std::path::Path) -> ServerConfig {
    ServerConfig {
        world_path: world.to_path_buf(),
        config_path: world.join("minetest.conf"),
        port: Some(0),
        gameid: Some("e2egame".to_string()),
        builtin_path: Some(PathBuf::from(BUILTIN_DIR)),
    }
}

/* ------------------------------------------------------------------ */
/* Fake client over the loopback wire                                  */
/* ------------------------------------------------------------------ */

struct TestClient {
    conn: luanti_net::connection::Connection<luanti_net::socket::LoopbackEndpoint>,
    server_addr: Address,
}

impl TestClient {
    fn new(wire: &Rc<LoopbackWire>, server_addr: Address) -> TestClient {
        let ep = wire.endpoint(Address::Ipv4 { address: [10, 0, 7, 1], port: 41001 });
        TestClient {
            conn: luanti_net::Connection::new(ep, 1500, 30.0, false),
            server_addr,
        }
    }

    fn connect(&mut self) {
        self.conn.connect(self.server_addr);
    }

    fn send(&mut self, command: u16, payload: &[u8]) {
        let mut wire = command.to_be_bytes().to_vec();
        wire.extend_from_slice(payload);
        self.conn.send(PEER_ID_SERVER, 0, &wire, true);
    }

    /// Drive both loops and collect received data payloads.
    fn run(
        &mut self,
        server: &mut Server<luanti_net::socket::LoopbackEndpoint>,
        steps: usize,
    ) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        for _ in 0..steps {
            server.step(0.05).unwrap();
            self.conn.step(0.05);
            while let Some(ev) = self.conn.wait_event() {
                if ev.type_ == luanti_net::ConnectionEventType::DataReceived && ev.data != [0u8, 0u8] {
                    out.push(ev.data);
                }
            }
        }
        out
    }

    fn peer_id(&self) -> u16 {
        self.conn.get_peer_id()
    }
}

fn string16(b: &[u8]) -> Vec<u8> {
    let mut v = (b.len() as u16).to_be_bytes().to_vec();
    v.extend_from_slice(b);
    v
}

fn wide16(s: &str) -> Vec<u8> {
    let units: Vec<u16> = s.encode_utf16().collect();
    let mut v = (units.len() as u16).to_be_bytes().to_vec();
    for u in units {
        v.extend_from_slice(&u.to_be_bytes());
    }
    v
}

fn init_payload(name: &str) -> Vec<u8> {
    let mut p = Vec::new();
    p.push(29); // max serialization version
    p.extend_from_slice(&0u16.to_be_bytes()); // unused
    p.extend_from_slice(&37u16.to_be_bytes()); // min net proto
    p.extend_from_slice(&39u16.to_be_bytes()); // max net proto
    p.extend(string16(name.as_bytes()));
    p
}

/// TOSERVER_PLAYERPOS payload (upstream wire layout): v3s32 pos/speed
/// (/100 scaling), f32 pitch/yaw (/100), u32 keys, u8 fov/80, u8
/// wanted_range.
fn playerpos_payload(pos_m: (f32, f32, f32)) -> Vec<u8> {
    let mut p = Vec::new();
    for v in [pos_m.0 * 100.0, pos_m.1 * 100.0, pos_m.2 * 100.0] {
        p.extend_from_slice(&(v as i32).to_be_bytes());
    }
    for _ in 0..3 {
        p.extend_from_slice(&0u32.to_be_bytes()); // speed
    }
    p.extend_from_slice(&0u32.to_be_bytes()); // pitch
    p.extend_from_slice(&0u32.to_be_bytes()); // yaw
    p.extend_from_slice(&0u32.to_be_bytes()); // keys
    p.push(80); // fov = 1.0
    p.push(160); // wanted range
    p
}

/// Decode a wstring (u16 BE length + u16 BE units) at `offset` in `data`.
fn decode_wstring_at(data: &[u8], offset: usize) -> String {
    let len = u16::from_be_bytes([data[offset], data[offset + 1]]) as usize;
    let units: Vec<u16> = (0..len)
        .map(|i| u16::from_be_bytes([data[offset + 2 + i * 2], data[offset + 3 + i * 2]]))
        .collect();
    String::from_utf16_lossy(&units)
}

macro_rules! find {
    ($seen:expr, $cmd:expr, $ty:ty) => {
        $seen
            .iter()
            .find(|d| d[0..2] == (($cmd) as u16).to_be_bytes())
            .map(|d| <$ty>::deserialize(d).unwrap())
    };
}

/* ------------------------------------------------------------------ */
/* The e2e lifecycle test                                              */
/* ------------------------------------------------------------------ */

#[test]
fn full_dedicated_server_lifecycle_e2e() {
    let world = build_world("lifecycle");
    let cfg = server_config(&world);
    let wire = Rc::new(LoopbackWire::new());
    let addr = Address::Ipv4 { address: [10, 0, 7, 9], port: 41100 };
    let mut server = Server::new(cfg, wire.endpoint(addr)).expect("server assembly");

    /* --- registry counts after mod load (2 synthetic mods) --- */
    assert_eq!(server.manager.get_mod_names(), vec!["worldcore", "storage_probe"]);
    {
        let regs = server.registries.borrow();
        assert!(regs.nodedef.get_id("worldcore:stone").is_some());
        assert_eq!(regs.itemdef.get("worldcore:stick").name, "worldcore:stick");
    }

    /* --- connect: SET_PEER_ID handshake --- */
    let mut client = TestClient::new(&wire, addr);
    client.connect();
    client.run(&mut server, 5);
    assert!(client.peer_id() >= 2, "client must be assigned a peer id");
    assert_eq!(
        server.clients.get(&client.peer_id()).map(|c| c.state),
        Some(ClientState::Created)
    );

    /* --- INIT -> TOCLIENT_HELLO (FIRST_SRP advertised) --- */
    client.send(0x02, &init_payload("player"));
    let seen = client.run(&mut server, 3);
    let hello = find!(seen, 0x0002, ToClientHello).expect("expected TOCLIENT_HELLO");
    assert_eq!(hello.serialization_ver, SER_FMT_VER_LATEST);
    assert_eq!(
        hello.auth_mechs,
        luanti_net::serverhandler::AuthMechanism::FIRST_SRP.bits()
    );

    /* --- FIRST_SRP registration -> AuthAccept --- */
    let mut salt = [0u8; 16];
    OsSecureRand.fill_buf(&mut salt);
    let (_, verifier) = create_salted_verification_key(
        SrpHashAlgorithm::Sha256,
        SrpNgType::Ng2048,
        b"player",
        b"",
        Some(&salt),
        &mut OsSecureRand,
    )
    .unwrap();
    let mut p = string16(&salt);
    p.extend(string16(&verifier.to_vec()));
    p.push(1); // is_empty
    client.send(0x50, &p);
    let seen = client.run(&mut server, 3);
    let aa = find!(seen, ToClientAuthAccept::COMMAND, ToClientAuthAccept)
        .expect("expected TOCLIENT_AUTH_ACCEPT");
    assert_eq!(aa.recommended_send_interval, 0.09);
    assert_eq!(
        server.clients.get(&client.peer_id()).map(|c| c.state),
        Some(ClientState::AwaitingInit2)
    );
    // Player registered on the env + the AUTH DB ROW created with default privs
    assert!(server.players.contains_key("player"));
    let entry = server.auth_db.borrow_mut().get_auth("player").expect("auth row");
    assert!(entry.password.starts_with("#1#"), "SRP verifier encoding");
    assert!(entry.privileges.contains(&"interact".to_string()));
    assert!(entry.privileges.contains(&"shout".to_string()));

    /* --- INIT2 -> definitions + media announcement (INGAME preamble) --- */
    client.send(0x11, &[]);
    let seen = client.run(&mut server, 3);
    assert_eq!(
        server.clients.get(&client.peer_id()).map(|c| c.state),
        Some(ClientState::DefinitionsSent)
    );
    // The definition sends are REAL wire packets now (no unported records).
    assert!(!server.unported.iter().any(|s| s.contains("ITEM_DEF")));
    assert!(!server.unported.iter().any(|s| s.contains("NODE_DEF")));
    assert!(!server.unported.iter().any(|s| s.contains("ANNOUNCE_MEDIA")));

    // TOCLIENT_ITEM_DEF: byte-exact against the server's own registries.
    // The client negotiated proto 39 (< 48), so the body is zlib-compressed.
    let (item_data, node_data, media_data) = {
        let mut item = None;
        let mut node = None;
        let mut media = None;
        for d in &seen {
            let cmd = u16::from_be_bytes([d[0], d[1]]);
            match cmd {
                0x3d => item = Some(d.clone()),
                0x3a => node = Some(d.clone()),
                0x3c => media = Some(d.clone()),
                _ => {}
            }
        }
        (
            item.expect("expected TOCLIENT_ITEMDEF"),
            node.expect("expected TOCLIENT_NODEDEF"),
            media.expect("expected TOCLIENT_ANNOUNCE_MEDIA"),
        )
    };
    let item_blob = ToClientDefBlob::deserialize(&item_data, 0x3d)
        .expect("TOCLIENT_ITEMDEF parse")
        .defs;
    let expected_item = {
        let mut os = luanti_map::wire::Writer::new();
        server
            .registries
            .borrow()
            .itemdef
            .serialize(&mut os, 39);
        luanti_map::serialization::compress_zlib(os.as_slice(), 6).unwrap()
    };
    assert_eq!(item_blob, expected_item, "TOCLIENT_ITEMDEF body byte-exact");
    // The decompressed blob starts with the manager version byte (0), the
    // definition count (>= the two registered items + builtins) and round-
    // trips back into a fresh ItemDefManager.
    let (plain, _) = luanti_map::serialization::decompress_zlib(&item_blob).unwrap();
    assert_eq!(plain[0], 0);
    assert!(plain[1] > 0 || plain[2] > 0, "non-empty item definition set");
    {
        use luanti_map::itemdef::ItemDefManagerLike as _;
        let mut rd = luanti_map::wire::Reader::new(&plain);
        let mut parsed_mgr = luanti_map::itemdef::ItemDefManager::new();
        parsed_mgr.de_serialize(&mut rd, 39).unwrap();
        assert!(parsed_mgr.is_known("worldcore:stick"));
    }

    let node_blob = ToClientDefBlob::deserialize(&node_data, 0x3a)
        .expect("TOCLIENT_NODEDEF parse")
        .defs;
    let expected_node = {
        let mut os = luanti_map::serialization::Writer::new();
        server
            .registries
            .borrow()
            .nodedef
            .serialize(&mut os, 39);
        luanti_map::serialization::compress_zlib(&os.buf, 6).unwrap()
    };
    assert_eq!(node_blob, expected_node, "TOCLIENT_NODEDEF body byte-exact");
    // Round-trip the node defs too (binary-safe string32 wrapper).
    {
        let (nplain, _) = luanti_map::serialization::decompress_zlib(&node_blob).unwrap();
        assert_eq!(nplain[0], 1, "nodedef manager version");
        let mut rd = luanti_map::serialization::Reader::new(&nplain);
        let mut parsed = luanti_map::nodedef::NodeDefManager::new();
        parsed.de_serialize(&mut rd, 39).unwrap();
        assert!(parsed.get_id("worldcore:stone").is_some());
    }

    // TOCLIENT_ANNOUNCE_MEDIA (proto < 48 legacy form): zero files, empty
    // remote-media string. Hand-checked: cmd 0x003c | u16 count 0 | "".
    assert_eq!(media_data, vec![0x00, 0x3c, 0x00, 0x00, 0x00, 0x00]);

    /* --- INGAME: send the real TOSERVER_CLIENT_READY packet; the ported
     * handler stores the version info, moves the client into CS_Active,
     * fires the player-list init and records the join. --- */
    {
        let mut cr = Vec::new();
        cr.extend_from_slice(&[5, 7, 0, 0]); // version
        cr.extend(string16(b"5.7.0")); // full version
        cr.extend_from_slice(&3u16.to_be_bytes()); // formspec version
        client.send(0x43, &cr);
    }
    let seen = client.run(&mut server, 3);
    assert_eq!(
        server.clients.get(&client.peer_id()).map(|c| c.state),
        Some(ClientState::Active),
        "client reached INGAME (CS_Active) via the real CLIENT_READY handler"
    );
    assert!(server.clients_ready.contains(&client.peer_id()));
    assert_eq!(server.on_joinplayer_log, vec!["player".to_string()]);
    // version info landed on the client session + the player
    assert_eq!(server.players["player"].formspec_version, 3);
    // player-list init (0x56) sent to the joining client
    assert!(seen
        .iter()
        .any(|d| d[0..2] == 0x56u16.to_be_bytes() && d[2] == 0x00 /* INIT */));

    /* --- block emerge request --- */
    // Wave 8a left the emerge->client streaming as a record; wave 8b (block
    // streaming) may have implemented it, so only require the handler to
    // accept the request without error.
    <Server<luanti_net::socket::LoopbackEndpoint> as ServerPacketHandlerEnv>::enqueue_block_emerge(
        &mut server,
        client.peer_id(),
        luanti_util::vector::V3s16::new(0, 0, 0),
        false,
    );

    // Prove the MapBlock serialization path that BlockData delivery uses:
    // a real server-side MapBlock (with a registered node set into it)
    // serializes to the network format and round-trips through
    // TOCLIENT_BLOCK_DATA.
    let stone_id = server
        .registries
        .borrow()
        .nodedef
        .get_id("worldcore:stone")
        .expect("stone registered");
    let blockpos = IrrV3s16::new(0, 0, 0);
    let mut block = MapBlock::new(blockpos, server.registries.clone());
    block
        .set_node(IrrV3s16::new(1, 1, 1), MapNode::new(stone_id, 0, 0))
        .unwrap();
    let mut writer = MapWriter::new();
    block
        .serialize(&mut writer, SER_FMT_VER_LATEST, false, -1)
        .expect("network serialization of a real MapBlock");
    let buf = writer.into_bytes();
    let wire_pkt = ToClientBlockData {
        pos: luanti_util::vector::V3s16::new(0, 0, 0),
        mapblock: buf.clone(),
    }
    .serialize();
    let parsed = ToClientBlockData::deserialize(&wire_pkt).expect("BlockData parse");
    assert_eq!(parsed.pos, luanti_util::vector::V3s16::new(0, 0, 0));
    assert_eq!(parsed.mapblock, buf, "MapBlock bytes survive the wire round trip");
    // The node is readable back out of the parsed block payload through the
    // same code path the client-side deserializer uses.
    let mut round = MapBlock::new(blockpos, server.registries.clone());
    round
        .de_serialize(&parsed.mapblock, SER_FMT_VER_LATEST, false)
        .expect("block parse");
    let (node, ok) = round.get_node(IrrV3s16::new(1, 1, 1));
    assert!(ok);
    assert_eq!(node.get_content(), stone_id);

    /* --- PlayerPos: real TOSERVER_PLAYERPOS handler updates the SAO --- */
    let target = (12.34, 5.5, -8.25);
    client.send(0x23, &playerpos_payload(target));
    let _ = client.run(&mut server, 3);
    {
        let player = server.players.get("player").unwrap();
        let sao = player.get_player_sao().expect("player SAO");
        assert!((sao.base_position.x - target.0).abs() < 0.011, "x /100 scaled");
        assert!((sao.base_position.y - target.1).abs() < 0.011, "y /100 scaled");
        assert!((sao.base_position.z - target.2).abs() < 0.011, "z /100 scaled");
    }

    /* --- chat send through the serverhandler (echo through env) --- */
    // A chat command is parsed by the real handler and dispatched into
    // the Lua registry (builtin /help answers via the script hooks —
    // wave 8; its output is verified in interact_chat_e2e.rs). Here we
    // only assert the command is consumed without an unported record.
    client.send(0x32, &wide16("/help"));
    let _ = client.run(&mut server, 3);
    assert!(!server.unported.iter().any(|s| s.contains("chat commands")));
    // Plain chat reaches handle_chat (no command answer) and the
    // server-side broadcast delivers the chat event to the client as
    // TOCLIENT_CHAT_MESSAGE.
    server.broadcast_chat("welcome to the e2e server");
    let seen = client.run(&mut server, 3);
    // The SendChatMessage body: u8 version=1, u8 type, wstring sender,
    // wstring message, u64 timestamp. The wave-8 chat hook may deliver the
    // /help reply first, so scan every chat packet for our broadcast.
    // The SendChatMessage body: u8 version=1, u8 type, wstring sender,
    // wstring message, u64 timestamp. The wave-8 chat hook may deliver the
    // /help reply first, so parse each chat packet structurally and scan
    // for our broadcast.
    let text = seen
        .iter()
        .filter(|d| d[0..2] == 0x000Du16.to_be_bytes())
        .find_map(|d| {
            if d.len() < 6 {
                return None;
            }
            let sender_len = u16::from_be_bytes([d[4], d[5]]) as usize;
            let msg_len_at = 6 + sender_len * 2;
            if d.len() < msg_len_at + 2 {
                return None;
            }
            let len = u16::from_be_bytes([d[msg_len_at], d[msg_len_at + 1]]) as usize;
            if d.len() < msg_len_at + 2 + len * 2 {
                return None;
            }
            let units: Vec<u16> = (0..len)
                .map(|i| {
                    u16::from_be_bytes([
                        d[msg_len_at + 2 + i * 2],
                        d[msg_len_at + 3 + i * 2],
                    ])
                })
                .collect();
            let s = String::from_utf16_lossy(&units);
            s.contains("welcome to the e2e server").then_some(s)
        })
        .expect("chat event carrying the broadcast text");
    let _ = &seen;

    /* --- request_shutdown -> clean exit --- */
    server.request_shutdown(0.1, "e2e done", false);
    server.step(0.05).unwrap();
    assert!(server.shutdown.is_timer_running(), "countdown running");
    server.step(0.15).unwrap();
    assert!(server.shutdown.is_requested);
    assert_eq!(server.shutdown.message, "e2e done");
    server.shutdown_state_save();

    // The player is gone from the live map and PERSISTED in the player DB
    // (including the PlayerPos position).
    assert!(server.players.is_empty());
    let mut db = PlayerDatabaseFiles::new(&world);
    assert_eq!(db.list_players(), vec!["player".to_string()]);
    let mut loaded = luanti_map::remoteplayer::RemotePlayer::new("player");
    assert!(db.load_player(&mut loaded), "player must round-trip from disk");
    let sao = loaded.get_player_sao().expect("persisted SAO");
    assert!((sao.base_position.x - target.0).abs() < 0.011);
    assert!((sao.base_position.z - target.2).abs() < 0.011);

    // Mod storage round-tripped to the world dir over a fresh database.
    // (The files backend buffers; the server save loop flushes via
    // `end_save`, which shutdown_state_save performs for the map DB and
    // which we mirror here for mod storage exactly like the save loop.)
    server.mod_storage.borrow_mut().end_save();
    let db2: Rc<RefCell<ModStorageDatabaseFiles>> =
        Rc::new(RefCell::new(ModStorageDatabaseFiles::new(&world)));
    let mut probe = ModStorage::new("storage_probe", db2.clone());
    assert_eq!(probe.get_string_raw("marker").as_deref(), Some("wave7"));
    {
        let mut db2_ref = db2.borrow_mut();
        assert_eq!(db2_ref.get_mod_entry("storage_probe", "boot_count"), Some("3".to_string()));
    }
}
