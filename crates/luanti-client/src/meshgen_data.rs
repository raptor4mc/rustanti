// Mesh generation input data (upstream: src/client/mapblock_mesh.h
// MeshMakeData, plus the VoxelManipulator read access the generator needs,
// reified as a pure `NodeSource` trait so mesh generation can be tested
// headless without a Map/Client instance).
//
// SPDX-License-Identifier: LGPL-2.1-or-later

use std::collections::HashMap;

use luanti_map::irr_math::SColor;
use luanti_map::irr_math::V3f;
use luanti_map::mapblock::MapBlock;
use luanti_map::mapnode::{MapNode, CONTENT_IGNORE};
use luanti_map::nodedef::BS;
use luanti_util::numeric::MAP_BLOCKSIZE;
use luanti_map::irr_math::V3s16;

/// Pure data surface for neighbor reads. Mirrors
/// `VoxelManipulator::getNodeRefUnsafeCheckFlags` / `getNodeNoExNoEmerge`:
/// reads outside the available data return CONTENT_IGNORE.
pub trait NodeSource {
    fn get_node(&self, p: V3s16) -> MapNode;
}

/// Simple hash-backed source (used by tests and by `from_map_block`).
#[derive(Debug, Default)]
pub struct HashMapNodeSource {
    nodes: HashMap<V3s16, MapNode>,
}

impl HashMapNodeSource {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_node(&mut self, p: V3s16, n: MapNode) {
        self.nodes.insert(p, n);
    }

    pub fn get_node_opt(&self, p: V3s16) -> Option<MapNode> {
        self.nodes.get(&p).copied()
    }

    /// Copies one mapblock (all its nodes) into the source, addressed in
    /// absolute node coordinates.
    pub fn from_map_block(block: &MapBlock) -> Self {
        let mut src = HashMapNodeSource::new();
        let base = block.get_pos_relative();
        for x in 0..MAP_BLOCKSIZE {
            for y in 0..MAP_BLOCKSIZE {
                for z in 0..MAP_BLOCKSIZE {
                    let rel = V3s16::new(x, y, z);
                    let n = block.get_node_no_ex(rel);
                    src.set_node(base + rel, n);
                }
            }
        }
        src
    }
}

impl NodeSource for HashMapNodeSource {
    fn get_node(&self, p: V3s16) -> MapNode {
        self.nodes
            .get(&p)
            .copied()
            .unwrap_or_else(|| MapNode::from_content(CONTENT_IGNORE))
    }
}

/// Port of MeshMakeData, reduced to the content/mesh side (no Client, no
/// camera, no smooth-lighting gamma yet).
pub struct MeshMakeData<'a> {
    pub nodedef: &'a luanti_map::nodedef::NodeDefManager,
    /// Node read surface covering the block plus a margin of at least
    /// DATA_MARGIN nodes in every direction.
    pub source: &'a dyn NodeSource,
    /// Position of the block in block coordinates.
    pub blockpos: V3s16,
    /// Usually MAP_BLOCKSIZE.
    pub side_length: i16,
    /// Position (relative to blockpos * MAP_BLOCKSIZE) that shows a dig
    /// crack overlay; None when not digging.
    pub crack_pos_relative: Option<V3s16>,
    /// Plain lighting only: smooth lighting is a later slice. Keeping the
    /// flag documents the omission at every use site.
    pub smooth_lighting: bool,
    pub enable_waving_water: bool,
    pub enable_water_reflections: bool,
    /// Registered palettes by name (upstream: filled by the media layer).
    pub palettes: HashMap<String, Vec<SColor>>,
}

impl<'a> MeshMakeData<'a> {
    pub fn new(
        nodedef: &'a luanti_map::nodedef::NodeDefManager,
        source: &'a dyn NodeSource,
    ) -> Self {
        MeshMakeData {
            nodedef,
            source,
            blockpos: V3s16::new(0, 0, 0),
            side_length: MAP_BLOCKSIZE,
            crack_pos_relative: None,
            smooth_lighting: false,
            enable_waving_water: false,
            enable_water_reflections: false,
            palettes: HashMap::new(),
        }
    }

    /// Port of the assert in MapblockMeshGenerator::generate: the source must
    /// contain the block plus DATA_MARGIN in every direction. Returns false
    /// when reads would silently hit CONTENT_IGNORE inside the margin.
    pub fn has_margin(&self, margin: i16) -> bool {
        let base = V3s16::new(
            self.blockpos.x * MAP_BLOCKSIZE,
            self.blockpos.y * MAP_BLOCKSIZE,
            self.blockpos.z * MAP_BLOCKSIZE,
        );
        let s = self.side_length;
        // sample the 8 corners of the expanded range
        let corners = [
            V3s16::new(-margin, -margin, -margin),
            V3s16::new(s + margin, -margin, -margin),
            V3s16::new(-margin, s + margin, -margin),
            V3s16::new(s + margin, s + margin, -margin),
            V3s16::new(-margin, -margin, s + margin),
            V3s16::new(s + margin, -margin, s + margin),
            V3s16::new(-margin, s + margin, s + margin),
            V3s16::new(s + margin, s + margin, s + margin),
        ];
        corners.iter().all(|c| {
            let n = self.source.get_node(base + *c);
            n.get_content() != CONTENT_IGNORE
        })
    }
}

/// Port of intToFloat(p, BS) usage in mesh generation: node position to
/// floating point origin (p * BS).
pub fn node_origin(p: V3s16) -> V3f {
    V3f::new(p.x as f32 * BS, p.y as f32 * BS, p.z as f32 * BS)
}
