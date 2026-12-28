# Continuation Plan — Rustanti

State at pause: server playable (official Luanti client can join), client mesh pipeline +
render backends execution-proven on CPU (llvmpipe), ~110k lines, 800+ tests. Remaining
budget: finish the client into a double-clickable game.

## Core architecture decision (locked, do not revisit)

**Two-layer engine: a modern native UI engine, with legacy formspec as a compatibility
layer ON TOP — not a replacement of one by the other.**

- Layer 1 — **Modern engine**: a retained-UI toolkit (elements, layout, focus, animation,
  theming) that is the *primary* engine. The main menu, settings, pause, inventory and
  HUD screens are written against it. It is prioritized: new features land here first.
- Layer 2 — **Formspec compat layer**: a renderer for the legacy formspec string format
  (parser already ported in `luanti-util::formspec`, byte-exact incl. the devtest
  round-trip) that *translates* formspec documents into modern-toolkit scene trees.
  Mods keep working unchanged; nothing is stripped from the old format.
- Upgrade path: the main menu can be rebuilt in the modern toolkit whenever time allows,
  while any mod using formspecs — however ancient — still renders identically. When a
  formspec element is translated, it maps onto the modern element set; elements with no
  modern equivalent get a faithful legacy-styled widget, so compat is never lossy.
- Server-side formspec *sending* (show_formspec → wire → client) stays protocol-exact;
  only the client rendering is layered.

## Phase C1 — Client shell (window + mainloop)

1. Windowing: winit-based window + surface provider injected into `RenderBackend`
   (the trait was designed for this — headless tests stay green).
2. Frame loop: fixed-step logic + present; wire `luanti-render` factory selection
   (`render_backend = vulkan | opengl`, runtime fallback — already implemented).
3. Client session: connect `luanti-net` to a real server, run the full login handshake
   (SRP is protocol-complete), spawn → receive definitions/media/blocks.
4. World view: feed received blocks through the mesh pipeline → backend draw path
   (the world-render wave proved this vertical slice; now it consumes wire data
   instead of local mapgen).
5. Camera + input: mouse look, WASD, keybind mapping from settings; PlayerPos send.
   **Exit criteria: walk around a real server's world in a window.**

## Phase C2 — Modern toolkit foundation

1. Retained scene tree: widgets (panel, label, button, text input, list, tabs, scroll
   container), layout (flow/anchor/grid), focus/keyboard nav, hit-testing.
2. Theming: theme file → colors/spacing/fonts (falls back to hardcoded defaults).
3. Render integration: widgets emit vertex/color batches through the same backend;
   text: initial bitmap font (matches upstream default look), TTF later.
4. First consumers, in order: pause menu → main menu (server list, world select,
   settings) → chat overlay. **Exit criteria: usable main menu that starts/joins a game.**

## Phase C3 — Formspec compat layer

1. FormspecDocument (from the ported parser) → toolkit scene tree translator, element
   by element: container nesting, list/inventory slots bound to real inventory state,
   field/textarea/dropdown/tabheader → modern widgets with legacy behaviors preserved
   (geom-"1" dropdown quirk, tabheader 5/7-part rules, style selector/state masks).
2. `Unknown{...}` elements (checkbox, label, textlist, table, hypertext, …) get
   faithful widgets — the parser already round-trips them byte-exact, so rendering
   catches up element-by-element without breaking anything.
3. Inventory screen: formspec-driven player inventory over the wire action path
   (server inventory sync is protocol-complete). **Exit criteria: craft from the devtest
   mod's formspecs; open/close via server show_formspec.**

## Phase C4 — Game feel

1. Textures: media pipeline (server media announce → request/bunches → image decode →
   texture atlas; backend create_texture exists). Until then: procedural checker/flat
   textures per node as a graceful default.
2. Smooth lighting (the mesh pipeline's documented deferred slice).
3. HUD: health/breath bars, hotbar/wielditem, crosshair; damage flash; hand rendering.
4. Entities: object meshes + movement interpolation (TOCLIENT_MOVE body done); punch
   visuals. Sound: OpenAL/alta client sound_play path.
5. Anticheat-side client extras: minimap, debug F3 screen.

## Phase C5 — Polish & parity

1. Backends: fix the Vulkan/GL color-shading divergence (sRGB normalization in the
   world path); texture format parity; performance passes (frustum culling, per-material
   draw sorting, mesh caching).
2. Remaining protocol gaps (tracked in COMPAT_SCOREBOARD.md): entity Lua property
   readback, on_joinplayer dispatch, ObjectRef method surface, CSM restriction flags,
   mod channels server-side.
3. CI: add a headless-render smoke job (llvmpipe renders + pixel asserts) so visual
   regressions fail the build.

## Standing rules (unchanged)

Porting rules in README apply: bit-exact quirks, no stubs, LGPL-2.1-or-later, one module
per upstream file, wire = big-endian, lib denies unwrap/expect. New rule for C2/C3: any
legacy behavior a mod can observe must survive the compat layer — when in doubt, keep
the old behavior and add the modern one alongside.

## Budget note

C1 is the smallest visible milestone (a walking-around window). C2.4's pause+main menu
is the first "feels like a game" moment. Estimate each phase in agent-waves at dispatch
time and bank budget between phases rather than running them back-to-back unattended.
