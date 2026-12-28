# Play-testing Rustanti

Two playable things exist today: the **dedicated server** (playable with the official
Luanti client) and the **rustanti-client** shell (headless-verified; windowed mode needs
a machine with a display/GPU).

## 1. Build

```sh
git clone https://github.com/raptor4mc/rustanti && cd rustanti
cargo build --release -p luanti-server -p luanti-client
```

Requires Rust 1.97+. For the windowed client also: `cargo build --release -p luanti-client --features winit`
(needs a display + Vulkan or OpenGL 3.3+ drivers; the code falls back Vulkan→OpenGL automatically).

## 2. Run the dedicated server

```sh
# needs a game dir; luanti-master in the repo is upstream source, a real game
# (e.g. devtest or minetest_game) must be provided:
cargo run --release -p luanti-server -- --world ./myworld --gameid devtest --port 31234
```

- `--world` is created (with `world.mt`) if missing; `--config` accepts a minetest.conf.
- Map DB, auth DB, player DB and mod storage are created per your settings
  (`files`/`sqlite3`/`dummy` backends).
- Mods: install them under `<world>/worldmods` or the game's `mods/`; they load with
  upstream mod.conf/depends semantics. Check `COMPAT_SCOREBOARD.md` in
  `crates/luanti-script/` for which `core.*` API surface is live vs recorded.

## 3. Join with the OFFICIAL Luanti client (the proven path)

1. Install Luanti from https://www.luanti.org (5.x).
2. Multiplayer → add server → address `127.0.0.1` (or the host's IP), port `31234`.
3. Register a name/password on first connect (SRP — implemented bit-exact).
4. You should get: definitions → world blocks (mapgen terrain) → inventory →
   dig/place with node callbacks → chat (`/help`, `/me`, `/privs`, …) → bans apply.

Known client-visible gaps (recorded at runtime, see `server.warnings`):
no media files served, custom mod formspecs don't pop, entity visuals are minimal,
`on_joinplayer` not dispatched yet.

## 4. Join with OUR client (development preview)

```sh
cargo run --release -p luanti-client --features winit -- \
  --connect 127.0.0.1:31234 --name <player> --password <pw>
```

- Windowed mode runs on your machine's GPU: Vulkan by default, OpenGL fallback,
  `render_backend = vulkan | opengl` in config.
- Renders received blocks through the real mesh pipeline with sky/fog, crosshair,
  8-slot hotbar; sends PlayerPos (movement input wired via upstream keybinds).
- Still flat-colored (no textures — Phase C4), no wield-item view model, HUD is minimal.
- Headless (no display): it still runs the full session and logs state — useful for
  protocol testing (`--help` for flags).

## 5. Tests / verification

```sh
cargo test --workspace          # 800+ tests
cargo clippy --workspace --all-targets
```

CI runs the same on every push. Render correctness is verified headlessly via
llvmpipe pixel readback (see `crates/luanti-render/screenshots/`).

## Where to continue

`PLAN.md` — phases C2 (toolkit), C3 (formspec compat layer), C4 (textures/lighting/HUD),
C5 (polish + parity). `README.md` — wave table + full client-compat gap list.
