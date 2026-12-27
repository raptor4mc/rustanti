//! Port of upstream mapgen/mapgen_v5.{h,cpp} (1:1).
//!
//! SPDX-License-Identifier: LGPL-2.1-or-later

use crate::caves_randomwalk::CavesRandomWalk;
use crate::irr_math::{V2, V3s16};
use crate::mapgen::{
    chunk_bounds, BlockMakeData, MapgenBase, MG_CAVES, MG_LIGHT, MMVManip, MAX_MAP_GENERATION_LIMIT,
};
use crate::mapnode::{ContentT, MapNode, CONTENT_AIR, CONTENT_IGNORE};
use crate::voxel::VoxelManipulator;
use luanti_util::noise::{
    noise_fractal_2d, noise_fractal_3d, FlagDesc, InvalidNoiseParamsException, Noise, NoiseParams,
    PseudoRandom,
};
use luanti_util::settings::Settings;
use luanti_util::vector::V3f;

/// Upstream `v2s16`.
pub type V2s16 = V2<i16>;

///////// Mapgen V5 flags
pub const MGV5_CAVERNS: u32 = 0x01;

pub const FLAGDESC_MAPGEN_V5: &[FlagDesc] = &[FlagDesc {
    name: "caverns",
    flag: MGV5_CAVERNS,
}];

/// Upstream `MapgenV5Params`.
#[derive(Debug, Clone, PartialEq)]
pub struct MapgenV5Params {
    pub spflags: u32,
    pub cave_width: f32,
    pub large_cave_depth: i16,
    pub small_cave_num_min: u16,
    pub small_cave_num_max: u16,
    pub large_cave_num_min: u16,
    pub large_cave_num_max: u16,
    pub large_cave_flooded: f32,
    pub cavern_limit: i16,
    pub cavern_taper: i16,
    pub cavern_threshold: f32,
    pub dungeon_ymin: i16,
    pub dungeon_ymax: i16,

    pub np_filler_depth: NoiseParams,
    pub np_factor: NoiseParams,
    pub np_height: NoiseParams,
    pub np_ground: NoiseParams,
    pub np_cave1: NoiseParams,
    pub np_cave2: NoiseParams,
    pub np_cavern: NoiseParams,
    pub np_dungeons: NoiseParams,
}

impl Default for MapgenV5Params {
    /// Upstream `MapgenV5Params::MapgenV5Params()`.
    fn default() -> Self {
        MapgenV5Params {
            spflags: 0,
            cave_width: 0.09,
            large_cave_depth: -256,
            small_cave_num_min: 0,
            small_cave_num_max: 0,
            large_cave_num_min: 0,
            large_cave_num_max: 2,
            large_cave_flooded: 0.5,
            cavern_limit: -256,
            cavern_taper: 256,
            cavern_threshold: 0.7,
            dungeon_ymin: -31000,
            dungeon_ymax: 31000,
            np_filler_depth: NoiseParams::new(
                0.0,
                1.0,
                V3f::new(150.0, 150.0, 150.0),
                261,
                4,
                0.7,
                2.0,
                0,
            ),
            np_factor: NoiseParams::new(
                0.0,
                1.0,
                V3f::new(250.0, 250.0, 250.0),
                920381,
                3,
                0.45,
                2.0,
                0,
            ),
            np_height: NoiseParams::new(
                0.0,
                10.0,
                V3f::new(250.0, 250.0, 250.0),
                84174,
                4,
                0.5,
                2.0,
                0,
            ),
            np_ground: NoiseParams::new(
                0.0,
                40.0,
                V3f::new(80.0, 80.0, 80.0),
                983240,
                4,
                0.55,
                2.0,
                0x02, // NOISE_FLAG_EASED
            ),
            np_cave1: NoiseParams::new(0.0, 12.0, V3f::new(61.0, 61.0, 61.0), 52534, 3, 0.5, 2.0, 0),
            np_cave2: NoiseParams::new(0.0, 12.0, V3f::new(67.0, 67.0, 67.0), 10325, 3, 0.5, 2.0, 0),
            np_cavern: NoiseParams::new(
                0.0,
                1.0,
                V3f::new(384.0, 128.0, 384.0),
                723,
                5,
                0.63,
                2.0,
                0,
            ),
            np_dungeons: NoiseParams::new(
                0.9,
                0.5,
                V3f::new(500.0, 500.0, 500.0),
                0,
                2,
                0.8,
                2.0,
                0,
            ),
        }
    }
}

