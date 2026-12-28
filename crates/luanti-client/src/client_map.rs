// Data-level port of the client map block-mesh bookkeeping
// (upstream: src/client/clientmap.{h,cpp}, src/client/meshgen/mesh_update_queue).
//
// This is data-only: no rendering, no scene nodes. What is ported here:
// * MapDrawControl (wanted range / noclip / wireframe flags)
// * MapViewFov — camera view bookkeeping (position, direction, fov) and the
//   getBlocksInViewRange block-bounds computation
// * MeshUpdateQueue — priority queue of blocks needing mesh regeneration
//   (enqueue/dequeue/contains/clear), port of the upstream MeshUpdateQueue
//   reduced to its data plane
// * ClientMap — which blocks have meshes, dirty flags on node modify, and
//   the replenish flow that feeds the update queue from dirty blocks in the
//   view range. Rendering (renderMap etc.) lives in luanti-render.
//
// SPDX-License-Identifier: LGPL-2.1-or-later

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use luanti_map::irr_math::{V3f, V3s16, V3s32};
use luanti_util::numeric::MAP_BLOCKSIZE;

/// Port of MapDrawControl (upstream src/client/clientmap.h).
#[derive(Debug, Clone, Copy)]
pub struct MapDrawControl {
    /// Wanted drawing range
    pub wanted_range: f32,
    /// Overrides limits by drawing everything
    pub range_all: bool,
    /// Allow rendering out of bounds
    pub allow_noclip: bool,
    /// show a wire frame for debugging
    pub show_wireframe: bool,
}

impl Default for MapDrawControl {
    fn default() -> Self {
        MapDrawControl {
            wanted_range: 0.0,
            range_all: false,
            allow_noclip: false,
            show_wireframe: false,
        }
    }
}

/// Camera view bookkeeping consumed by the draw-list update flow
/// (upstream: the updateCamera() parameters of ClientMap plus
/// getCameraFov()). Data-level replacement for MapViewFOV.
#[derive(Debug, Clone, Copy)]
pub struct MapViewFov {
    pub camera_position: V3f,
    pub camera_direction: V3f,
    /// Camera field of view in radians (upstream m_camera_fov, default M_PI).
    pub camera_fov: f32,
    pub camera_offset: V3s16,
}

impl Default for MapViewFov {
    fn default() -> Self {
        MapViewFov {
            camera_position: V3f::new(0.0, 0.0, 0.0),
            camera_direction: V3f::new(0.0, 0.0, 1.0),
            camera_fov: std::f32::consts::PI,
            camera_offset: V3s16::new(0, 0, 0),
        }
    }
}

impl MapViewFov {
    /// Port of ClientMap::getBlocksInViewRange: returns the inclusive block
    /// position range that may contain blocks visible in view.
    pub fn get_blocks_in_view_range(
        &self,
        control: &MapDrawControl,
        cam_pos_nodes: V3s16,
        range: f32,
    ) -> (V3s16, V3s16) {
        let mut range = range;
        if range <= 0.0 {
            range = control.wanted_range;
        }

        let box_nodes_d = V3s16::new(range as i16, range as i16, range as i16);
        // Define p_nodes_min/max as v3s32 because 'cam_pos_nodes -/+ box_nodes_d'
        // can exceed the range of v3s16 when a large view range is used near
        // the world edges.
        let p_nodes_min = V3s32::new(
            cam_pos_nodes.x as i32 - box_nodes_d.x as i32,
            cam_pos_nodes.y as i32 - box_nodes_d.y as i32,
            cam_pos_nodes.z as i32 - box_nodes_d.z as i32,
        );
        let p_nodes_max = V3s32::new(
            cam_pos_nodes.x as i32 + box_nodes_d.x as i32,
            cam_pos_nodes.y as i32 + box_nodes_d.y as i32,
            cam_pos_nodes.z as i32 + box_nodes_d.z as i32,
        );

        // Take a fair amount as we will be dropping more out later
        // Umm... these additions are a bit strange but they are needed.
        (
            V3s16::new(
                (p_nodes_min.x / MAP_BLOCKSIZE as i32 - 3) as i16,
                (p_nodes_min.y / MAP_BLOCKSIZE as i32 - 3) as i16,
                (p_nodes_min.z / MAP_BLOCKSIZE as i32 - 3) as i16,
            ),
            V3s16::new(
                (p_nodes_max.x / MAP_BLOCKSIZE as i32 + 1) as i16,
                (p_nodes_max.y / MAP_BLOCKSIZE as i32 + 1) as i16,
                (p_nodes_max.z / MAP_BLOCKSIZE as i32 + 1) as i16,
            ),
        )
    }
}

