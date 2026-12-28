# Changelog — Rustanti

All milestones from the December 2026 rebuild sprint. Every count is from verified
runs (`cargo test --workspace` + clippy). Commits referenced by short SHA on `main`.

## v0.1-client-shell (current)

**805 tests · 0 failures · clippy clean · ~110k lines**

- **Client shell (Phase C1)**: `rustanti-client` binary — full session (SRP register +
  login over real UDP vs the real server), block/inventory/chat application,
  PlayerPos with wire-exact scaling, camera with frustum culling, upstream keybind
  parsing, renderer bridge with per-block GPU mesh cache, sky/fog, crosshair + hotbar
  HUD, join-and-render loop. Winit window behind a feature (opens on GPU machines).
- **CPU-render proof**: Vulkan (llvmpipe, Vulkan 1.4) and OpenGL (Mesa, EGL
  surfaceless, GL 4.5) backends executing with pixel-readback tests; world-render
  slice (mapgen → mesh → both backends → screenshot); `gallery.html` +
  `stats.html` artifacts. `THREADING.md` multithreading plan (backend-agnostic,
  determinism-guarded).
- **Polish**: `on_joinplayer` callback dispatch (+ `core_auth` install-order fix,
  player HP seed fix), `core.get_server_status`, HUD vertex-buffer cache,
  `/status` wire test, clippy nit cleanup.

## v0.1-server-playable

**750 tests** — the dedicated server a real official Luanti client can join and play.

- **Wave 7**: `luanti-server` crate — Server assembly, config/world setup, UDP main
  loop + SIGINT, ClientInterface state machine, player/session layer, full loopback
  e2e (SRP login → INGAME → block → chat → shutdown). Fixed a server-crash bug
  (PlayerPos after login overwrote the attached SAO).
- **Wave 8**: client-playable server — byte-exact TOCLIENT_ITEMDEF/NODEDEF bodies
  (pv≤43/pv<51 quirks), ANNOUNCE_MEDIA, CLIENT_READY, block streaming via the emerge
  queue, inventory actions over the wire (Move/Stack/Drop/Craft), interact
  (dig/place + NoCheatDig + LagPool + node callbacks), chat commands, real
  `on_dignode` fix (callback args were silently nil).
- **Wave 9**: real ObjectRef class, entity punch/right-click callbacks, ban module +
  `/ban`/`/unban`/`/ipban` with deny-on-reconnect, MTP signed-window fix, empty
  ban-kick message fix.

## v0.1-engine (earlier waves)

- **Waves 1–4** (123 → 377 tests): luanti-irr (matrix4/quaternion, golden xorshift
  tests), luanti-util (noise, settings, serialize), map storage (mapblock v20–v29
  byte-exact incl. zstd, DB backends), net core (Connection/MTP, BE arbitration fix),
  Lua base (mlua boots unmodified builtin/), SAO stack, mapgen family
  (v5/v6/v7/valleys/fractal/singlenode, caves/ores/deco/schematics/dungeons),
  blockmodifier/LBM, emerge, player/auth DBs.
- **Wave 5** (465): env node API + VoxelManip (z-major, NO_DATA→IGNORE), inventory
  Lua surface, SRP-6a proven bit-exact vs compiled upstream C, async engine
  (`unpack` shim), l_server/privs/ShutdownState.
- **Wave 6** (606): TOCLIENT_* parse side, full chat module (62 tests), mod loading
  (topological deps, verbatim ModError strings) + mod storage, formspec parser
  (byte-exact devtest round-trip), COMPAT_SCOREBOARD.

## v0.0-foundations

- Workspace skeleton on persistent `/root` (after the /tmp wipe destroyed the first
  77k-line attempt), git from commit #1, CI workflow, README spec with the locked
  decisions (BE wire, dual render backend, dual UI engine).