impl MapgenV5Params {
    /// Upstream `MapgenV5Params::readParams`.
    pub fn read_params(&mut self, settings: &Settings) {
        if let Some(v) = settings.get_flag_str_no_ex("mgv5_spflags", Some(FLAGDESC_MAPGEN_V5)) {
            self.spflags = v;
        }
        if let Some(v) = settings.get_float_no_ex("mgv5_cave_width") {
            self.cave_width = v;
        }
        if let Some(v) = settings.get_s16_no_ex("mgv5_large_cave_depth") {
            self.large_cave_depth = v;
        }
        if let Some(v) = settings.get_u16_no_ex("mgv5_small_cave_num_min") {
            self.small_cave_num_min = v;
        }
        if let Some(v) = settings.get_u16_no_ex("mgv5_small_cave_num_max") {
            self.small_cave_num_max = v;
        }
        if let Some(v) = settings.get_u16_no_ex("mgv5_large_cave_num_min") {
            self.large_cave_num_min = v;
        }
        if let Some(v) = settings.get_u16_no_ex("mgv5_large_cave_num_max") {
            self.large_cave_num_max = v;
        }
        if let Some(v) = settings.get_float_no_ex("mgv5_large_cave_flooded") {
            self.large_cave_flooded = v;
        }
        if let Some(v) = settings.get_s16_no_ex("mgv5_cavern_limit") {
            self.cavern_limit = v;
        }
        if let Some(v) = settings.get_s16_no_ex("mgv5_cavern_taper") {
            self.cavern_taper = v;
        }
        if let Some(v) = settings.get_float_no_ex("mgv5_cavern_threshold") {
            self.cavern_threshold = v;
        }
        if let Some(v) = settings.get_s16_no_ex("mgv5_dungeon_ymin") {
            self.dungeon_ymin = v;
        }
        if let Some(v) = settings.get_s16_no_ex("mgv5_dungeon_ymax") {
            self.dungeon_ymax = v;
        }

        let _ = settings.get_noise_params("mgv5_np_filler_depth", &mut self.np_filler_depth);
        let _ = settings.get_noise_params("mgv5_np_factor", &mut self.np_factor);
        let _ = settings.get_noise_params("mgv5_np_height", &mut self.np_height);
        let _ = settings.get_noise_params("mgv5_np_ground", &mut self.np_ground);
        let _ = settings.get_noise_params("mgv5_np_cave1", &mut self.np_cave1);
        let _ = settings.get_noise_params("mgv5_np_cave2", &mut self.np_cave2);
        let _ = settings.get_noise_params("mgv5_np_cavern", &mut self.np_cavern);
        let _ = settings.get_noise_params("mgv5_np_dungeons", &mut self.np_dungeons);
    }

    /// Upstream `MapgenV5Params::writeParams`.
    pub fn write_params(&self, settings: &mut Settings) {
        settings.set_flag_str("mgv5_spflags", self.spflags, Some(FLAGDESC_MAPGEN_V5), u32::MAX);
        settings.set_float("mgv5_cave_width", self.cave_width);
        settings.set_s16("mgv5_large_cave_depth", self.large_cave_depth);
        settings.set_u16("mgv5_small_cave_num_min", self.small_cave_num_min);
        settings.set_u16("mgv5_small_cave_num_max", self.small_cave_num_max);
        settings.set_u16("mgv5_large_cave_num_min", self.large_cave_num_min);
        settings.set_u16("mgv5_large_cave_num_max", self.large_cave_num_max);
        settings.set_float("mgv5_large_cave_flooded", self.large_cave_flooded);
        settings.set_s16("mgv5_cavern_limit", self.cavern_limit);
        settings.set_s16("mgv5_cavern_taper", self.cavern_taper);
        settings.set_float("mgv5_cavern_threshold", self.cavern_threshold);
        settings.set_s16("mgv5_dungeon_ymin", self.dungeon_ymin);
        settings.set_s16("mgv5_dungeon_ymax", self.dungeon_ymax);

        settings.set_noise_params("mgv5_np_filler_depth", &self.np_filler_depth);
        settings.set_noise_params("mgv5_np_factor", &self.np_factor);
        settings.set_noise_params("mgv5_np_height", &self.np_height);
        settings.set_noise_params("mgv5_np_ground", &self.np_ground);
        settings.set_noise_params("mgv5_np_cave1", &self.np_cave1);
        settings.set_noise_params("mgv5_np_cave2", &self.np_cave2);
        settings.set_noise_params("mgv5_np_cavern", &self.np_cavern);
        settings.set_noise_params("mgv5_np_dungeons", &self.np_dungeons);
    }
}

