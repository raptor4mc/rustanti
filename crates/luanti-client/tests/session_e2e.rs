// Luanti client shell — session e2e: the real ClientSession login flow
// against the real in-process dedicated server over the loopback wire.
//
// SPDX-License-Identifier: LGPL-2.1-or-later
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

use luanti_client::session::{ClientSession, SessionState};
use luanti_map::irr_math::V3s16 as IrrV3s16;
use luanti_map::mapnode::MapNode;
use luanti_net::socket::{Address, LoopbackWire};
use luanti_server::config::{ensure_world, ServerConfig};
use luanti_server::server::Server;
use luanti_util::vector::V3f;

const BUILTIN_DIR: &str = "/root/oc/luanti-master/builtin";

static TEMP_DIR_COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "rustanti_client_{name}_{}_{}",
        std::process::id(),
        TEMP_DIR_COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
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

/// The server binds a loopback address; the client session another one on
/// the same wire.
struct Fixture {
    wire: Rc<LoopbackWire>,
    server_addr: Address,
}

fn fixture(name: &str) -> (Fixture, Server<luanti_net::socket::LoopbackEndpoint>) {
    let world = temp_dir(name);
    fixture_at(name, &world)
}

fn fixture_at(
    _name: &str,
    world: &std::path::Path,
) -> (Fixture, Server<luanti_net::socket::LoopbackEndpoint>) {
    ensure_world(world, "e2egame").unwrap();
    // The test game's mods live in the world dir (same fixture shape as
    // the dedicated-server e2e): one node + one craftitem.
    let game_mods = world.join("games/e2egame/mods");
    if !game_mods.exists() {
        std::fs::create_dir_all(game_mods.join("worldcore")).unwrap();
        std::fs::write(
            game_mods.join("worldcore").join("mod.conf"),
            "name = worldcore\ndescription = e2e game base\n",
        )
        .unwrap();
        std::fs::write(
            game_mods.join("worldcore").join("init.lua"),
            "core.register_node(\"worldcore:stone\", { description = \"Stone\" })\ncore.register_craftitem(\"worldcore:stick\", { description = \"Stick\" })\n",
        )
        .unwrap();
    }
    let wire = Rc::new(LoopbackWire::new());
    let server_addr = Address::Ipv4 { address: [10, 0, 8, 1], port: 41200 };
    let cfg = server_config(world);
    let server = Server::new(cfg, wire.endpoint(server_addr)).expect("server assembly");
    (Fixture { wire, server_addr }, server)
}

/// Drive both the server and the session for `steps` × 0.05 s.
fn run_pair(
    server: &mut Server<luanti_net::socket::LoopbackEndpoint>,
    session: &mut ClientSession<luanti_net::socket::LoopbackEndpoint>,
    steps: usize,
) {
    for _ in 0..steps {
        server.step(0.05).unwrap();
        session.step(0.05, 0).unwrap();
    }
}

/// FIRST_SRP registration → AuthAccept → INIT2 → definitions →
/// CLIENT_READY → Active, then block receive, chat receive, and PlayerPos
/// reaching the server SAO.
#[test]
fn full_login_lifecycle_reaches_active() {
    let (fx, mut server) = fixture("lifecycle");

    let ep = fx.wire.endpoint(Address::Ipv4 { address: [10, 0, 8, 2], port: 41201 });
    let mut session = ClientSession::new(ep, fx.server_addr, "player", "", 2);
    session.connect();
    run_pair(&mut server, &mut session, 30);

    assert_eq!(session.state(), SessionState::Active, "login must reach Active");
    assert!(session.peer_id() >= 2, "assigned a peer id");
    // Definitions arrived: the nodedef manager parsed (unknown nodes get
    // allocated, so the manager is usable for block deserialization).
    assert!(
        !session.warnings.iter().any(|w| w.contains("nodedef")),
        "nodedef parse warnings: {:?}",
        session.warnings
    );
    // The server saw the CLIENT_READY (its ready list has our peer).
    assert!(server.clients_ready.contains(&session.peer_id()));
    assert_eq!(
        server.clients.get(&session.peer_id()).map(|c| c.state),
        Some(luanti_net::serverhandler::ClientState::Active)
    );
    // The player exists server-side and got the client's version info.
    assert!(server.players.contains_key("player"));
}

