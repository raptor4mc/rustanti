// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2026 luanti-rs contributors
//
//! Wave-8b tests: block streaming (GetNextBlocks -> emerge queue ->
//! TOCLIENT_BLOCKDATA with the per-client sent-set dedupe) and inventory
//! sync (TOSERVER_INVENTORY_ACTION applied over the live inventories,
//! craft evaluation through the registered craftdef, TOCLIENT_INVENTORY
//! re-send), plus the periodic TOCLIENT_TIME_OF_DAY / TOCLIENT_MOVE_PLAYER
//! sends — all driven through the real wire over the loopback harness.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::PathBuf;
use std::rc::Rc;

use luanti_map::irr_math::{V3f as IrrV3f, V3s16 as IrrV3s16};
use luanti_map::mapnode::MapNode;
use luanti_net::connection::{ConnectionEventType, PEER_ID_SERVER};
use luanti_net::serverhandler::{ClientState, ServerPacketHandlerEnv};
use luanti_net::serverpackets::{ToClientAuthAccept, ToClientBlockData};
use luanti_net::socket::{Address, LoopbackWire};
use luanti_server::config::{ensure_world, ServerConfig};
use luanti_server::server::Server;
use luanti_util::srp::{
    create_salted_verification_key, OsSecureRand, SecureRand, SrpHashAlgorithm, SrpNgType,
};

const BUILTIN_DIR: &str = "/root/oc/luanti-master/builtin";

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "luanti_rs_wave8b_{name}_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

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
core.register_craftitem("gamecore:apple", { description = "Apple" })
core.register_craftitem("gamecore:stick", { description = "Stick" })
core.register_craft({
    output = "gamecore:stick 4",
    recipe = { { "gamecore:apple" } },
})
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
        gameid: Some("mygame".to_string()),
        builtin_path: Some(PathBuf::from(BUILTIN_DIR)),
    }
}

struct TestClient {
    conn: luanti_net::connection::Connection<luanti_net::socket::LoopbackEndpoint>,
    server_addr: Address,
}