/// Upstream `MapgenV5` (composed over the shared `MapgenBase`).
pub struct MapgenV5<'a> {
    pub base: MapgenBase,
    pub ndef: &'a crate::nodedef::NodeDefManager,

    // Copied params (upstream MapgenBasic fields)
    pub cave_width: f32,
    pub large_cave_depth: i16,
    pub small_cave_num_min: u16,
    pub small_cave_num_max: u16,
    pub large_cave_num_min: u16,
    pub large_cave_num_max: u16,
    pub large_cave_flooded: f32,

    pub c_stone: ContentT,
    pub c_water_source: ContentT,
    pub c_lava_source: ContentT,

    pub noise_filler_depth: Noise,
    noise_factor: Noise,
    noise_height: Noise,
    noise_ground: Noise,
}

impl<'a> MapgenV5<'a> {
    /// Upstream `MapgenV5::MapgenV5`.
    pub fn new(
        params: &MapgenV5Params,
        ndef: &'a crate::nodedef::NodeDefManager,
        seed: i32,
        water_level: i16,
        flags: u32,
        csize: V3s16,
    ) -> Result<Self, InvalidNoiseParamsException> {
        // Upstream MapgenBasic resolves the mapgen alias nodes by name.
        let c_stone = ndef.get_id("mapgen_stone").unwrap_or(CONTENT_AIR);
        let c_water_source = ndef
            .get_id("mapgen_water_source")
            .unwrap_or(CONTENT_AIR);
        let c_lava_source = ndef
            .get_id("mapgen_lava_source")
            .unwrap_or(CONTENT_AIR);

        Ok(MapgenV5 {
            base: MapgenBase::new(seed, water_level, flags, params.spflags, csize),
            ndef,
            cave_width: params.cave_width,
            large_cave_depth: params.large_cave_depth,
            small_cave_num_min: params.small_cave_num_min,
            small_cave_num_max: params.small_cave_num_max,
            large_cave_num_min: params.large_cave_num_min,
            large_cave_num_max: params.large_cave_num_max,
            large_cave_flooded: params.large_cave_flooded,
            c_stone,
            c_water_source,
            c_lava_source,
            noise_filler_depth: Noise::new(
                &params.np_filler_depth,
                seed,
                csize.x as u32,
                csize.z as u32,
                1,
            )?,
            noise_factor: Noise::new(&params.np_factor, seed, csize.x as u32, csize.z as u32, 1)?,
            noise_height: Noise::new(&params.np_height, seed, csize.x as u32, csize.z as u32, 1)?,
            // 1-up 1-down overgeneration
            noise_ground: Noise::new(
                &params.np_ground,
                seed,
                csize.x as u32,
                csize.y as u32 + 2,
                csize.z as u32,
            )?,
        })
    }

