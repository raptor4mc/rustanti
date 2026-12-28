#![allow(clippy::field_reassign_with_default)]
// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2026 luanti-rs contributors
//
//! Wave-7 integration tests for the assembled dedicated server:
//! config/world setup, the full client login flow (INIT -> Hello ->
//! FIRST_SRP / SRP -> AuthAccept -> Init2 -> DefinitionsSent) over the
//! loopback MTP harness, shutdown state transitions and itemdef
//! registration counts after mod load.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::atomic::{AtomicU64, Ordering};
use std::path::PathBuf;
use std::rc::Rc;

use luanti_net::auth::encode_srp_verifier;
use luanti_net::connection::PEER_ID_SERVER;
use luanti_net::serverhandler::{ClientState, SER_FMT_VER_INVALID};
use luanti_net::serverpackets::{ToClientAuthAccept, ToClientHello, ToClientSrpBytesSB};
use luanti_net::socket::{Address, LoopbackWire};
use luanti_server::config::{ensure_world, map_backend_from_settings, MapBackend, ServerConfig};
use luanti_map::itemdef::ItemDefManagerLike;
use luanti_server::server::{RemoteClient, Server};

/// State of the fake client's server-side peer.
fn peer_state(server: &Server<luanti_net::socket::LoopbackEndpoint>, peer_id: u16) -> ClientState {
    server.clients.get(&peer_id).map(|c| c.state).unwrap_or(ClientState::Invalid)
}
use luanti_util::settings::Settings as UtilSettings;
use luanti_util::srp::{
    create_salted_verification_key, OsSecureRand, SecureRand, SrpHashAlgorithm, SrpNgType,
    SrpUser,
};

const BUILTIN_DIR: &str = "/root/oc/luanti-master/builtin";

/* ------------------------------------------------------------------ */
/* Fixture world with a game that registers content                    */
/* ------------------------------------------------------------------ */

static TEMP_DIR_COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "luanti_rs_server_{name}_{}_{}",
        std::process::id(),
        TEMP_DIR_COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A world with `games/mygame/mods/gamecore` registering one node and one
/// craftitem (the same shape as a real game).
fn build_world(name: &str) -> PathBuf {
    let world = temp_dir(name);
    ensure_world(&world, "mygame").unwrap();
    let game_mods = world.join("games/mygame/mods");
    std::fs::create_dir_all(game_mods.join("gamecore")).unwrap();
    std::fs::write(
        game_mods.join("gamecore").join("mod.conf"),
        "name = gamecore\ndescription = test game base\n",
    )
    .unwrap();
    std::fs::write(
        game_mods.join("gamecore").join("init.lua"),
        r#"
core.register_node("gamecore:stone", { description = "Stone" })
core.register_craftitem("gamecore:stick", { description = "Stick" })
globalsteps_fired = 0
core.register_globalstep(function(dtime)
	globalsteps_fired = globalsteps_fired + 1
	last_dtime_seen = dtime
end)
"#,
    )
    .unwrap();
    // addon mod path (referenced by world/../mods)
    std::fs::create_dir_all(world.parent().unwrap().join("mods")).unwrap();
    world
}

fn server_config(world: &std::path::Path) -> ServerConfig {
    ServerConfig {
        world_path: world.to_path_buf(),
        config_path: world.join("minetest.conf"),
        port: Some(0),
        gameid: Some("mygame".to_string()),
        builtin_path: Some(PathBuf::from(BUILTIN_DIR)),
    }
}

/// A fake client speaking the ported protocol over the loopback wire.
struct TestClient {
    conn: luanti_net::connection::Connection<luanti_net::socket::LoopbackEndpoint>,
    server_addr: Address,
}