/// The server's inventory broadcast for the joined player parses into the
/// session's real Inventory state.
#[test]
fn inventory_receive_parses() {
    let (fx, mut server) = fixture("inventory");
    let ep = fx.wire.endpoint(Address::Ipv4 { address: [10, 0, 8, 3], port: 41202 });
    let mut session = ClientSession::new(ep, fx.server_addr, "player", "", 2);
    session.connect();
    run_pair(&mut server, &mut session, 30);
    assert_eq!(session.state(), SessionState::Active);
    // The server-side inventory send is an env method (the init2 flow
    // above does not trigger it on its own); invoke the real send path.
    server.send_player_inventory(session.peer_id(), true, false);
    run_pair(&mut server, &mut session, 15);
    // The session parsed it (no parse warnings about it).
    assert!(
        !session.warnings.iter().any(|w| w.contains("inventory")),
        "inventory parse warnings: {:?}",
        session.warnings
    );
    assert!(
        session.world.inventory.is_some(),
        "TOCLIENT_INVENTORY parsed into real Inventory state"
    );
}

/// A real server-side MapBlock, streamed with `send_block_no_lock`, is
/// deserialized by the session into its world (and the node round-trips).
#[test]
fn block_receive_round_trips() {
    let (fx, mut server) = fixture("blocks");
    let ep = fx.wire.endpoint(Address::Ipv4 { address: [10, 0, 8, 4], port: 41203 });
    let mut session = ClientSession::new(ep, fx.server_addr, "player", "", 2);
    session.connect();
    run_pair(&mut server, &mut session, 30);
    assert_eq!(session.state(), SessionState::Active);

    // Build a real block in the server map with a registered node inside.
    let stone_id = server
        .registries
        .borrow()
        .nodedef
        .get_id("worldcore:stone")
        .expect("stone registered by the e2e game");
    let blockpos = IrrV3s16::new(0, 0, 0);
    {
        let mut env = server.env.borrow_mut();
        let block = env.get_map().emerge_block(blockpos, true).expect("blank block created");
        block
            .set_node(IrrV3s16::new(1, 1, 1), MapNode::new(stone_id, 0, 0))
            .unwrap();
    }
    assert!(server.send_block_no_lock(session.peer_id(), blockpos));
    run_pair(&mut server, &mut session, 30);

    let key = (0i16, 0i16, 0i16);
    assert!(session.world.blocks.contains_key(&key), "block stored client-side");
    {
        let gd = session.world.gamedef.borrow();
        let block = session.world.blocks.get(&key).unwrap();
        let (node, ok) = block.get_node(IrrV3s16::new(1, 1, 1));
        assert!(ok);
        assert_eq!(node.get_content(), stone_id, "node id survived the wire");
        let _ = gd;
    }
    // The session acknowledged the block (server got-block bookkeeping).
    assert!(
        !server.warnings.iter().any(|w| w.contains("nonexistent block")),
        "server acknowledged GOTBLOCKS: {:?}",
        server.warnings.last()
    );
}

/// Chat broadcast reaches the session's chat log.
#[test]
fn chat_receive() {
    let (fx, mut server) = fixture("chat");
    let ep = fx.wire.endpoint(Address::Ipv4 { address: [10, 0, 8, 5], port: 41204 });
    let mut session = ClientSession::new(ep, fx.server_addr, "player", "", 2);
    session.connect();
    run_pair(&mut server, &mut session, 30);
    assert_eq!(session.state(), SessionState::Active);

    server.broadcast_chat("welcome to rustanti");
    run_pair(&mut server, &mut session, 60);
    assert!(
        session
            .chat_log()
            .iter()
            .any(|m| m.message.contains("welcome to rustanti")),
        "chat event in the session log: {:?}",
        session.chat_log()
    );
}