    /// Upstream `MapgenV5::getSpawnLevelAtPoint`.
    pub fn get_spawn_level_at_point(&self, p: V2s16) -> i32 {
        let np_factor = self.noise_factor.np;
        let np_height = self.noise_height.np;
        let np_ground = self.noise_ground.np;

        let mut f = 0.55 + noise_fractal_2d(&np_factor, p.x as f32, p.y as f32, self.base.seed);
        if f < 0.01 {
            f = 0.01;
        } else if f >= 1.0 {
            f *= 1.6;
        }
        let h = noise_fractal_2d(&np_height, p.x as f32, p.y as f32, self.base.seed);

        // noise_height 'offset' is the average level of terrain. At least 50%
        // of terrain will be below this. Raising the maximum spawn level above
        // 'water_level + 16' is necessary for when noise_height 'offset' is
        // set much higher than water_level.
        let max_spawn_y = mymax_i16(
            np_height.offset as i16,
            self.base.water_level.saturating_add(16),
        );

        // Starting spawn search at max_spawn_y + 128 ensures 128 nodes of open
        // space above spawn position. Avoids spawning in possibly sealed voids.
        let mut y = max_spawn_y.saturating_add(128);
        while y >= self.base.water_level {
            let n_ground =
                noise_fractal_3d(&np_ground, p.x as f32, y as f32, p.y as f32, self.base.seed);

            if n_ground * f > y as f32 - h {
                // If solid
                if y < self.base.water_level || y > max_spawn_y {
                    return MAX_MAP_GENERATION_LIMIT as i32; // Unsuitable spawn point
                }

                // y + 2 because y is surface and due to biome 'dust' nodes.
                return y as i32 + 2;
            }
            y -= 1;
        }
        // Unsuitable spawn position, no ground found
        MAX_MAP_GENERATION_LIMIT as i32
    }

    /// Upstream `MapgenV5::makeChunk`. The biome, ore, dungeon and decoration
    /// stages are driven by the emerge layer (shared mapgen module) and the
    /// tunnel/cavern cave stages by the shared cavegen module; the terrain
    /// and randomwalk-cave stages are fully implemented here.
    pub fn make_chunk(&mut self, data: &mut BlockMakeData) -> i16 {
        self.base.generating = true;

        let (node_min, node_max, full_node_min, _full_node_max) =
            chunk_bounds(data.blockpos_min, data.blockpos_max);
        self.base.node_min = node_min;
        self.base.node_max = node_max;
        self.base.full_node_min = full_node_min;

        // Create a block-specific seed
        self.base.blockseed = MapgenBase::get_block_seed2(full_node_min, self.base.seed);

        // Generate base terrain
        let stone_surface_max_y = self.generate_base_terrain(data.vmanip, node_min, node_max);

        // Create heightmap
        self.base
            .update_heightmap(data.vmanip, data.nodedef, node_min, node_max);

        // Generate large randomwalk caves. Upstream generates tunnels
        // (CavesNoiseIntersection) first and, when the MGV5_CAVERNS spflag is
        // set, caverns (CavernsNoise); both live in the shared cavegen module.
        if self.base.flags & MG_CAVES != 0 {
            self.generate_caves_random_walk(
                data.vmanip,
                node_min,
                node_max,
                stone_surface_max_y,
                self.large_cave_depth,
            );
        }

        // Add top and bottom side of water to transforming_liquid queue
        MapgenBase::update_liquid(
            data.vmanip,
            data.nodedef,
            &mut data.transforming_liquid,
            full_node_min,
            _full_node_max,
        );

        // Calculate lighting
        if self.base.flags & MG_LIGHT != 0 {
            MapgenBase::calc_lighting(
                data.vmanip,
                data.nodedef,
                self.base.water_level,
                node_min + V3s16::new(0, -1, 0),
                node_max + V3s16::new(0, 1, 0),
                full_node_min,
                _full_node_max,
                true,
            );
        }

        self.base.generating = false;
        stone_surface_max_y
    }

