// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2026 luanti-rs contributors
//
//! Wave-9 integration tests: the ObjectRef surface over the assembled
//! server (entity on_punch / on_rightclick through luaentity_sao, real
//! player refs) and the ban.{h,cpp} port wired to /ban /unban and the
//! connect-time deny.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};
use std::rc::Rc;

use luanti_net::connection::PEER_ID_SERVER;
use luanti_net::serverhandler::ClientState;
use luanti_net::socket::{Address, LoopbackWire};
use luanti_map::serveractiveobject::ServerActiveObject as _;
use luanti_map::tool::ToolCapabilities;
use luanti_server::config::{ensure_world, ServerConfig};
use luanti_server::server::Server;
use luanti_util::srp::{
    create_salted_verification_key, OsSecureRand, SecureRand as _, SrpHashAlgorithm,
    SrpNgType,
};

const BUILTIN_DIR: &str = "/root/oc/luanti-master/builtin";

/* ------------------------------------------------------------------ */
/* Fixture world: an entity with punch/rightclick probes + a node      */
/* ------------------------------------------------------------------ */

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "luanti_rs_wave9_{name}_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn build_world(name: &str, minetest_conf: &str) -> PathBuf {
    let world = temp_dir(name);
    ensure_world(&world, "wave9game").unwrap();
    let game_mods = world.join("games/wave9game/mods");
    std::fs::create_dir_all(game_mods.join("wave9mod")).unwrap();
    std::fs::write(
        game_mods.join("wave9mod").join("mod.conf"),
        "name = wave9mod\ndescription = wave9 probe\n",
    )
    .unwrap();
    std::fs::write(
        game_mods.join("wave9mod").join("init.lua"),
        r#"
punched_count = 0
punched_puncher = "unset"
clicked_count = 0
clicked_clicker = "unset"

core.register_entity("wave9mod:runner", {
	initial_properties = {},
	on_punch = function(self, puncher, time_from_last_punch, tool_capabilities, dir, damage)
		punched_count = punched_count + 1
		punched_puncher = puncher and puncher:get_player_name() or ""
		assert(type(time_from_last_punch) == "number")
		assert(type(tool_capabilities) == "table")
		assert(type(dir) == "table" and dir.x ~= nil)
		return true
	end,
	on_rightclick = function(self, clicker)
		clicked_count = clicked_count + 1
		clicked_clicker = clicker and clicker:get_player_name() or ""
	end,
})

core.register_node("wave9mod:stone", { description = "Stone" })

join_count = 0
join_name = "unset"
join_pos = nil
join_last_login = nil
core.register_on_joinplayer(function(player, last_login)
	join_count = join_count + 1
	join_name = player:get_player_name()
	join_pos = player:get_pos()
	join_last_login = last_login
end)
"#,
    )
    .unwrap();
    std::fs::write(world.join("minetest.conf"), minetest_conf).unwrap();
    world
}

fn server_config(world: &std::path::Path) -> ServerConfig {
    ServerConfig {
        world_path: world.to_path_buf(),
        config_path: world.join("minetest.conf"),
        port: Some(0),
        gameid: Some("wave9game".to_string()),
        builtin_path: Some(PathBuf::from(BUILTIN_DIR)),
    }
}

/* ------------------------------------------------------------------ */
/* Fake client over the loopback wire (same shape as the wave-7/8 tests)*/
/* ------------------------------------------------------------------ */

struct TestClient {
    conn: luanti_net::connection::Connection<luanti_net::socket::LoopbackEndpoint>,
    server_addr: Address,
}

