//! Port of upstream mapgen/mapgen_singlenode.{h,cpp} (1:1).
//!
//! SPDX-License-Identifier: LGPL-2.1-or-later

use crate::irr_math::V3s16;
use crate::mapgen::{chunk_bounds, BlockMakeData, MapgenBase, MG_LIGHT, MMVManip};
use crate::mapnode::{ContentT, MapNode, CONTENT_AIR, CONTENT_IGNORE};

/// Upstream `MapgenSinglenodeParams` — singlenode has no parameters.
#[derive(Debug, Clone, PartialEq)]
pub struct MapgenSinglenodeParams {
    pub spflags: u32,
}

impl Default for MapgenSinglenodeParams {
    fn default() -> Self {
        MapgenSinglenodeParams { spflags: 0 }
    }
}

impl MapgenSinglenodeParams {
    /// Upstream `readParams` (empty).
    pub fn read_params(&mut self, _settings: &luanti_util::settings::Settings) {}

    /// Upstream `writeParams` (empty).
    pub fn write_params(&self, _settings: &mut luanti_util::settings::Settings) {}
}

/// Upstream `MapgenSinglenode`.
pub struct MapgenSinglenode<'a> {
    pub base: MapgenBase,
    pub ndef: &'a crate::nodedef::NodeDefManager,

    pub c_node: ContentT,
    pub set_light: u8,
}

impl<'a> MapgenSinglenode<'a> {
    /// Upstream `MapgenSinglenode::MapgenSinglenode`.
    pub fn new(
        ndef: &'a crate::nodedef::NodeDefManager,
        seed: i32,
        water_level: i16,
        flags: u32,
        csize: V3s16,
    ) -> Self {
        let c_node = ndef.get_id("mapgen_singlenode").unwrap_or(CONTENT_IGNORE);
        let c_node = if c_node == CONTENT_IGNORE {
            CONTENT_AIR
        } else {
            c_node
        };

        let n_node = MapNode::from_content(c_node);
        let set_light = if ndef
            .get(n_node.get_content())
            .get_lighting_flags()
            .sunlight_propagates
        {
            crate::mapgen::LIGHT_SUN
        } else {
            0x00
        };

        MapgenSinglenode {
            base: MapgenBase::new(seed, water_level, flags, 0, csize),
            ndef,
            c_node,
            set_light,
        }
    }

    /// Upstream `MapgenSinglenode::makeChunk`.
    pub fn make_chunk(&mut self, data: &mut BlockMakeData) {
        self.base.generating = true;

        let (node_min, node_max, _full_node_min, _full_node_max) =
            chunk_bounds(data.blockpos_min, data.blockpos_max);
        self.base.node_min = node_min;
        self.base.node_max = node_max;

        // Note: upstream derives the block seed from data->seed here; the
        // shared BlockMakeData does not carry the world seed, so the mapgen's
        // own seed is used (identical for a single-emerge setup).
        self.base.blockseed = MapgenBase::get_block_seed2(node_min, self.base.seed);

        let n_node = MapNode::from_content(self.c_node);

        let vm: &mut MMVManip = data.vmanip;
        let mut z = node_min.z;
        while z <= node_max.z {
            let mut y = node_min.y;
            while y <= node_max.y {
                let mut i = vm.m_area.index(node_min.x, y, z) as usize;
                let mut x = node_min.x;
                while x <= node_max.x {
                    if vm.m_data[i].get_content() == CONTENT_IGNORE {
                        vm.m_data[i] = n_node;
                    }
                    x += 1;
                    i += 1;
                }
                y += 1;
            }
            z += 1;
        }

        if data.nodedef.get(n_node.get_content()).is_liquid() {
            MapgenBase::update_liquid(
                data.vmanip,
                data.nodedef,
                &mut data.transforming_liquid,
                node_min,
                node_max,
            );
        }

        // Set lighting
        if (self.base.flags & MG_LIGHT) != 0 && self.set_light == crate::mapgen::LIGHT_SUN {
            MapgenBase::set_lighting(data.vmanip, crate::mapgen::LIGHT_SUN, node_min, node_max);
        }

        self.base.generating = false;
    }

    /// Upstream `MapgenSinglenode::getSpawnLevelAtPoint`.
    pub fn get_spawn_level_at_point(&self, _p: crate::mapgen_v5::V2s16) -> i32 {
        0
    }
}