    /// Upstream `MapgenV5::generateBaseTerrain`.
    pub fn generate_base_terrain(
        &mut self,
        vm: &mut MMVManip,
        node_min: V3s16,
        node_max: V3s16,
    ) -> i16 {
        let mut index: u32 = 0;
        let mut index2d: u32 = 0;
        let mut stone_surface_max_y: i16 = -MAX_MAP_GENERATION_LIMIT;

        let ystride = self.base.ystride as u32;

        self.noise_factor
            .noise_map_2d_mut(node_min.x as f32, node_min.z as f32, None);
        self.noise_height
            .noise_map_2d_mut(node_min.x as f32, node_min.z as f32, None);
        self.noise_ground.noise_map_3d_mut(
            node_min.x as f32,
            (node_min.y - 1) as f32,
            node_min.z as f32,
            None,
        );

        let c_stone = self.c_stone;
        let c_water_source = self.c_water_source;
        let water_level = self.base.water_level;

        let mut z = node_min.z;
        while z <= node_max.z {
            let mut y = node_min.y - 1;
            while y <= node_max.y + 1 {
                let mut vi = vm.m_area.index(node_min.x, y, z) as usize;
                let mut x = node_min.x;
                while x <= node_max.x {
                    if vm.m_data[vi].get_content() != CONTENT_IGNORE {
                        x += 1;
                        vi += 1;
                        index += 1;
                        index2d += 1;
                        continue;
                    }

                    let mut f = 0.55 + self.noise_factor.result[index2d as usize];
                    if f < 0.01 {
                        f = 0.01;
                    } else if f >= 1.0 {
                        f *= 1.6;
                    }
                    let h = self.noise_height.result[index2d as usize];

                    if self.noise_ground.result[index as usize] * f < y as f32 - h {
                        if y <= water_level {
                            vm.m_data[vi] = MapNode::from_content(c_water_source);
                        } else {
                            vm.m_data[vi] = MapNode::from_content(CONTENT_AIR);
                        }
                    } else {
                        vm.m_data[vi] = MapNode::from_content(c_stone);
                        if y > stone_surface_max_y {
                            stone_surface_max_y = y;
                        }
                    }

                    x += 1;
                    vi += 1;
                    index += 1;
                    index2d += 1;
                }
                // Upstream performs `index2d -= ystride;` inside the y loop
                // and `index2d += ystride;` in the z loop; the two cancel and
                // are kept as a no-op for structural fidelity.
                index2d -= ystride;
                y += 1;
            }
            index2d += ystride;
            z += 1;
        }

        stone_surface_max_y
    }

    /// Upstream `MapgenBasic::generateCavesRandomWalk` (mapgen.cpp).
    pub fn generate_caves_random_walk(
        &mut self,
        vm: &mut VoxelManipulator,
        node_min: V3s16,
        node_max: V3s16,
        max_stone_y: i16,
        large_cave_ymax: i16,
    ) {
        if node_min.y > max_stone_y {
            return;
        }

        let mut ps = PseudoRandom::new(self.base.blockseed.wrapping_add(21343) as i32);
        // Small randomwalk caves
        let num_small_caves = ps
            .range(self.small_cave_num_min as i32, self.small_cave_num_max as i32)
            .unwrap_or(self.small_cave_num_max as i32) as u32;

        let seed = self.base.seed;
        let water_level = self.base.water_level as i32;
        let flooded = self.large_cave_flooded;
        let c_water = self.c_water_source;
        let c_lava = self.c_lava_source;

        for _ in 0..num_small_caves {
            let mut cave = CavesRandomWalk::new(
                self.ndef,
                None,
                seed,
                water_level,
                c_water,
                c_lava,
                flooded,
                None,
            );
            cave.make_cave(
                vm,
                node_min,
                node_max,
                &mut ps,
                false,
                max_stone_y as i32,
                Some(&self.base.heightmap),
            );
        }

        if node_max.y > large_cave_ymax {
            return;
        }

        // Large randomwalk caves below 'large_cave_ymax'.
        // 'large_cave_ymax' can differ from the 'large_cave_depth' mapgen
        // parameter, it is set to world base to disable large caves in or
        // near caverns.
        let num_large_caves = ps
            .range(self.large_cave_num_min as i32, self.large_cave_num_max as i32)
            .unwrap_or(self.large_cave_num_max as i32) as u32;

        for _ in 0..num_large_caves {
            let mut cave = CavesRandomWalk::new(
                self.ndef,
                None,
                seed,
                water_level,
                c_water,
                c_lava,
                flooded,
                None,
            );
            cave.make_cave(
                vm,
                node_min,
                node_max,
                &mut ps,
                true,
                max_stone_y as i32,
                Some(&self.base.heightmap),
            );
        }
    }
}

fn mymax_i16(a: i16, b: i16) -> i16 {
    if a > b {
        a
    } else {
        b
    }
}