/// Priority used by MeshUpdateQueue. Lower value = dequeued first
/// (upstream: std::map with priority key, sorted ascending).
pub type MeshUpdatePriority = i32;

/// Port of the mesh update queue (upstream: src/client/mesh_update_queue
/// / meshgen queue): tracks blocks that need mesh regeneration, with
/// priority. Data-plane only: no worker threads, no mesh data payloads.
#[derive(Debug, Default)]
pub struct MeshUpdateQueue {
    /// Ordered by (priority, block position) — ascending dequeue order.
    queue: BTreeMap<(MeshUpdatePriority, V3s16), MeshUpdateFlags>,
    /// Fast membership check.
    queued: HashSet<V3s16>,
}

/// Update-request flags (upstream: UpdateMode / crack / dirty hints).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MeshUpdateFlags {
    /// Regenerate even if a mesh already exists.
    pub redraw: bool,
}

impl MeshUpdateQueue {
    pub fn new() -> Self {
        Self::default()
    }

    /// Port of enqueueBlock: adds the block if not already queued; if already
    /// queued, keeps the earlier (lower) priority position.
    pub fn enqueue(&mut self, blockpos: V3s16, priority: MeshUpdatePriority, flags: MeshUpdateFlags) {
        if self.queued.contains(&blockpos) {
            // Already queued: do not duplicate (upstream keeps the existing
            // entry; priorities there are per-entry constants).
            return;
        }
        self.queued.insert(blockpos);
        self.queue.insert((priority, blockpos), flags);
    }

    /// Port of popEntry: removes and returns the next (lowest priority key)
    /// block update, or None when the queue is empty.
    pub fn dequeue(&mut self) -> Option<(V3s16, MeshUpdatePriority, MeshUpdateFlags)> {
        let key = *self.queue.keys().next()?;
        let flags = self.queue.remove(&key)?;
        self.queued.remove(&key.1);
        Some((key.1, key.0, flags))
    }

    /// True if the block position is currently queued.
    pub fn contains(&self, blockpos: &V3s16) -> bool {
        self.queued.contains(blockpos)
    }

    pub fn len(&self) -> usize {
        self.queue.len()
    }

    pub fn is_empty(&self) -> bool {
        self.queue.is_empty()
    }

    pub fn clear(&mut self) {
        self.queue.clear();
        self.queued.clear();
    }
}

/// Per-block mesh bookkeeping entry (upstream: MapBlock::mesh_* state and
/// ClientMap's drawlist membership, reduced to data).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BlockMeshState {
    /// A mesh has been generated for this block.
    pub has_mesh: bool,
    /// The block's node data changed since the mesh was generated; the mesh
    /// is stale and must be regenerated (upstream: mesh dirty flag +
    /// invalidateMapBlockMesh).
    pub dirty: bool,
}

/// Data-level ClientMap: the block-mesh bookkeeping half of upstream
/// ClientMap. Owns mesh state per block, marks blocks (and border
/// neighbors) dirty on node modification, and implements the replenish
/// flow `update_draw_list` uses: find blocks in view range, enqueue missing
/// / dirty blocks into the MeshUpdateQueue, and produce the distance-sorted
/// list of blocks that currently have meshes (upstream: getBlocksWithMeshes).
#[derive(Debug, Default)]
pub struct ClientMap {
    pub control: MapDrawControl,
    pub view: MapViewFov,
    mesh_state: HashMap<V3s16, BlockMeshState>,
    dirty: BTreeSet<V3s16>,
}

impl ClientMap {
    pub fn new(control: MapDrawControl) -> Self {
        ClientMap {
            control,
            view: MapViewFov::default(),
            mesh_state: HashMap::new(),
            dirty: BTreeSet::new(),
        }
    }

    pub fn update_camera(&mut self, view: MapViewFov) {
        self.view = view;
    }

    /// Mesh state of a block, if any is tracked.
    pub fn get_block_mesh_state(&self, blockpos: &V3s16) -> Option<&BlockMeshState> {
        self.mesh_state.get(blockpos)
    }

    /// Records that a block now has a (fresh) mesh.
    pub fn set_block_mesh(&mut self, blockpos: V3s16) {
        self.mesh_state.insert(
            blockpos,
            BlockMeshState {
                has_mesh: true,
                dirty: false,
            },
        );
        self.dirty.remove(&blockpos);
    }

    /// Records that a block has no mesh (e.g. it was unloaded).
    pub fn remove_block_mesh(&mut self, blockpos: &V3s16) {
        self.mesh_state.remove(blockpos);
        self.dirty.remove(blockpos);
    }