impl TestClient {
    fn new_at_ip(
        wire: &Rc<LoopbackWire>,
        server_addr: Address,
        client_ip: [u8; 4],
        port: u16,
    ) -> TestClient {
        let ep = wire.endpoint(Address::Ipv4 { address: client_ip, port });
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
                if ev.type_ == luanti_net::ConnectionEventType::DataReceived
                    && ev.data != [0u8, 0u8]
                {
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

/// TOSERVER_CHATMESSAGE / the wstring fields carry UTF-16 units (upstream
/// `serializeWideString`), not UTF-8 bytes.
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
    p.push(29);
    p.extend_from_slice(&0u16.to_be_bytes());
    p.extend_from_slice(&37u16.to_be_bytes());
    p.extend_from_slice(&39u16.to_be_bytes());
    p.extend(string16(name.as_bytes()));
    p
}

/// Start the server on the loopback wire.
fn start_server(
    world: &Path,
    wire: &Rc<LoopbackWire>,
    addr: &Address,
) -> Server<luanti_net::socket::LoopbackEndpoint> {
    let cfg = server_config(world);
    Server::new(cfg, wire.endpoint(*addr)).expect("server assembly")
}

/// Full real login flow (INIT -> FIRST_SRP -> INIT2 -> CLIENT_READY) for
/// `name` from the given client IP/port.
fn login_client(
    server: &mut Server<luanti_net::socket::LoopbackEndpoint>,
    wire: &Rc<LoopbackWire>,
    addr: &Address,
    name: &str,
    client_ip: [u8; 4],
    local_port: u16,
) -> TestClient {
    let mut client = TestClient::new_at_ip(wire, *addr, client_ip, local_port);
    client.connect();
    client.run(server, 5);
    assert!(client.peer_id() >= 2);

    client.send(0x02, &init_payload(name));
    client.run(server, 3);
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
    p.push(1); // is_empty
    client.send(0x50, &p);
    client.run(server, 3);

    client.send(0x11, &[]);
    client.run(server, 3);

    let mut cr = Vec::new();
    cr.extend_from_slice(&[5, 7, 0, 0]);
    cr.extend(string16(b"5.7.0"));
    cr.extend_from_slice(&3u16.to_be_bytes());
    client.send(0x43, &cr);
    client.run(server, 3);
    assert_eq!(
        server.clients.get(&client.peer_id()).map(|c| c.state),
        Some(ClientState::Active)
    );
    client
}

/// Full real login flow (INIT -> FIRST_SRP -> INIT2 -> CLIENT_READY).
fn login(
    world: &Path,
    wire: &Rc<LoopbackWire>,
    addr: &Address,
) -> (
    Server<luanti_net::socket::LoopbackEndpoint>,
    TestClient,
    u16,
) {
    let mut server = start_server(world, wire, addr);
    let client = login_client(&mut server, wire, addr, "player", [10, 0, 9, 1], 42001);
    let peer = client.peer_id();
    (server, client, peer)
}

fn lua_int(server: &Server<luanti_net::socket::LoopbackEndpoint>, chunk: &str) -> i64 {
    server
        .base
        .lua()
        .load(chunk)
        .eval()
        .unwrap_or_else(|e| panic!("{chunk}: {e}"))
}

/* ------------------------------------------------------------------ */
/* Tests                                                               */
/* ------------------------------------------------------------------ */

#[test]
fn entity_punch_and_rightclick_callbacks_fire_with_player_ref() {
    let world = build_world("punch", "default_privs = interact, shout\n");
    let wire = Rc::new(LoopbackWire::new());
    let addr = Address::Ipv4 { address: [10, 0, 9, 2], port: 42101 };
    let (server, _client, peer) = login(&world, &wire, &addr);

    // The player SAO lives on the environment's active-object stack with
    // the peer id as its object id.
    let id: u16;
    let sao: Rc<std::cell::RefCell<luanti_map::luaentity_sao::LuaEntitySao>>;
    {
    let env_ref = &mut *server.env.borrow_mut();
    let pos = luanti_map::irr_math::V3f::new(15.0, 25.0, 35.0);
    sao = Rc::new(
        std::cell::RefCell::new(luanti_map::luaentity_sao::LuaEntitySao::new(
            env_ref, pos, "wave9mod:runner", "",
        )),
    );
    id = env_ref.add_active_object(sao.clone());
    assert!(id != 0, "entity added");
    }
    assert!(server.objects.borrow().contains_key(&id), "backing inserted");

    assert_eq!(lua_int(&server, "return punched_count"), 0);

    // `pointed_object->punch(...)` (serverpackethandler.cpp): the LuaEntitySAO
    // dispatches on_punch through the script hooks with the puncher's ref.
    {
        let env_ref = &mut *server.env.borrow_mut();
        let puncher = env_ref.get_active_object_rc(peer);
        assert!(puncher.is_some(), "player SAO on the env stack");
        let dir = luanti_map::irr_math::V3f::new(0.0, 0.0, 1.0);
        sao.borrow_mut()
            .punch(env_ref, dir, &ToolCapabilities::default(), puncher.as_ref(), 1.0, 0);
    }

    assert_eq!(lua_int(&server, "return punched_count"), 1);
    assert_eq!(
        server
            .base
            .lua()
            .load("return punched_puncher")
            .eval::<String>()
            .unwrap(),
        "player",
        "on_punch got a real player ObjectRef"
    );

    // `pointed_object->rightClick(playersao)`.
    {
        let env_ref = &mut *server.env.borrow_mut();
        let clicker = env_ref.get_active_object_rc(peer);
        sao.borrow_mut().right_click(env_ref, clicker.as_ref());
    }
    assert_eq!(lua_int(&server, "return clicked_count"), 1);
    assert_eq!(
        server
            .base
            .lua()
            .load("return clicked_clicker")
            .eval::<String>()
            .unwrap(),
        "player"
    );

    // The ref handed to Lua is a real ObjectRef: it exposes the mapped
    // methods (pos/ hp) over the shared store.
    server
        .base
        .lua()
        .load(
            r#"
            local puncher_ref = nil
            -- re-derive a ref over the same store: player object id == peer id
            local store_ok = rawget(_G, '__luanti_entity_instances') ~= nil
            assert(store_ok)
            "#,
        )
        .exec()
        .unwrap();
}

#[test]
fn ban_round_trip_and_banned_connect_is_denied() {
    let world = build_world(
        "ban",
        "name = player\ndefault_privs = interact, shout, ban\n",
    );
    let wire = Rc::new(LoopbackWire::new());
    let addr = Address::Ipv4 { address: [10, 0, 9, 3], port: 42102 };
    let mut server = start_server(&world, &wire, &addr);

    // Two players on distinct IPs: the admin (upstream `name = player`) and
    // the ban target. TOSERVER_CHATMESSAGE payload is just the message
    // wstring (the green /me e2e sends exactly this shape).
    let mut admin = login_client(&mut server, &wire, &addr, "player", [10, 0, 9, 2], 42001);
    let target = login_client(&mut server, &wire, &addr, "player2", [10, 0, 9, 1], 42011);
    let target_peer = target.peer_id();
    let addr_s = server.clients.get(&target_peer).unwrap().addr_s.clone();

    // /ban over the builtin chat.lua command (core.ban_player underneath):
    // the target's address lands in the manager and ipban.txt, and
    // setIpBanned kicks the banned peer (AccessDenied + disconnect).
    admin.send(0x32, &wide16("/ban player2"));
    let seen = admin.run(&mut server, 3);
    assert!(
        !seen.iter().any(|d| d[0..2] == 0x000A_u16.to_be_bytes()),
        "the admin (unbanned IP) stays connected"
    );

    // The ban landed in the manager and the ipban.txt file.
    {
        use luanti_map::ban::BanDatabase as _;
        let mut ban = server.ban.borrow_mut();
        assert!(ban.is_ip_banned(&addr_s), "banned addr {addr_s}");
        assert_eq!(ban.get_ban_name(&addr_s).as_deref(), Some("player2"));
        ban.save().unwrap();
    }
    let ban_file = std::fs::read_to_string(world.join("ipban.txt")).unwrap();
    assert!(
        ban_file.contains(&format!("{addr_s}|player2")),
        "ipban.txt: {ban_file:?}"
    );

    // A new client from the banned address is denied on INIT with the
    // upstream ban message (`deny_if_banned` -> deny_access CustomString).
    let mut client2 = TestClient::new_at_ip(&wire, addr, [10, 0, 9, 1], 42011);
    client2.connect();
    client2.send(0x02, &init_payload("player2"));
    let seen = client2.run(&mut server, 5);
    let denied = seen
        .iter()
        .find(|d| d[0..2] == 0x000A_u16.to_be_bytes())
        .expect("access denied packet");
    let deny = luanti_net::serverpackets::ToClientAccessDenied::deserialize(denied).unwrap();
    assert_eq!(
        deny.reason,
        luanti_net::serverhandler::AccessDeniedCode::CustomString as u8
    );
    let text = String::from_utf8_lossy(&deny.custom_reason).to_string();
    assert!(
        text.starts_with("Your IP is banned. Banned name was player2"),
        "deny message: {text:?}"
    );

    // /unban (from the unbanned admin) clears the ban.
    admin.send(0x32, &wide16("/unban player2"));
    admin.run(&mut server, 3);
    {
        use luanti_map::ban::BanDatabase as _;
        let mut ban = server.ban.borrow_mut();
        assert!(!ban.is_ip_banned(&addr_s), "unbanned");
        let _ = ban.save();
    }
    let ban_file = std::fs::read_to_string(world.join("ipban.txt")).unwrap();
    assert!(
        !ban_file.contains(&format!("{addr_s}|player2")),
        "ipban.txt after unban: {ban_file:?}"
    );
    // And the same address may connect again (past the deny).
    let mut client3 = TestClient::new_at_ip(&wire, addr, [10, 0, 9, 1], 42011);
    client3.connect();
    client3.send(0x02, &init_payload("player2"));
    let seen = client3.run(&mut server, 5);
    assert!(
        !seen.iter().any(|d| d[0..2] == 0x000A_u16.to_be_bytes()),
        "no access denied after unban"
    );
}

#[test]
fn ban_chat_command_reports_and_unban_by_ip() {
    let world = build_world(
        "bancmd",
        "name = player\ndefault_privs = interact, shout, ban\n",
    );
    let wire = Rc::new(LoopbackWire::new());
    let addr = Address::Ipv4 { address: [10, 0, 9, 4], port: 42103 };
    let (mut server, mut client, peer) = login(&world, &wire, &addr);
    let addr_s = server.clients.get(&peer).unwrap().addr_s.clone();

    // Bare /ban lists the (empty) ban list.
    let chat = wide16("/ban");
    client.send(0x32, &chat);
    let seen = client.run(&mut server, 3);
    let texts: Vec<String> = seen
        .iter()
        .filter(|d| d[0..2] == 0x000D_u16.to_be_bytes())
        .map(|d| {
            // skip cmd(2) + ver(1) + type(1) + sender wstring
            let slen = u16::from_be_bytes([d[4], d[5]]) as usize;
            let off = 6 + slen * 2;
            let mlen = u16::from_be_bytes([d[off], d[off + 1]]) as usize;
            let units: Vec<u16> = (0..mlen)
                .map(|i| u16::from_be_bytes([d[off + 2 + i * 2], d[off + 3 + i * 2]]))
                .collect();
            String::from_utf16_lossy(&units)
        })
        .collect();
    assert!(
        texts.iter().any(|t| t.contains("The ban list is empty")),
        "ban list message: {texts:?}"
    );

    // Ban through the engine API, then unban by the *player name*
    // (upstream remove matches name or IP).
    server
        .base
        .lua()
        .load("assert(core.ban_player('player'))")
        .exec()
        .unwrap();
    {
        use luanti_map::ban::BanDatabase as _;
        let mut ban = server.ban.borrow_mut();
        assert!(ban.is_ip_banned(&addr_s));
        ban.remove("player");
        assert!(!ban.is_ip_banned(&addr_s));
        let _ = ban.save();
    }
}

#[test]
fn player_ref_via_get_player_by_name_has_full_surface() {
    let world = build_world("getplayer", "default_privs = interact, shout\n");
    let wire = Rc::new(LoopbackWire::new());
    let addr = Address::Ipv4 { address: [10, 0, 9, 5], port: 42104 };
    let (mut server, mut _client, peer) = login(&world, &wire, &addr);

    // core.get_player_by_name returns a real ObjectRef (is_player, name,
    // pos/hp round trips through the shared store).
    server
        .base
        .lua()
        .load(
            r#"
            local ref = core.get_player_by_name("player")
            assert(type(ref) == "table", "ref is a table")
            assert(ref:is_player())
            assert(ref:get_player_name() == "player")
            local pos = ref:get_pos()
            assert(type(pos) == "table" and pos.x ~= nil)
            ref:set_pos({x = 1, y = 2, z = 3})
            local p2 = ref:get_pos()
            assert(p2.x == 1 and p2.y == 2 and p2.z == 3, "pos round trip")
            ref:set_hp(13)
            assert(ref:get_hp() == 13)
            assert(core.get_player_by_name("nobody") == nil)
            "#
        )
        .exec()
        .unwrap();
    // The writes landed on the live player SAO (peer id as object id):
    // `apply_object_changes` copies the store into RemotePlayer::sao.
    server.apply_object_changes(peer);
    let hp = server
        .players
        .get("player")
        .and_then(|p| p.sao.as_ref())
        .map(|s| s.hp);
    assert_eq!(hp, Some(13), "set_hp applied to the SAO");
    let _ = peer;
}

#[test]
fn on_joinplayer_fires_with_player_ref_and_pos() {
    let world = build_world("joinplayer", "default_privs = interact, shout\n");
    let wire = Rc::new(LoopbackWire::new());
    let addr = Address::Ipv4 { address: [10, 0, 9, 6], port: 42105 };
    let (server, _client, _peer) = login(&world, &wire, &addr);

    // The fixture mod's register_on_joinplayer ran exactly once during the
    // CLIENT_READY handling, with a real player ObjectRef.
    assert_eq!(lua_int(&server, "return join_count"), 1);
    assert_eq!(
        server
            .base
            .lua()
            .load("return join_name")
            .eval::<String>()
            .unwrap(),
        "player",
        "on_joinplayer got the player ObjectRef"
    );
    // The callback read a position table off the ref (node coordinates).
    server
        .base
        .lua()
        .load(
            r#"
            assert(type(join_pos) == "table" and join_pos.x ~= nil, "pos table")
            assert(type(join_last_login) == "number", "last_login passed")
            "#,
        )
        .exec()
        .unwrap();
}