/// PlayerPos sends update the server-side SAO (the /100 wire scaling).
#[test]
fn playerpos_updates_server_sao() {
    let (fx, mut server) = fixture("playerpos");
    let ep = fx.wire.endpoint(Address::Ipv4 { address: [10, 0, 8, 6], port: 41205 });
    let mut session = ClientSession::new(ep, fx.server_addr, "player", "", 2);
    session.connect();
    run_pair(&mut server, &mut session, 30);
    assert_eq!(session.state(), SessionState::Active);

    // Local prediction moves the player; periodic PlayerPos reports it.
    session.set_look(0.0, std::f32::consts::FRAC_PI_2);
    for _ in 0..20 {
        session.move_locally(V3f::new(0.62, 0.0, -0.41));
        run_pair(&mut server, &mut session, 2);
    }

    let sao = server
        .players
        .get("player")
        .and_then(|p| p.get_player_sao())
        .expect("player SAO");
    assert!(sao.base_position.x.abs() > 1.0, "x moved server-side: {}", sao.base_position.x);
    assert!(sao.base_position.z.abs() > 0.5, "z moved server-side: {}", sao.base_position.z);
    // Yaw round-trips through the /100 f100 fields.
    let yaw = session.yaw();
    assert!(sao.get_yaw() > yaw - 0.05 && sao.get_yaw() < yaw + 0.05,
        "yaw reported: {} vs session {}", sao.get_yaw(), yaw);
}

/// A wrong password on an existing account is denied by the real SRP
/// handshake (server M-check fails) and the session reports Denied; the
/// correct password logs in against the stored verifier.
#[test]
fn wrong_password_denied_correct_accepted() {
    let world = temp_dir("wrongpw");

    // 1) Register "player" with password "hunter2" on a fresh server.
    {
        let (fx, mut server) = fixture_at("wrongpw-reg", &world);
        let ep = fx.wire.endpoint(Address::Ipv4 { address: [10, 0, 8, 7], port: 41206 });
        let mut session = ClientSession::new(ep, fx.server_addr, "player", "hunter2", 2);
        session.connect();
        run_pair(&mut server, &mut session, 30);
        assert_eq!(session.state(), SessionState::Active, "first login registers");
        server.request_shutdown(0.05, "restart", false);
        run_pair(&mut server, &mut session, 15);
    }

    // 2) A new server over the same world dir loads the stored verifier.
    let (fx, mut server) = fixture_at("wrongpw-real", &world);

    // Wrong password: the SRP M-check fails server-side → denied.
    let ep = fx.wire.endpoint(Address::Ipv4 { address: [10, 0, 8, 8], port: 41207 });
    let mut bad = ClientSession::new(ep, fx.server_addr, "player", "wrong-password", 2);
    bad.connect();
    run_pair(&mut server, &mut bad, 30);
    assert_eq!(bad.state(), SessionState::Denied, "wrong password denied");

    // Correct password: SRP login against the stored verifier succeeds.
    let ep2 = fx.wire.endpoint(Address::Ipv4 { address: [10, 0, 8, 9], port: 41208 });
    let mut good = ClientSession::new(ep2, fx.server_addr, "player", "hunter2", 2);
    good.connect();
    run_pair(&mut server, &mut good, 30);
    assert_eq!(
        good.state(),
        SessionState::Active,
        "correct password logs in against the stored SRP verifier"
    );
}

/// Empty-password registration is rejected when the server disallows it
/// (`disallow_empty_password` from settings).
#[test]
fn empty_password_disallowed_denied() {
    let (fx, mut server) = fixture("emptypw");
    {
        server.settings.set_bool("disallow_empty_password", true);
    }
    let ep = fx.wire.endpoint(Address::Ipv4 { address: [10, 0, 8, 10], port: 41209 });
    let mut session = ClientSession::new(ep, fx.server_addr, "player", "", 2);
    session.connect();
    run_pair(&mut server, &mut session, 30);
    assert_eq!(session.state(), SessionState::Denied, "empty password rejected");
    assert!(
        session.deny_reason.as_deref().unwrap_or("").contains("Password") ||
        session.deny_reason.as_deref().unwrap_or("").contains("password"),
        "deny reason names the empty password: {:?}",
        session.deny_reason
    );
}