    /// Port of the node-modified path (upstream: Client receives a
    /// MapEditEvent; the block and, when the node sits on a block border,
    /// the adjacent blocks are marked for mesh update). Returns the list of
    /// block positions marked dirty.
    pub fn on_node_modified(&mut self, node_pos: V3s16) -> Vec<V3s16> {
        let block = luanti_map::mapblock::get_node_block_pos(node_pos);
        let rel = V3s16::new(
            node_pos.x - block.x * MAP_BLOCKSIZE,
            node_pos.y - block.y * MAP_BLOCKSIZE,
            node_pos.z - block.z * MAP_BLOCKSIZE,
        );
        let mut blocks = vec![block];
        // A node on a block border affects the neighboring block's mesh too.
        if rel.x == 0 {
            blocks.push(V3s16::new(block.x - 1, block.y, block.z));
        }
        if rel.x == MAP_BLOCKSIZE - 1 {
            blocks.push(V3s16::new(block.x + 1, block.y, block.z));
        }
        if rel.y == 0 {
            blocks.push(V3s16::new(block.x, block.y - 1, block.z));
        }
        if rel.y == MAP_BLOCKSIZE - 1 {
            blocks.push(V3s16::new(block.x, block.y + 1, block.z));
        }
        if rel.z == 0 {
            blocks.push(V3s16::new(block.x, block.y, block.z - 1));
        }
        if rel.z == MAP_BLOCKSIZE - 1 {
            blocks.push(V3s16::new(block.x, block.y, block.z + 1));
        }
        for b in &blocks {
            self.mark_dirty(*b);
        }
        blocks
    }

    /// Marks a block's mesh stale.
    pub fn mark_dirty(&mut self, blockpos: V3s16) {
        let entry = self.mesh_state.entry(blockpos).or_default();
        entry.dirty = true;
        self.dirty.insert(blockpos);
    }

    pub fn dirty_blocks(&self) -> impl Iterator<Item = &V3s16> {
        self.dirty.iter()
    }

    /// Port of the draw-list replenish flow: walks the blocks in the view
    /// range, enqueues dirty blocks (and blocks without meshes, if they
    /// exist at all — tracked here via `known_blocks`) into the update
    /// queue, and returns the distance-sorted list of block positions that
    /// have meshes and are not dirty (upstream: getBlocksWithMeshes +
    /// m_drawlist ordering, distance descending from camera block).
    pub fn replenish(
        &mut self,
        queue: &mut MeshUpdateQueue,
        known_blocks: &[V3s16],
        priority_for_missing: MeshUpdatePriority,
        priority_for_dirty: MeshUpdatePriority,
    ) -> Vec<V3s16> {
        let cam_pos_nodes = V3s16::new(
            (self.view.camera_position.x / luanti_map::nodedef::BS).floor() as i16,
            (self.view.camera_position.y / luanti_map::nodedef::BS).floor() as i16,
            (self.view.camera_position.z / luanti_map::nodedef::BS).floor() as i16,
        );
        let (blocks_min, blocks_max) = self
            .view
            .get_blocks_in_view_range(&self.control, cam_pos_nodes, -1.0);

        for blockpos in known_blocks {
            if !in_range(blockpos, &blocks_min, &blocks_max) {
                continue;
            }
            let state = self.mesh_state.get(blockpos).copied();
            match state {
                Some(state) if state.has_mesh && !state.dirty => {}
                Some(state) if state.has_mesh && state.dirty => {
                    queue.enqueue(*blockpos, priority_for_dirty, MeshUpdateFlags { redraw: true });
                }
                _ => {
                    queue.enqueue(*blockpos, priority_for_missing, MeshUpdateFlags { redraw: true });
                }
            }
        }

        // Blocks with fresh meshes, sorted by distance to the camera block,
        // farthest first (upstream MapBlockComparer: distance descending).
        let mut with_meshes: Vec<V3s16> = self
            .mesh_state
            .iter()
            .filter(|(_, s)| s.has_mesh && !s.dirty)
            .map(|(p, _)| *p)
            .collect();
        with_meshes.sort_by(|a, b| {
            let da = dist_sq(a, &cam_pos_nodes);
            let db = dist_sq(b, &cam_pos_nodes);
            db.cmp(&da).then(b.cmp(a))
        });
        with_meshes
    }
}

fn in_range(p: &V3s16, min: &V3s16, max: &V3s16) -> bool {
    p.x >= min.x && p.x <= max.x && p.y >= min.y && p.y <= max.y && p.z >= min.z && p.z <= max.z
}

fn dist_sq(a: &V3s16, b: &V3s16) -> i64 {
    let dx = (a.x - b.x) as i64;
    let dy = (a.y - b.y) as i64;
    let dz = (a.z - b.z) as i64;
    dx * dx + dy * dy + dz * dz
}
