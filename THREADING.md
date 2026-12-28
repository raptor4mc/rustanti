# Multithreading & Performance Plan — Rustanti

Status: the engine is **deliberately single-threaded and deterministic** today. This
document is the design for adding concurrency WITHOUT breaking that determinism, the
protocol compatibility, or the phases planned in `PLAN.md`.

## Why single-threaded today (and why that was right)

- **Bit-exactness is the project's core promise.** Wire formats, mapgen noise, Lua
  callback order, and ABM scheduling must match upstream byte-for-byte. Real threads
  make order-of-execution nondeterministic, and every nondeterminism is a potential
  wire mismatch.
- **The test suite proves it**: 805 tests, many asserting exact bytes/vertices, run
  green on a 2-core box. A threaded engine would have made the rebuild-unverifiable.
- Upstream Luanti *is* threaded — but its visible behavior is still deterministic
  (the main loop is single-threaded; workers produce results that are merged at
  defined points). We replicate the same contract: **parallel where results merge at
  defined boundaries, never in the decision path.**

## The rendering threading question (Vulkan vs OpenGL)

The premise from the project discussions, made precise:

| | OpenGL (glow) | Vulkan (ash) |
|---|---|---|
| Submission model | One thread owns the context — every GL call must happen on (or be externally synced to) the context thread. Driver multithreads *internally* but the API is inherently single-threaded. | Explicit: submission is thread-safe by design. Command buffers are recorded on any thread and submitted to queues from one thread (or multiple, via `vkQueueSubmit` ownership rules). |
| Where parallelism lives for us | **Record-side only**: build vertex/index data, sort draw lists, fill staging buffers off-thread; upload+draw on the context thread. | **Record-side AND (later) multi-queue**: record per-block command buffers on a worker pool, one thread submits; async compute/transfer queues for uploads. |
| Fit with our `RenderBackend` trait | Same trait works: add a `record_frame(...)` split (data build → submit) so both backends share the off-thread path; GL just does its upload on the context thread inside `submit`. | Same; Vulkan additionally exposes a transfer queue for `upload_buffer` so texture/mesh streaming never blocks the frame. |

**Design rule (the "MAYBE it does not affect it later" guarantee):** the threading
lives *behind* the existing `RenderBackend` trait. Callers (renderer.rs, render_loop)
keep submitting frame data exactly as they do now. Phase order:

1. **Frame-data parallelism (backend-agnostic, helps both):** per-block vertex/index
   building and draw-list sorting move to a worker pool (`std::thread` + scoped
   chunks, or `rayon` behind a feature). The main thread merges results at the
   existing `render_loop::step` boundary. No trait change; tests stay deterministic
   because mesh building is a pure function of block data.
2. **Vulkan transfer queue:** `upload_buffer`/`create_texture` get an optional
   dedicated transfer queue (a `Capabilities` flag — already in the trait). GL keeps
   the synchronous path; the trait just reports what's available.
3. **Vulkan multi-threaded recording (optional, late):** per-block command buffers
   built on workers, submitted once. GL cannot do this — it must stay at step 1/2.
   Because step 1 already parallelized the *data*, both backends benefit equally;
   Vulkan just gains more headroom.

## Engine-side parallelism (after the client exists)

Priority order, mirroring upstream's actual thread usage:

| Work unit | Upstream thread | Our plan | Determinism guard |
|---|---|---|---|
| Block emerge (mapgen) | `EmergeManager` thread pool | Pool behind the existing `EmergeManager` API; requests enqueue identically, completed blocks apply on the main loop | Mapgen must stay seed-exact: workers take (seed, blockpos) and are pure → same output as today. Unit test: threaded vs single-threaded produce identical blocks. |
| Mesh generation | `MeshUpdateQueue` + worker threads | Same shape as render step 1 — the mesh pipeline is already a pure `MeshMakeData → buffers` function | Same identity test; already designed as a pure slice in C1 |
| Network send/receive | Connection threads | The `Transport` trait already isolates I/O; a reader thread behind `LoopbackEndpoint`/`UdpTransport` with the same packet-delivery order | Packet order is defined by upstream too (reliable channel seqnums enforce it) — reorder only *within* the window the protocol already tolerates |
| Lua / environment | single-threaded upstream too | **Never thread.** mlua state is not Send; upstream keeps the scripting main-loop-bound | n/a — this is upstream's own contract |

**Never threaded, permanently:** the Lua state, the main decision loop
(`Server::step`), anything whose result feeds a wire packet directly.

## What this unlocks (and what it doesn't)

- **Unlocks:** block streaming smoothness under load (the emerge→mesh→upload→draw
  pipeline stops stalling the frame), larger view distances, faster world load.
- **Doesn't unlock:** raw frame *rate* on screen — that is dominated by GPU work,
  which on a real GPU is already parallel internally. The win is *frame-time
  consistency* (no spikes when blocks arrive) and CPU headroom, plus headroom Vulkan
  exploits further via transfer queues.
- **Server binary:** emerges faster worlds and handles more clients; protocol output
  unchanged.

## Implementation order when budget allows

1. `THREADING.md` acceptance tests FIRST: a "threaded == single-threaded" identity
   test harness (mapgen blocks, mesh buffers, packet streams) so every later change
   is provably output-identical. This harness is cheap and prevents regressions forever.
2. Mesh-gen worker pool (client + server share the pure function) — biggest win,
   zero protocol risk.
3. Frame-data parallelism behind `RenderBackend` (step 1 above).
4. Emerge pool behind `EmergeManager`.
5. Vulkan transfer queue (needs a real GPU machine to validate — llvmpipe exposes
   queues but they're simulated).
6. Multi-queue recording (Vulkan-only, last, optional).

Rough cost guide from this project's history: steps 1–2 ≈ one 2-agent wave
(~200–250 credits); 3–4 ≈ one wave each; 5–6 need a GPU machine regardless of credits.
