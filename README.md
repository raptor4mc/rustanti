# luanti-rs (rebuild)

Rust port of [Luanti](https://github.com/luanti-org/luanti) (LGPL-2.1-or-later), built core-out,
validated against upstream's own C++ unit tests. Goal: a headless, protocol-compatible server that
runs the unmodified `builtin/` Lua and `games/devtest` on a Rust core. This is a **rebuild** of a
lost port — the architecture, quirk catalog and per-module specs are known; the code is being
re-produced module by module with subagent waves.

## Layout

- `crates/luanti-irr`: Irrlicht core subset (vector2d/3d, aabbox3d, matrix4, quaternion, irrMath, SColor, line3d, plane3d)
- `crates/luanti-util`: PRNGs, noise, vectors/AABB, big-endian serialization, zlib/zstd framing, numeric helpers, settings, strings
- `crates/luanti-map`: MapNode, VoxelArea/VoxelManipulator, NodeDefManager, metadata, timers, tool, itemdef, inventory, craftdef, mapblock/map/mapgen, database backends, SAOs, serverenvironment
- `crates/luanti-net`: connection/MTP, server+client packet layers, chat, auth handshake (SRP)
- `crates/luanti-script`: Lua API via mlua (builtin boot, env API, async engine, inventory/item/craft surface)
- `crates/luanti-render`: Vulkan renderer via ash (compile-only until GPU available)
- `crates/luanti-ffi`: cppglue linking the Rust port into the upstream C++ test build

## Rules of the port (non-negotiable)

1. **One Rust module per upstream file**; upstream names in snake_case (`getContainerPos` → `get_container_pos`). Port upstream tests 1:1 so they port mechanically.
2. **Keep historical quirks bit-exact** (e.g. `myfloor` rounds exact negative integers down by one).
3. **C++ exceptions → `Result`; UB → explicit wrapping arithmetic.** No `todo!()`/`unimplemented!`/stubs — port fully or list the omission here.
4. Catch2 tests drawing random numbers use a fixed-seed PRNG repeated over several seeds. Byte-exact tests use hand-computed buffers.
5. License: LGPL-2.1-or-later; keep it. Clippy: `unwrap_used`/`expect_used` denied workspace-wide (tests may unwrap).
6. Git: each agent commits its own files when green. Coordinator verifies and pushes per batch.
7. Optional extra net: `rust-anything` record→diff→gate on pure-function surfaces (noise, PRNG, serialize, mapgen math) where a thin harness around upstream C++ is cheap.

## Toolchain

Rust 1.97: `export PATH=/usr/lib/rust-1.97/bin:$PATH` (system cargo 1.75 can't read the lockfile).
**Every** cargo command: `CARGO_TARGET_DIR=/root/oc-target CARGO_INCREMENTAL=0`.
Box: 2 cores / 7 GB — builds are slow; stagger verification, never build in parallel with another cargo run.

## Rebuild wave plan

| Wave | Modules | Status |
|---|---|---|
| 1 | luanti-irr; luanti-util; luanti-map core (mapnode/voxel/nodedef/metadata/timers/staticobject/pointabilities); luanti-map items (itemdef/inventory/craftdef/tool) | ✅ done — 123 tests |
| 2 | mapblock/mapsector/map + database backends (files/sqlite, MapDatabase), network connection/MTP + serverpackets, itemgroup/sound, test ports tail | ✅ done — 185 tests |
| 3 | BE wire arbitration; serverenvironment + SAO stack; Lua content surface (register_node/item/craft); server packet handlers (TOSERVER_*) | ✅ done — 271 tests |
| 4 | mapgen family + blockmodifier/LBM + voxalgo + emerge + dungeongen + remoteplayer/player DB + auth DB | ✅ done — 377 tests |
| 5 | luanti-script: env node API, inventory/itemstack surface, SRP-6a + login handshake (bit-exact vs compiled C), async engine, l_server, privs, shutdown state | ✅ done — 465 tests |
| 6 | net depth (TOCLIENT_* parse, chat module, modchannels), server mod-loading + mod storage + game bootstrap scoreboard, formspec parser | ✅ done — 614 tests |
| 7 | server core assembly (Server struct, clientiface session layer, player mgmt, config/world setup, SRP login, chat routing, shutdown state machine) → **first launchable binary** (`luanti-server` dedicated server) + full loopback e2e lifecycle test | ✅ done — 635 tests |
| 8 (server half) | client-playable server: definition wire bodies (byte-exact itemdef pv51/pv43, nodedef blob, media announce), CLIENT_READY, block streaming + emerge queue, inventory sync over the wire, interact (dig/place + anticheat + node callbacks), chat commands | ✅ done — 670 tests, clippy clean |
| 9 | client phase start: ObjectRef + entity callbacks + bans (server complete), content mesh pipeline (luanti-client, 32 golden tests), RenderBackend dual backends Vulkan default + OpenGL fallback (luanti-render, compile-verified, headless-tested) | ✅ done — 750 tests |

## Wave 8 — what a real official client can/can't do against the binary

`cargo run -p luanti-server -- --world <world> --gameid <gameid>` assembles the
full dedicated server (config/defaults, world + DB backends, builtin boot, mod
loading, mod storage, auth/player DBs, MTP listener). Proven end-to-end in
`crates/luanti-server/tests/dedicated_server_e2e.rs` over the loopback MTP
harness: INIT → Hello(FIRST_SRP) → FIRST_SRP → AuthAccept → Init2 →
definitions → Active → PlayerPos (SAO /100 scaling) → chat routing →
request_shutdown → clean exit, with auth row, player-DB persistence (incl.
position), mod-storage round-trip and registry counts asserted.

Works against the official client: connection/handshake, first-login SRP
registration, existing-login SRP verify (incl. deny on wrong password),
AuthAccept, Init2/definitions state machine, TOSERVER_PLAYERPOS, chat send
(wire-parse + routing), shutdown announcements.

Still NOT reachable by a real client (documented omissions, parse-level only):
TOCLIENT_MOVE/TIME_OF_DAY/CSM_RESTRICTION_FLAGS bodies (recorded, not
serialized), TOCLIENT_BLOCK_DATA streaming (no emerge queue/block send queue —
emerge requests record unported), chat commands, inventory wire sync/actions,
bans, movement anticheat, mod channels. Ported in wave 8a (byte-exact):
TOCLIENT_ITEM_DEF/NODE_DEF bodies (manager serialize blob, zlib < 48 / zstd
>= 48, version quirks pv<=43 place_param2 + pv<51 image animation +
WearBarParams), TOCLIENT_ANNOUNCE_MEDIA (empty media set, correct
index/sha1/remote-media framing), TOSERVER_CLIENT_READY (real handler:
version info, state → Active, player-list init) and TOSERVER_REQUEST_MEDIA
(empty-media unknown-name recording).

## Quirk catalog (must preserve)

- `myfloor` rounds exact negative integers down by one.
- `myrand_range` clamped ±0.51·interval / ±60s in ABMs.
- Cavegen V6 exact RNG call ordering; treegen apple 10% band-check; quicktune int ±1 floor.
- Schematic: content_width==1 → param0>0x7F truncation (pre-v4 `>>1`); rotation swaps sx/sz.
- Vein ore `randval = next()/(RANDOM_RANGE/2)-1`.
- Dungeongen: dir_to_facedir stair quirks + 180° backward-stair rotation; diagonal trycount<10; `dungeon_count_from_noise` max(floor(noise),0); v6 ps(blockseed+4713) vs +70033.
- mg_biome vertical-blend band `rng.range(0, vertical_blend) >= y - max_pos.y`; exact-tie first-added; weight=0 guard.
- MapgenV7: NodeDefManager assigns mapgen_stone id 0 (tests compare v7.c_stone).
- voxalgo side-spill = 14 from adjacent sunlit columns.
- mapnode: content_width==1 quirks; deSerialize_pre22 (≤21) returns error.
- itemdef wire v6: pv≤43 place_param2 byte; ImageItemDef omits animation byte for pv<51.
- ItemStack legacy `MaterialItem(2)`/`node`/`tool` forms with v19 trans table.
- WearBarParams JSON accepts only hex `#RRGGBBAA`.
- SRP: NG-1024/2048/4096/8192 (g=2/2/5/13), SHA-256 only; A≡0 safety check.
- Chat: formatChatLine word-wrap/hanging-indent/force-split quirks; ChatPrompt history dedup.
- auth.lua requires `settings:default_privs` for create_auth.
- RemotePlayer serialize lives in database-files.cpp: Settings-style key-sorted lines, `position = (x,y,z)`, PlayerArgsEnd sentinel, then Inventory text.
- No conFlags/SET_PACKETS control type exists in this snapshot; PunchDamageAction does not exist in this tree; test_chat.cpp does not exist.

## Architecture decisions (locked)

- Rendering: backend-agnostic luanti-render core (mesh building, light baking, `RenderBackend` trait) with TWO backends: `vulkan` (ash) — **the standard/default** — and `opengl` (modern GL 3.3+ core implementing the same submission API, NOT a port of Irrlicht's scene-graph GL pipeline). Switch via `render_backend = vulkan | opengl` in minetest.conf at startup; runtime fallback if Vulkan device creation fails; in-game toggle later. Both compile in behind feature flags.

- Host-trait injection instead of direct deps (SaoScriptIface / ServerPacketHandlerEnv / ServerEnvironmentScript patterns).
- `BTreeMap` where upstream iterates unordered, for determinism.
- Mapgen modules compose over a `Mapgen` base without MapgenBasic (biomes/dust/ores stages separate).
- MapgenBasic: per-call style (explicit vm/ndef/biomegen/seed).
- Async engine: single-threaded deterministic worker, injected SimClock, function bytecode via string.dump.
- BTreeMap-ordered active-block/ABM iteration replaces upstream shuffles (documented).
- Client phase (later): modern retained-UI toolkit + formspec compat layer (parser in luanti-util compiles bracket syntax into the widget tree); main menu is the toolkit's first consumer.

## Acceptance

Upstream tests ported 1:1 into `crates/*/tests/`. Baseline target: beat the lost port's 78 suites / 559 tests.
`rust-anything` gates supplement where harnesses are cheap.

## Known omissions policy

Every omission is listed per-module here, never left as a stub: Windows/ZIP/FICLONE filesys, serverlist HTTP (USE_CURL-only), client keycode #if 0, Vulkan never executed (no GPU), SchematicManager, non-V6 mapgen dungeon/deco stages until wired.
