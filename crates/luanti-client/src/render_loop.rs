// Minimal client mainloop shape: step(client_state) → mesh uploads →
// draws → present. Pure and headless-testable: no windowing, no threads;
// the caller supplies meshing (BlockMesher) and frustum culling
// (renderer::BlockCuller — C1a's camera slice plugs its frustum there).
//
// Upstream analogue: Client::step + the renderMap half of the frame loop,
// reduced to the data/submission plane.
//
// SPDX-License-Identifier: LGPL-2.1-or-later

use luanti_map::irr_math::V3s16;

use crate::client_map::{ClientMap, MeshUpdateQueue};
use crate::renderer::{
    BlockCuller, BlockGpuMesh, ClientRenderer, FrameParams, HOTBAR_SLOTS,
};

/// Meshing callback: turns a queued block position into GPU-ready geometry.
/// Implemented by the session slice (C1a) over the real map store; tests
/// implement it over generated terrain. Returning None means "no geometry
/// for this block" (all-air) — the block is marked meshed and skipped.
pub trait BlockMesher {
    fn mesh_block(&mut self, blockpos: V3s16) -> Option<BlockGpuMesh>;
}

use luanti_render::backend::RenderError;

/// Per-step statistics (what the step actually did — test/overlay fodder).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StepStats {
    /// Blocks meshed + uploaded this step.
    pub meshed_blocks: usize,
    /// Blocks drawn (frustum-visible cache entries) this step.
    pub drawn_blocks: usize,
    /// HUD quads submitted (crosshair arms + slot outline/inner pairs).
    pub hud_quads: usize,
}

/// The whole client render state: map bookkeeping + mesh queue + renderer
/// + frame parameters. C1a's binary owns one of these and calls
///
/// [`step`] each frame.
pub struct ClientState {
    pub map: ClientMap,
    pub queue: MeshUpdateQueue,
    /// Loaded block positions fed to the replenish flow (upstream: the
    /// connected range's MapBlocks).
    pub known_blocks: Vec<V3s16>,
    pub renderer: ClientRenderer,
    /// Frame parameters updated by the camera/session slice each step.
    pub frame: FrameParams,
}

impl ClientState {
    pub fn new(map: ClientMap, renderer: ClientRenderer) -> ClientState {
        ClientState {
            map,
            queue: MeshUpdateQueue::new(),
            known_blocks: Vec::new(),
            renderer,
            frame: FrameParams::default(),
        }
    }

    /// Marks a block as unloaded: drops it from the known list, the mesh
    /// bookkeeping and the GPU buffer cache (upstream: MapBlock removed →
    /// mesh freed).
    pub fn unload_block(&mut self, blockpos: V3s16) {
        self.known_blocks.retain(|p| *p != blockpos);
        self.map.remove_block_mesh(&blockpos);
        self.renderer.evict_block(blockpos);
    }
}

/// One mainloop step: replenish the mesh queue from dirty/missing blocks,
/// drain up to `max_meshes_per_step` entries through the mesher, upload the
/// results, draw the frame (sky clear → per-block world draws → HUD), and
/// present. Returns what happened.
pub fn step(
    state: &mut ClientState,
    mesher: &mut dyn BlockMesher,
    culler: &dyn BlockCuller,
    max_meshes_per_step: usize,
) -> Result<StepStats, RenderError> {
    let mut stats = StepStats::default();

    // Replenish: enqueue dirty/missing blocks in view, get the drawable list.
    let _draw_list = state
        .map
        .replenish(&mut state.queue, &state.known_blocks, 0, 1);

    // Drain the queue (bounded) and upload the fresh meshes.
    let mut meshed = 0usize;
    while meshed < max_meshes_per_step {
        let Some((blockpos, _priority, _flags)) = state.queue.dequeue() else {
            break;
        };
        if let Some(mesh) = mesher.mesh_block(blockpos) {
            if !mesh.is_empty() {
                // Block AABB in world node*BS units (bounds are only used
                // for the culling hookup; BS scaling lives with the caller's
                // mesher, which produced world-space vertices).
                let bs = luanti_map::nodedef::BS;
                let bmin = [
                    blockpos.x as f32 * luanti_util::numeric::MAP_BLOCKSIZE as f32 * bs,
                    blockpos.y as f32 * luanti_util::numeric::MAP_BLOCKSIZE as f32 * bs,
                    blockpos.z as f32 * luanti_util::numeric::MAP_BLOCKSIZE as f32 * bs,
                ];
                let bs_size = luanti_util::numeric::MAP_BLOCKSIZE as f32 * bs;
                let bmax = [
                    bmin[0] + bs_size,
                    bmin[1] + bs_size,
                    bmin[2] + bs_size,
                ];
                state.renderer.upload_block(blockpos, &mesh, bmin, bmax)?;
            }
        }
        state.map.set_block_mesh(blockpos);
        meshed += 1;
    }
    stats.meshed_blocks = meshed;

    // Sky clear → per-block draws → HUD overlay → present.
    stats.drawn_blocks = state.renderer.draw_frame(&state.frame, culler)?;
    let hud_quads = 2 + HOTBAR_SLOTS * 2; // crosshair arms + outline/inner pairs
    stats.hud_quads = hud_quads;
    Ok(stats)
}