impl TestClient {
    fn new(wire: &Rc<LoopbackWire>, server_addr: Address) -> TestClient {
        let ep = wire.endpoint(Address::Ipv4 { address: [10, 0, 8, 5], port: 40021 });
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

    fn peer_id(&self) -> u16 {
        self.conn.get_peer_id()
    }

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
                if ev.type_ == ConnectionEventType::DataReceived && ev.data != [0u8, 0u8] {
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

/// Full login: connect -> INIT -> FIRST_SRP -> INIT2 -> CLIENT_READY
/// (Active). Returns the collected packets of the last stage.
fn login_to_active(
    client: &mut TestClient,
    server: &mut Server<luanti_net::socket::LoopbackEndpoint>,
    name: &str,
) {
    client.connect();
    let _ = client.run(server, 5);

    client.send(0x02, &init_payload(name));
    let seen = client.run(server, 3);
    assert!(
        seen.iter().any(|d| d[0..2] == 0x0002u16.to_be_bytes()),
        "expected TOCLIENT_HELLO"
    );

    // FIRST_SRP registration with an empty password
    let mut salt = [0u8; 16];
    OsSecureRand.fill_buf(&mut salt);
    let (_, verifier) = create_salted_verification_key(
        SrpHashAlgorithm::Sha256,
        SrpNgType::Ng2048,
        name.as_bytes(),
        b"",
        Some(&salt),
        &mut OsSecureRand,
    )
    .unwrap();
    let mut p = string16(&salt);
    p.extend(string16(&verifier.to_vec()));
    p.push(1);
    client.send(0x50, &p);
    let seen = client.run(server, 3);
    assert!(
        seen.iter()
            .any(|d| d[0..2] == ToClientAuthAccept::COMMAND.to_be_bytes()),
        "expected TOCLIENT_AUTH_ACCEPT"
    );

    client.send(0x11, &[]); // INIT2
    let _ = client.run(server, 3);

    // CLIENT_READY -> Active
    let mut cr = Vec::new();
    cr.extend_from_slice(&[5, 7, 0, 0]);
    cr.extend(string16(b"5.7.0"));
    cr.extend_from_slice(&3u16.to_be_bytes());
    client.send(0x43, &cr);
    let _ = client.run(server, 3);
    assert_eq!(
        server.clients.get(&client.peer_id()).map(|c| c.state),
        Some(ClientState::Active)
    );
}

/// Put a generated block with one stone node on the server map.
fn place_block(server: &mut Server<luanti_net::socket::LoopbackEndpoint>, pos: IrrV3s16) {
    let stone_id = server
        .registries
        .borrow()
        .nodedef
        .get_id("gamecore:stone")
        .expect("stone registered");
    let mut env = server.env.borrow_mut();
    let map = env.get_map();
    let block = map
        .emerge_block(pos, true)
        .expect("blank block created");
    block
        .set_node(IrrV3s16::new(1, 1, 1), MapNode::new(stone_id, 0, 0))
        .unwrap();
    block.set_generated(true);
}

fn blockdata_positions(seen: &[Vec<u8>]) -> Vec<IrrV3s16> {
    seen.iter()
        .filter(|d| d[0..2] == 0x0020u16.to_be_bytes())
        .map(|d| {
            let pkt = ToClientBlockData::deserialize(d).unwrap();
            IrrV3s16::new(pkt.pos.x, pkt.pos.y, pkt.pos.z)
        })
        .collect()
}

#[test]
fn block_streaming_sends_dedupes_and_emerges() {
    let world = build_world("stream");
    let wire = Rc::new(LoopbackWire::new());
    let addr = Address::Ipv4 { address: [10, 0, 8, 9], port: 41031 };
    let mut server = Server::new(server_config(&world), wire.endpoint(addr)).expect("server");
    let mut client = TestClient::new(&wire, addr);
    login_to_active(&mut client, &mut server, "player");

    let peer = client.peer_id();

    // Player stands in block (0, 0, 0); one generated block + one air
    // block nearby. Blocks absent from the map must be emerge-requested.
    {
        let player = server.players.get_mut("player").unwrap();
        let sao = player.get_player_sao_mut().unwrap();
        sao.set_base_position(IrrV3f::new(8.0 * 10.0, 20.0 * 10.0, 8.0 * 10.0));
    }
    place_block(&mut server, IrrV3s16::new(0, 0, 0));

    // First steps: the generated block is queued and sent; the empty
    // neighbours get emerge requests.
    let seen = client.run(&mut server, 4);
    let sent = blockdata_positions(&seen);
    assert!(
        sent.contains(&IrrV3s16::new(0, 0, 0)),
        "the generated block around spawn must be streamed: {sent:?}"
    );
    // emerge requests were made for the absent neighbours
    assert!(
        server.emerge.get_queue_size() > 0 || !server.warnings.is_empty(),
        "absent blocks around spawn must be enqueued for emerge"
    );
    // DatabaseDummy cannot load them: the queue is re-filled each step by
    // the scan but stays bounded (each step drains + re-enqueues).
    let _ = client.run(&mut server, 6);
    assert!(
        server.emerge.get_queue_size() < 600,
        "emerge queue must stay bounded: {}",
        server.emerge.get_queue_size()
    );

    // sent-set dedupe: stepping again must NOT re-send the same blocks
    let seen2 = client.run(&mut server, 4);
    let sent2 = blockdata_positions(&seen2);
    assert!(
        sent2.is_empty(),
        "sent blocks must not be re-sent (sent-set dedupe): {sent2:?}"
    );
    {
        let c = server.clients.get(&peer).unwrap();
        assert!(
            c.block_send.is_block_on_wire(IrrV3s16::new(0, 0, 0)),
            "sent block is on the wire until GotBlock"
        );
    }

    // TOSERVER_GOTBLOCKS (0x23) confirms the transfer on the wire
    let mut got = Vec::new();
    got.push(1u8); // count
    got.extend_from_slice(&0i16.to_be_bytes()); // x
    got.extend_from_slice(&0i16.to_be_bytes()); // y
    got.extend_from_slice(&0i16.to_be_bytes()); // z
    client.send(0x24, &got);
    let _ = client.run(&mut server, 2);
    let c = server.clients.get(&peer).unwrap();
    assert!(
        c.block_send.is_block_sent(IrrV3s16::new(0, 0, 0)) && !c.block_send.is_block_on_wire(IrrV3s16::new(0, 0, 0)),
        "GotBlock moves the block from sending to sent"
    );

    // Periodic TOCLIENT_TIME_OF_DAY (0x29): sum of steps > 5s
    for _ in 0..110 {
        server.step(0.05).unwrap();
    }
    client.conn.step(0.05);
    let mut tod = false;
    while let Some(ev) = client.conn.wait_event() {
        if ev.type_ == ConnectionEventType::DataReceived && ev.data[0..2] == 0x0029u16.to_be_bytes() {
            tod = true;
        }
    }
    assert!(tod, "TOCLIENT_TIME_OF_DAY must broadcast every 5s");

    // TOCLIENT_MOVE_PLAYER (0x34) via the handler hook
    <Server<luanti_net::socket::LoopbackEndpoint> as ServerPacketHandlerEnv>::send_move_player(
        &mut server,
        peer,
    );
    let seen_mp = client.run(&mut server, 2);
    assert!(
        seen_mp
            .iter()
            .any(|d| d[0..2] == 0x0034u16.to_be_bytes()),
        "TOCLIENT_MOVE_PLAYER must carry the SAO state"
    );
}

#[test]
fn inventory_move_craft_and_resend_over_the_wire() {
    let world = build_world("inv");
    let wire = Rc::new(LoopbackWire::new());
    let addr = Address::Ipv4 { address: [10, 0, 8, 10], port: 41032 };
    let mut server = Server::new(server_config(&world), wire.endpoint(addr)).expect("server");
    let mut client = TestClient::new(&wire, addr);
    login_to_active(&mut client, &mut server, "player");

    let _peer = client.peer_id();

    // Give the player 5 apples in main[0]
    {
        let idef = server.registries.borrow().itemdef.clone();
        let player = server.players.get_mut("player").unwrap();
        let list = player.inventory.get_list_mut("main").unwrap();
        list.change_item(
            0,
            &luanti_map::inventory::ItemStack::new("gamecore:apple", 5, 0, &idef),
        );
    }

    fn inv_dump(server: &Server<luanti_net::socket::LoopbackEndpoint>) -> Vec<String> {
        let player = server.players.get("player").unwrap();
        let mut os = luanti_map::wire::Writer::new();
        player.inventory.serialize(&mut os, false);
        String::from_utf8_lossy(&os.0)
            .lines()
            .map(|l| l.to_string())
            .collect()
    }

    let before = inv_dump(&server);

    // Wire action: Move 5 player:player main 0 current_player craft 0
    client.send(
        0x31,
        b"Move 1 player:player main 0 current_player craft 0",
    );
    let seen = client.run(&mut server, 3);

    // The server-side inventory moved the stack
    let inv = server.players.get("player").unwrap();
    assert_eq!(
        inv.inventory.get_list("main").unwrap().get_item(0).unwrap().count,
        4,
        "one apple moved, four remain"
    );
    assert_eq!(
        inv.inventory.get_list("craft").unwrap().get_item(0).unwrap().name,
        "gamecore:apple"
    );
    assert_eq!(
        inv.inventory.get_list("craft").unwrap().get_item(0).unwrap().count,
        1
    );


    // A TOCLIENT_INVENTORY (0x27) re-send arrived
    assert!(
        seen.iter().any(|d| d[0..2] == 0x0027u16.to_be_bytes()),
        "expected TOCLIENT_INVENTORY re-send after the action"
    );

    // The re-send byte-differs only in the moved slots (0 emptied, craft
    // slot 0 filled) plus the Width lines of the two touched lists.
    let after = inv_dump(&server);
    assert_eq!(before.len(), after.len());
    let diffs: Vec<usize> = before
        .iter()
        .zip(after.iter())
        .enumerate()
        .filter(|(_, (a, b))| a != b)
        .map(|(i, _)| i)
        .collect();
    // exactly: main slot-0 line, craft Width/slot lines — no other lines
    for i in &diffs {
        let changed_pair = (&before[*i], &after[*i]);
        // the differing lines must be slot/width lines, never other lists
        assert!(
            changed_pair.0.contains("Item")
                || changed_pair.0.contains("Empty")
                || changed_pair.0.contains("Width"),
            "unexpected diff line {changed_pair:?}"
        );
    }
    assert!(
        diffs.len() >= 2 && diffs.len() <= 4,
        "only the moved slots may differ, got {diffs:?}"
    );

    // Wire action: Craft 1 current_player — the registered recipe
    // (1 apple -> 4 sticks) must evaluate and fill craftresult[0].
    client.send(0x31, b"Craft 1 current_player");
    let seen = client.run(&mut server, 3);
    let inv = server.players.get("player").unwrap();
    let result = inv.inventory.get_list("craftresult").unwrap().get_item(0).unwrap();
    assert_eq!(result.name, "gamecore:stick", "craft output");
    assert_eq!(result.count, 4, "craft output count");
    // the input grid was decremented
    assert!(inv
        .inventory
        .get_list("craft")
        .unwrap()
        .get_item(0)
        .unwrap()
        .is_empty());
    assert!(
        seen.iter().any(|d| d[0..2] == 0x0027u16.to_be_bytes()),
        "TOCLIENT_INVENTORY re-send after craft"
    );

    // Wire action: Drop 1 current_player main 3 — wait, craft result is at
    // craftresult; move the crafted sticks to main first (swap-free move).
    client.send(
        0x31,
        b"Move 4 player:player craftresult 0 current_player main 3",
    );
    let _ = client.run(&mut server, 3);
    let inv = server.players.get("player").unwrap();
    assert_eq!(
        inv.inventory.get_list("main").unwrap().get_item(3).unwrap().count,
        4
    );

    // Drop 2 of them (the entity spawn is a recorded gap; the stack leaves
    // the inventory like upstream).
    client.send(0x31, b"Drop 2 player:player main 3");
    let _ = client.run(&mut server, 3);
    let inv = server.players.get("player").unwrap();
    assert_eq!(
        inv.inventory.get_list("main").unwrap().get_item(3).unwrap().count,
        2
    );
    assert!(
        server
            .unported
            .iter()
            .any(|s| s.contains("dropped item entity spawn")),
        "the missing drop-entity spawn is recorded"
    );
}
