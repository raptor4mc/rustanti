# luanti-server — Wave 7

Rust port of the Luanti dedicated-server assembly (`src/server.{h,cpp}`,
`src/main.cpp` dedicated branch, the server-relevant slice of
`defaultsettings.cpp`). Assembles `luanti-net` (MTP + TOSERVER handlers +
SRP login), `luanti-script` (builtin boot `INIT=game`, mod loading, async
engine) and `luanti-map` (map/database, ServerEnvironment, auth/player
databases, ShutdownState) into one launchable binary.

## What works end-to-end

- `luanti-server --world <dir> [--config C] [--port P] [--gameid ID]`:
  creates the world dir + default `world.mt` when missing, binds a real
  UDP socket (`std::net::UdpSocket` behind the same `Transport` surface
  the loopback harness uses) and runs the step-driven main loop
  (connection receive → packet dispatch → Lua globalsteps →
  `ServerEnvironment::step` (ABMs/LBM/timers/active blocks) → async
  engine → shutdown tick), shutting down cleanly on SIGINT/SIGTERM.
- Full startup: builtin boot, `ServerModManager` mod load (game mods,
  world mods, world.mt addons) into the real ItemDef/NodeDef/CraftDef
  managers, `core.get_content_id` / `get_name_from_content_id` over the
  same registries, mod storage files backend, async job engine.
- Client login through the real handler port: `TOSERVER_INIT` →
  `TOCLIENT_HELLO` (auth mechanism negotiation) → SRP-6a
  (`TOSERVER_SRP_BYTES_A/M`, FIRST_SRP registration, legacy passwords,
  wrong-password denial via `TOCLIENT_ACCESS_DENIED`) →
  `TOCLIENT_AUTH_ACCEPT` → `TOSERVER_INIT2` → `DefinitionsSent`.
- Auth database (files/sqlite3 `auth.txt`/`auth.sqlite`) with
  `default_privs`, player database (files/sqlite3) with save on
  disconnect/shutdown, chat broadcast (`TOCLIENT_CHAT_MESSAGE`),
  shutdown countdown announcements (`ShutdownState` port).

## Documented upstream omissions (recorded at runtime via
`Server::unported` / warnings)

Real-game smoke note: the shipped `devtest` game boots through
`util_commands` and `modchannels` (`core.is_singleplayer` returns false
and mod-channel joins are recording no-ops); the `unittests` game mod
still needs more engine surface (mapgen script API etc.) and stops mod
loading there — same scoreboard as `luanti-script`'s stub list.

- **Outgoing wire formats**: `TOCLIENT_ITEM_DEF`, `TOCLIENT_NODE_DEF`,
  `TOCLIENT_ANNOUNCE_MEDIA`, `TOCLIENT_MOVE`, `TOCLIENT_TIME_OF_DAY`,
  `TOCLIENT_CSM_RESTRICTION_FLAGS`, `TOCLIENT_ADD_NODE`,
  `TOCLIENT_MOVE_PLAYER`, `TOCLIENT_INVENTORY`,
  `TOCLIENT_ACCEPT_SUDO_MODE`/`DENY_SUDO_MODE` — the client-visible
  definition/media/map streaming after `Init2` is not sent.
- **`ClientReady`** (`TOSERVER_CLIENT_READY`) is a parse-only stub in
  `luanti-net`, so a real client stalls at `DefinitionsSent` and never
  reaches `Active` gameplay. Everything up to that point is byte-exact.
- **Inventory actions over the wire** (`TOSERVER_INVENTORY_ACTION`) are
  parsed but not applied (no `InventoryManager` server side yet).
- **Interact**: node/item Lua callbacks (`on_punch`, `on_dig`,
  `item_OnPlace/Use/...`), entity punch/right-click and the dig
  anticheat are recorded, not executed; the emerge queue is not wired
  to client block streaming.
- **Chat commands** (`/give` etc.): no chatcommand registry.
- **Script callbacks not wired**: `on_prejoinplayer`, `on_authplayer`,
  `on_cheat`, player hpchange/joinplayer/leaveplayer dispatch.
- **Ban module** (`ban.{h,cpp}`) absent: `deny_if_banned` is always
  false.
- **Movement anticheat** (`checkMovementCheat`) returns false.
- **Mod storage backend** `sqlite3` falls back to `files` (warning).
- **Server list / admin announcements**, Prometheus, rollback, mod
  channels: absent.
- `swap_node` shares `Map::set_node` (no separate no-light-update path);
  the ported `Map` has a single write path.
- Lua entity scripting (`luaentity_*` hooks) records only — the entity
  API wave is later.

## Tests

`cargo test -p luanti-server` (8 tests): config/args/defaults, world
setup, server boot + registry counts after mod load, FIRST_SRP login
over the loopback harness (INIT→Hello→AuthAccept→Init2, chat broadcast,
globalstep firing, player persistence), existing-SRP + wrong-password
denial, shutdown state transitions, uptime accumulation.