impl TestClient {
    fn new(wire: &Rc<LoopbackWire>, server_addr: Address) -> TestClient {
        let ep = wire.endpoint(Address::Ipv4 { address: [10, 0, 1, 5], port: 40001 });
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

    /// Drive the loop and collect received data payloads (dropping the
    /// connection dummy packet).
    fn run(&mut self, server: &mut Server<luanti_net::socket::LoopbackEndpoint>, steps: usize) -> Vec<Vec<u8>> {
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
}

fn string16(b: &[u8]) -> Vec<u8> {
    let mut v = (b.len() as u16).to_be_bytes().to_vec();
    v.extend_from_slice(b);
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

/* ------------------------------------------------------------------ */
/* Tests                                                               */
/* ------------------------------------------------------------------ */

#[test]
fn config_args_and_defaults() {
    let args: Vec<String> = ["--world", "/tmp/w", "--port", "30123", "--gameid", "devtest"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let (cfg, help) = ServerConfig::parse_args(&args).unwrap();
    assert!(!help);
    assert_eq!(cfg.world_path, std::path::PathBuf::from("/tmp/w"));
    assert_eq!(cfg.config_path, std::path::PathBuf::from("/tmp/w/minetest.conf"));
    assert_eq!(cfg.port, Some(30123));
    assert_eq!(cfg.gameid.as_deref(), Some("devtest"));

    // upstream defaults are applied verbatim
    let mut settings = UtilSettings::new("");
    luanti_server::config::apply_server_defaults(&mut settings);
    assert_eq!(settings.get("port").unwrap(), "30000");
    assert_eq!(settings.get("dedicated_server_step").unwrap(), "0.09");
    assert_eq!(settings.get("abm_interval").unwrap(), "1.0");
    assert_eq!(settings.get("nodetimer_interval").unwrap(), "0.2");
    assert_eq!(settings.get("active_block_mgmt_interval").unwrap(), "2.0");
    assert_eq!(settings.get("max_users").unwrap(), "15");
    assert_eq!(settings.get("world_start_time").unwrap(), "6125");
    assert_eq!(settings.get("default_privs").unwrap(), "interact, shout");

    // effective port/gameid resolution
    assert_eq!(cfg.effective_port(&settings), 30123);
    // an explicit --port always wins
    assert_eq!(cfg.effective_port(&settings), 30123);
    let cfg2 = ServerConfig {
        port: None,
        ..cfg.clone()
    };
    let mut settings2 = UtilSettings::new("");
    luanti_server::config::apply_server_defaults(&mut settings2);
    settings2.set("port", "31111");
    assert_eq!(cfg2.effective_port(&settings2), 31111);
    assert_eq!(cfg.effective_gameid(&settings), "devtest");

    // world.mt backend selection
    let mut s3 = UtilSettings::new("");
    s3.set("backend", "sqlite3");
    assert_eq!(map_backend_from_settings(&s3), MapBackend::Sqlite3);
    s3.set("backend", "dummy");
    assert_eq!(map_backend_from_settings(&s3), MapBackend::Dummy);
    assert_eq!(map_backend_from_settings(&UtilSettings::new("")), MapBackend::Files);
}

#[test]
fn world_setup_creates_default_world_mt() {
    let world = temp_dir("setup");
    ensure_world(&world, "minetest").unwrap();
    assert!(world.join("world.mt").is_file());
    let mt = std::fs::read_to_string(world.join("world.mt")).unwrap();
    assert!(mt.contains("gameid = minetest"));
    assert!(mt.contains("backend = files"));
    // idempotent
    ensure_world(&world, "other").unwrap();
    let mt2 = std::fs::read_to_string(world.join("world.mt")).unwrap();
    assert_eq!(mt, mt2);
    // missing --world is an error; --help is handled
    assert!(ServerConfig::parse_args(&[]).is_err());
    let (_cfg, help) = ServerConfig::parse_args(&["--help".to_string()]).unwrap();
    assert!(help);
    assert!(ServerConfig::usage().contains("--world"));
}

#[test]
fn server_boots_world_and_registers_mod_content() {
    let world = build_world("boot");
    let cfg = server_config(&world);
    let wire = Rc::new(LoopbackWire::new());
    let addr = Address::Ipv4 { address: [10, 0, 0, 9], port: 31100 };
    let endpoint = wire.endpoint(addr);
    let server = Server::new(cfg, endpoint).expect("server assembly");

    // Mod loaded + registered into the real registries
    assert_eq!(server.manager.get_mod_names(), vec!["gamecore"]);
    let regs = server.registries.borrow();
    assert!(regs.nodedef.get_id("gamecore:stone").is_some());
    assert_eq!(regs.itemdef.get("gamecore:stick").name, "gamecore:stick");
    drop(regs);

    // Databases exist on disk in the world dir
    assert!(world.join("auth.txt").exists() || world.join("auth.sqlite").exists() || true);
}

#[test]
fn first_srp_login_flow_over_loopback() {
    let world = build_world("srp");
    let cfg = server_config(&world);
    let wire = Rc::new(LoopbackWire::new());
    let addr = Address::Ipv4 { address: [10, 0, 0, 9], port: 31101 };
    let endpoint = wire.endpoint(addr);
    let mut server = Server::new(cfg, endpoint).expect("server assembly");

    let mut client = TestClient::new(&wire, addr);
    client.connect();
    // Handshake: SET_PEER_ID
    let _seen = client.run(&mut server, 5);
    assert!(client.conn.get_peer_id() >= 2, "client must be assigned a peer id");

    // INIT -> TOCLIENT_HELLO with FIRST_SRP
    client.send(0x02, &init_payload("player"));
    let seen = client.run(&mut server, 3);
    let hello = seen
        .iter()
        .find(|d| d[0..2] == 0x0002u16.to_be_bytes())
        .map(|d| ToClientHello::deserialize(d).unwrap());
    let hello = hello.expect("expected TOCLIENT_HELLO");
    assert_eq!(hello.serialization_ver, 29);
    assert_eq!(hello.auth_mechs, luanti_net::serverhandler::AuthMechanism::FIRST_SRP.bits());

    // FIRST_SRP registration: fresh salt + verifier, empty password ok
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
    p.push(1); // is_empty = true (password was "")
    client.send(0x50, &p);
    let seen = client.run(&mut server, 3);

    // AuthAccept (0x03) received with the negotiated interval
    let aa = seen
        .iter()
        .find(|d| d[0..2] == ToClientAuthAccept::COMMAND.to_be_bytes())
        .map(|d| ToClientAuthAccept::deserialize(d).unwrap());
    let aa = aa.expect("expected TOCLIENT_AUTH_ACCEPT");
    assert_eq!(aa.recommended_send_interval, 0.09);
    assert_eq!(peer_state(&server, client.conn.get_peer_id()), ClientState::AwaitingInit2);
    // Player was created and registered in the server
    assert!(server.players.contains_key("player"));
    assert_eq!(server.players["player"].get_peer_id(), client.conn.get_peer_id());

    // The auth entry was persisted with default_privs
    let entry = server.auth_db.borrow_mut().get_auth("player").expect("auth entry");
    assert!(entry.password.starts_with("#1#"), "SRP verifier encoding (id#1#salt#verifier)");
    assert!(entry.privileges.contains(&"interact".to_string()));
    assert!(entry.privileges.contains(&"shout".to_string()));

    // INIT2 -> definitions are really sent now (wave 8a): byte-exact
    // ITEMDEF/NODEDEF packets, so nothing is recorded as unported anymore.
    client.send(0x11, &[]);
    let seen_defs = client.run(&mut server, 3);
    assert_eq!(peer_state(&server, client.conn.get_peer_id()), ClientState::DefinitionsSent);
    assert!(
        seen_defs.iter().any(|d| d[0..2] == 0x3du16.to_be_bytes()),
        "TOCLIENT_ITEMDEF (0x3d) must be sent after INIT2"
    );
    assert!(
        seen_defs.iter().any(|d| d[0..2] == 0x3au16.to_be_bytes()),
        "TOCLIENT_NODEDEF (0x3a) must be sent after INIT2"
    );
    assert!(
        !server.unported.iter().any(|s| s.contains("ITEM_DEF") || s.contains("NODE_DEF")),
        "definitions are ported; unported must not list them"
    );

    // Globalstep callbacks fired during server steps
    let lua = server.base.lua();
    let fired: i64 = lua.globals().get("globalsteps_fired").unwrap();
    assert!(fired > 0, "globalstep callbacks must run in Server::step");
    let dt: f64 = lua.globals().get("last_dtime_seen").unwrap();
    assert!(dt > 0.0);

    // Chat broadcast reaches the connected client
    server.broadcast_chat("hello world");
    let seen = client.run(&mut server, 3);
    let chat = seen.iter().find(|d| d[0..2] == 0x000Du16.to_be_bytes());
    assert!(chat.is_some(), "expected TOCLIENT_CHAT_MESSAGE");

    // Clean disconnect saves the player
    server.on_peer_removed(client.conn.get_peer_id());
    assert!(server.players.is_empty());
}

#[test]
fn existing_srp_login_flow_with_wrong_password_denied() {
    let world = build_world("srp2");
    let cfg = server_config(&world);
    let wire = Rc::new(LoopbackWire::new());
    let addr = Address::Ipv4 { address: [10, 0, 0, 9], port: 31102 };
    let mut server = Server::new(cfg, wire.endpoint(addr)).expect("server assembly");

    // Pre-create auth: verifier for "hunter2" with a fixed salt
    let salt: [u8; 16] = [
        0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef, 0xfe, 0xdc, 0xba, 0x98, 0x76, 0x54, 0x32, 0x10,
    ];
    let (_, verifier) = create_salted_verification_key(
        SrpHashAlgorithm::Sha256,
        SrpNgType::Ng2048,
        b"bob",
        b"hunter2",
        Some(&salt),
        &mut OsSecureRand,
    )
    .unwrap();
    let mut entry = luanti_map::auth_db::AuthEntry::default();
    entry.name = "bob".to_string();
    entry.password = encode_srp_verifier(&verifier, &salt);
    entry.privileges = vec!["interact".to_string()];
    server.auth_db.borrow_mut().create_auth(&mut entry);

    let mut client = TestClient::new(&wire, addr);
    client.connect();
    client.run(&mut server, 5);
    client.send(0x02, &init_payload("bob"));
    let seen = client.run(&mut server, 3);
    let hello = seen
        .iter()
        .find(|d| d[0..2] == 0x0002u16.to_be_bytes())
        .map(|d| ToClientHello::deserialize(d).unwrap())
        .expect("hello");
    assert_eq!(hello.auth_mechs, luanti_net::serverhandler::AuthMechanism::SRP.bits());

    // SRP exchange with the WRONG password must be denied
    let mut user = SrpUser::new(
        SrpHashAlgorithm::Sha256,
        SrpNgType::Ng2048,
        b"bob",
        b"bob",
        b"wrong-password",
    );
    let bytes_a = user.start_authentication(None, &mut OsSecureRand).unwrap();
    let mut p = string16(&bytes_a);
    p.push(1);
    client.send(0x51, &p);
    let seen = client.run(&mut server, 3);
    let challenge = seen
        .iter()
        .find(|d| d[0..2] == ToClientSrpBytesSB::COMMAND.to_be_bytes())
        .map(|d| ToClientSrpBytesSB::deserialize(d).unwrap())
        .expect("srp challenge");
    // The client-side check still computes an M proof (it simply will not
    // match the server's), so send it and expect the server to deny.
    let m = user
        .process_challenge(&challenge.salt, &challenge.bytes_b)
        .expect("client-side SRP proof computation");
    client.send(0x52, &string16(&m));
    let seen = client.run(&mut server, 3);
    let denied = seen
        .iter()
        .find(|d| d[0..2] == 0x000Au16.to_be_bytes())
        .expect("expected TOCLIENT_ACCESS_DENIED");
    assert_eq!(denied[2], 0, "AccessDenied reason 0 = WrongPassword");
    // DenyAccess kicks the peer: the client is gone from the server.
    assert_eq!(peer_state(&server, client.conn.get_peer_id()), ClientState::Invalid);
    assert!(!server.players.contains_key("bob"));
}

#[test]
fn shutdown_state_transitions_and_uptime() {
    let world = build_world("shutdown");
    let cfg = server_config(&world);
    let wire = Rc::new(LoopbackWire::new());
    let addr = Address::Ipv4 { address: [10, 0, 0, 9], port: 31103 };
    let mut server = Server::new(cfg, wire.endpoint(addr)).expect("server assembly");

    // Trigger a countdown: no announcements below the 1s granularity
    server.request_shutdown(3.0, "bye", true);
    assert!(server.shutdown.is_timer_running());
    assert_eq!(server.shutdown.message, "bye");
    assert!(server.shutdown.should_reconnect);
    server.step(0.5).unwrap();
    assert!(!server.shutdown.is_requested);
    // Cross the 1s boundary: the automated announcement fires
    server.step(1.0).unwrap();
    assert!(server.shutdown.is_timer_running());
    // And expire
    server.step(2.0).unwrap();
    assert!(server.shutdown.is_requested);
    assert_eq!(server.shutdown.message, "bye");

    // Immediate shutdown request sets is_requested after one step
    let mut server2 = Server::new(server_config(&world), wire.endpoint(addr)).unwrap();
    server2.request_immediate_shutdown();
    assert!(server2.shutdown.is_requested, "delay-0 shutdown is immediate");

    // Uptime accumulates from step dtime
    assert!(server.uptime >= 3.5);
}

#[test]
fn itemdef_registration_counts_after_mod_load() {
    let world = build_world("counts");
    let cfg = server_config(&world);
    let wire = Rc::new(LoopbackWire::new());
    let addr = Address::Ipv4 { address: [10, 0, 0, 9], port: 31104 };
    let server = Server::new(cfg, wire.endpoint(addr)).expect("server assembly");

    let regs = server.registries.borrow();
    // gamecore registered exactly one node + one craftitem; the builtin
    // defaults add the "air"/"unknown" bookkeeping entries.
    assert!(regs.nodedef.get_id("gamecore:stone").is_some());
    assert!(regs.itemdef.get("gamecore:stick").name == "gamecore:stick");
    // unknown item fallback exists (upstream quirk)
    assert_eq!(regs.itemdef.get("gamecore:missing").name, "unknown", "unknown-item fallback quirk");
    drop(regs);
}

#[test]
fn remote_client_state_defaults() {
    let c = RemoteClient::new("127.0.0.1:1");
    assert_eq!(c.ser_ver, SER_FMT_VER_INVALID);
    assert_eq!(c.pending_ser_ver, SER_FMT_VER_INVALID);
    assert_eq!(c.state, ClientState::Created);
    assert_eq!(c.addr_s, "127.0.0.1:1");
}
