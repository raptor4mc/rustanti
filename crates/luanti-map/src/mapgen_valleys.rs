//! Port of upstream mapgen/mapgen_valleys.{h,cpp} (1:1).
//!
//! Composed without `MapgenBasic`: the biome generator's heat/humidity maps
//! (`BiomeGenOriginal::heatmap` / `humidmap`) are supplied by the caller as a
//! `BiomeOriginalMaps`, matching the upstream hard dependency on
//! `BiomeGenOriginal`.
//!
//! SPDX-License-Identifier: LGPL-2.1-or-later


use crate::irr_math::{V2, V3s16};
use crate::mapgen::{
    chunk_bounds, BlockMakeData, MapgenBase, MMVManip, MAX_MAP_GENERATION_LIMIT,
};
use crate::mapnode::{MapNode, CONTENT_AIR, CONTENT_IGNORE};
use crate::voxel::VoxelArea;
use luanti_util::noise::{
    noise_fractal_2d, noise_fractal_3d, FlagDesc, InvalidNoiseParamsException, Noise, NoiseParams,
};
use luanti_util::settings::Settings;
use luanti_util::vector::V3f;

pub const MGVALLEYS_ALT_CHILL: u32 = 0x01;
pub const MGVALLEYS_HUMID_RIVERS: u32 = 0x02;
pub const MGVALLEYS_VARY_RIVER_DEPTH: u32 = 0x04;
pub const MGVALLEYS_ALT_DRY: u32 = 0x08;

pub const FLAGDESC_MAPGEN_VALLEYS: &[FlagDesc] = &[
    FlagDesc {
        name: "altitude_chill",
        flag: MGVALLEYS_ALT_CHILL,
    },
    FlagDesc {
        name: "humid_rivers",
        flag: MGVALLEYS_HUMID_RIVERS,
    },
    FlagDesc {
        name: "vary_river_depth",
        flag: MGVALLEYS_VARY_RIVER_DEPTH,
    },
    FlagDesc {
        name: "altitude_dry",
        flag: MGVALLEYS_ALT_DRY,
    },
];

/// Upstream `v2s16`.
pub type V2s16 = V2<i16>;

#[derive(Debug, Clone, PartialEq)]
pub struct MapgenValleysParams {
    pub spflags: u32,
    pub altitude_chill: u16,
    pub river_depth: u16,
    pub river_size: u16,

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
    pub np_inter_valley_fill: NoiseParams,
    pub np_inter_valley_slope: NoiseParams,
    pub np_rivers: NoiseParams,
    pub np_terrain_height: NoiseParams,
    pub np_valley_depth: NoiseParams,
    pub np_valley_profile: NoiseParams,

    pub np_cave1: NoiseParams,
    pub np_cave2: NoiseParams,
    pub np_cavern: NoiseParams,
    pub np_dungeons: NoiseParams,
}

impl Default for MapgenValleysParams {
    /// Upstream `MapgenValleysParams::MapgenValleysParams()`.
    fn default() -> Self {
        MapgenValleysParams {
            spflags: 0,
            altitude_chill: 90,
            river_depth: 4,
            river_size: 5,
            cave_width: 0.09,
            large_cave_depth: -33,
            small_cave_num_min: 0,
            small_cave_num_max: 0,
            large_cave_num_min: 0,
            large_cave_num_max: 2,
            large_cave_flooded: 0.5,
            cavern_limit: -256,
            cavern_taper: 192,
            cavern_threshold: 0.6,
            dungeon_ymin: -31000,
            dungeon_ymax: 63,
            np_filler_depth: NoiseParams::new(0.0, 1.2, V3f::new(256.0, 256.0, 256.0), 1605, 3, 0.5, 2.0, 0),
            np_inter_valley_fill: NoiseParams::new(0.0, 1.0, V3f::new(256.0, 512.0, 256.0), 1993, 6, 0.8, 2.0, 0),
            np_inter_valley_slope: NoiseParams::new(0.5, 0.5, V3f::new(128.0, 128.0, 128.0), 746, 1, 1.0, 2.0, 0),
            np_rivers: NoiseParams::new(0.0, 1.0, V3f::new(256.0, 256.0, 256.0), -6050, 5, 0.6, 2.0, 0),
            np_terrain_height: NoiseParams::new(-10.0, 50.0, V3f::new(1024.0, 1024.0, 1024.0), 5202, 6, 0.4, 2.0, 0),
            np_valley_depth: NoiseParams::new(5.0, 4.0, V3f::new(512.0, 512.0, 512.0), -1914, 1, 1.0, 2.0, 0),
            np_valley_profile: NoiseParams::new(0.6, 0.50, V3f::new(512.0, 512.0, 512.0), 777, 1, 1.0, 2.0, 0),
            np_cave1: NoiseParams::new(0.0, 12.0, V3f::new(61.0, 61.0, 61.0), 52534, 3, 0.5, 2.0, 0),
            np_cave2: NoiseParams::new(0.0, 12.0, V3f::new(67.0, 67.0, 67.0), 10325, 3, 0.5, 2.0, 0),
            np_cavern: NoiseParams::new(0.0, 1.0, V3f::new(768.0, 256.0, 768.0), 59033, 6, 0.63, 2.0, 0),
            np_dungeons: NoiseParams::new(0.9, 0.5, V3f::new(500.0, 500.0, 500.0), 0, 2, 0.8, 2.0, 0),
        }
    }
}

impl MapgenValleysParams {
    /// Upstream `MapgenValleysParams::readParams`.
    pub fn read_params(&mut self, settings: &Settings) {
        if let Some(v) = settings.get_flag_str_no_ex("mgvalleys_spflags", Some(FLAGDESC_MAPGEN_VALLEYS)) {
            self.spflags = v;
        }
        if let Some(v) = settings.get_u16_no_ex("mgvalleys_altitude_chill") {
            self.altitude_chill = v;
        }
        if let Some(v) = settings.get_s16_no_ex("mgvalleys_large_cave_depth") {
            self.large_cave_depth = v;
        }
        if let Some(v) = settings.get_u16_no_ex("mgvalleys_small_cave_num_min") {
            self.small_cave_num_min = v;
        }
        if let Some(v) = settings.get_u16_no_ex("mgvalleys_small_cave_num_max") {
            self.small_cave_num_max = v;
        }
        if let Some(v) = settings.get_u16_no_ex("mgvalleys_large_cave_num_min") {
            self.large_cave_num_min = v;
        }
        if let Some(v) = settings.get_u16_no_ex("mgvalleys_large_cave_num_max") {
            self.large_cave_num_max = v;
        }
        if let Some(v) = settings.get_float_no_ex("mgvalleys_large_cave_flooded") {
            self.large_cave_flooded = v;
        }
        if let Some(v) = settings.get_u16_no_ex("mgvalleys_river_depth") {
            self.river_depth = v;
        }
        if let Some(v) = settings.get_u16_no_ex("mgvalleys_river_size") {
            self.river_size = v;
        }
        if let Some(v) = settings.get_float_no_ex("mgvalleys_cave_width") {
            self.cave_width = v;
        }
        if let Some(v) = settings.get_s16_no_ex("mgvalleys_cavern_limit") {
            self.cavern_limit = v;
        }
        if let Some(v) = settings.get_s16_no_ex("mgvalleys_cavern_taper") {
            self.cavern_taper = v;
        }
        if let Some(v) = settings.get_float_no_ex("mgvalleys_cavern_threshold") {
            self.cavern_threshold = v;
        }
        if let Some(v) = settings.get_s16_no_ex("mgvalleys_dungeon_ymin") {
            self.dungeon_ymin = v;
        }
        if let Some(v) = settings.get_s16_no_ex("mgvalleys_dungeon_ymax") {
            self.dungeon_ymax = v;
        }

        let _ = settings.get_noise_params("mgvalleys_np_filler_depth", &mut self.np_filler_depth);
        let _ = settings.get_noise_params("mgvalleys_np_inter_valley_fill", &mut self.np_inter_valley_fill);
        let _ = settings.get_noise_params("mgvalleys_np_inter_valley_slope", &mut self.np_inter_valley_slope);
        let _ = settings.get_noise_params("mgvalleys_np_rivers", &mut self.np_rivers);
        let _ = settings.get_noise_params("mgvalleys_np_terrain_height", &mut self.np_terrain_height);
        let _ = settings.get_noise_params("mgvalleys_np_valley_depth", &mut self.np_valley_depth);
        let _ = settings.get_noise_params("mgvalleys_np_valley_profile", &mut self.np_valley_profile);

        let _ = settings.get_noise_params("mgvalleys_np_cave1", &mut self.np_cave1);
        let _ = settings.get_noise_params("mgvalleys_np_cave2", &mut self.np_cave2);
        let _ = settings.get_noise_params("mgvalleys_np_cavern", &mut self.np_cavern);
        let _ = settings.get_noise_params("mgvalleys_np_dungeons", &mut self.np_dungeons);
    }

    /// Upstream `MapgenValleysParams::writeParams`.
    pub fn write_params(&self, settings: &mut Settings) {
        settings.set_flag_str("mgvalleys_spflags", self.spflags, Some(FLAGDESC_MAPGEN_VALLEYS), u32::MAX);
        settings.set_u16("mgvalleys_altitude_chill", self.altitude_chill);
        settings.set_s16("mgvalleys_large_cave_depth", self.large_cave_depth);
        settings.set_u16("mgvalleys_small_cave_num_min", self.small_cave_num_min);
        settings.set_u16("mgvalleys_small_cave_num_max", self.small_cave_num_max);
        settings.set_u16("mgvalleys_large_cave_num_min", self.large_cave_num_min);
        settings.set_u16("mgvalleys_large_cave_num_max", self.large_cave_num_max);
        settings.set_float("mgvalleys_large_cave_flooded", self.large_cave_flooded);
        settings.set_u16("mgvalleys_river_depth", self.river_depth);
        settings.set_u16("mgvalleys_river_size", self.river_size);
        settings.set_float("mgvalleys_cave_width", self.cave_width);
        settings.set_s16("mgvalleys_cavern_limit", self.cavern_limit);
        settings.set_s16("mgvalleys_cavern_taper", self.cavern_taper);
        settings.set_float("mgvalleys_cavern_threshold", self.cavern_threshold);
        settings.set_s16("mgvalleys_dungeon_ymin", self.dungeon_ymin);
        settings.set_s16("mgvalleys_dungeon_ymax", self.dungeon_ymax);

        settings.set_noise_params("mgvalleys_np_filler_depth", &self.np_filler_depth);
        settings.set_noise_params("mgvalleys_np_inter_valley_fill", &self.np_inter_valley_fill);
        settings.set_noise_params("mgvalleys_np_inter_valley_slope", &self.np_inter_valley_slope);
        settings.set_noise_params("mgvalleys_np_rivers", &self.np_rivers);
        settings.set_noise_params("mgvalleys_np_terrain_height", &self.np_terrain_height);
        settings.set_noise_params("mgvalleys_np_valley_depth", &self.np_valley_depth);
        settings.set_noise_params("mgvalleys_np_valley_profile", &self.np_valley_profile);

        settings.set_noise_params("mgvalleys_np_cave1", &self.np_cave1);
        settings.set_noise_params("mgvalleys_np_cave2", &self.np_cave2);
        settings.set_noise_params("mgvalleys_np_cavern", &self.np_cavern);
        settings.set_noise_params("mgvalleys_np_dungeons", &self.np_dungeons);
    }
}

/// Stand-in for the `BiomeGenOriginal` heat/humidity noise maps this mapgen
/// mutates in place (upstream `m_bgen->heatmap` / `m_bgen->humidmap`).
pub struct BiomeOriginalMaps {
    pub heatmap: Vec<f32>,
    pub humidmap: Vec<f32>,
}

/// Upstream `MapgenValleys` (composed without `MapgenBasic`).
pub struct MapgenValleys {
    pub base: MapgenBase,

    altitude_chill: f32,
    river_depth_bed: f32,
    river_size_factor: f32,

    pub c_stone: crate::mapnode::ContentT,
    pub c_water_source: crate::mapnode::ContentT,
    pub c_river_water_source: crate::mapnode::ContentT,

    noise_inter_valley_slope: Noise,
    noise_rivers: Noise,
    noise_terrain_height: Noise,
    noise_valley_depth: Noise,
    noise_valley_profile: Noise,
    noise_inter_valley_fill: Noise,

    pub np_rivers: NoiseParams,
    pub np_inter_valley_slope: NoiseParams,
    pub np_terrain_height: NoiseParams,
    pub np_valley_depth: NoiseParams,
    pub np_valley_profile: NoiseParams,
    pub np_inter_valley_fill: NoiseParams,

}

impl MapgenValleys {
    /// Upstream `MapgenValleys::MapgenValleys` (the biomegen-type check is
    /// the caller's responsibility; `BiomeOriginalMaps` supplies the maps).
    pub fn new(
        params: &MapgenValleysParams,
        seed: i32,
        water_level: i16,
        flags: u32,
        csize: V3s16,
        c_stone: crate::mapnode::ContentT,
        c_water_source: crate::mapnode::ContentT,
        c_river_water_source: crate::mapnode::ContentT,
    ) -> Result<Self, InvalidNoiseParamsException> {
        Ok(MapgenValleys {
            base: MapgenBase::new(seed, water_level, flags, params.spflags, csize),
            altitude_chill: params.altitude_chill as f32,
            river_depth_bed: params.river_depth as f32 + 1.0,
            river_size_factor: params.river_size as f32 / 100.0,
            c_stone,
            c_water_source,
            c_river_water_source,
            noise_inter_valley_slope: Noise::new(
                &params.np_inter_valley_slope,
                seed,
                csize.x as u32,
                csize.z as u32,
                1,
            )?,
            noise_rivers: Noise::new(&params.np_rivers, seed, csize.x as u32, csize.z as u32, 1)?,
            noise_terrain_height: Noise::new(
                &params.np_terrain_height,
                seed,
                csize.x as u32,
                csize.z as u32,
                1,
            )?,
            noise_valley_depth: Noise::new(
                &params.np_valley_depth,
                seed,
                csize.x as u32,
                csize.z as u32,
                1,
            )?,
            noise_valley_profile: Noise::new(
                &params.np_valley_profile,
                seed,
                csize.x as u32,
                csize.z as u32,
                1,
            )?,
            // 1-up 1-down overgeneration
            noise_inter_valley_fill: Noise::new(
                &params.np_inter_valley_fill,
                seed,
                csize.x as u32,
                csize.y as u32 + 2,
                csize.z as u32,
            )?,
            np_rivers: params.np_rivers,
            np_inter_valley_slope: params.np_inter_valley_slope,
            np_terrain_height: params.np_terrain_height,
            np_valley_depth: params.np_valley_depth,
            np_valley_profile: params.np_valley_profile,
            np_inter_valley_fill: params.np_inter_valley_fill,
        })
    }

    /// Upstream `MapgenValleys::makeChunk` (terrain stage; the cavern /
    /// noise-intersection cave stages belong to the shared cavegen module).
    /// `biome_maps` must already have had `calcBiomeNoise` run on it by the
    /// biome generator (upstream `m_bgen->calcBiomeNoise(node_min)`).
    pub fn make_chunk(
        &mut self,
        data: &mut BlockMakeData,
        biome_maps: &mut BiomeOriginalMaps,
    ) -> i16 {
        self.base.generating = true;

        let (node_min, node_max, full_node_min, full_node_max) =
            chunk_bounds(data.blockpos_min, data.blockpos_max);
        self.base.node_min = node_min;
        self.base.node_max = node_max;
        self.base.full_node_min = full_node_min;
        self.base.full_node_max = full_node_max;

        self.base.blockseed = MapgenBase::get_block_seed2(full_node_min, self.base.seed);

        // Generate terrain
        let stone_surface_max_y =
            self.generate_terrain(data.vmanip, node_min, node_max, biome_maps);

        // Create heightmap
        self.base
            .update_heightmap(data.vmanip, data.nodedef, node_min, node_max);

        // Update liquids
        MapgenBase::update_liquid(
            data.vmanip,
            data.nodedef,
            &mut data.transforming_liquid,
            full_node_min,
            full_node_max,
        );

        self.base.generating = false;
        stone_surface_max_y
    }

    /// Upstream `MapgenValleys::getSpawnLevelAtPoint`.
    pub fn get_spawn_level_at_point(&self, p: V2s16) -> i32 {
        // Check if in a river channel
        let n_rivers =
            noise_fractal_2d(&self.noise_rivers.np, p.x as f32, p.y as f32, self.base.seed);
        if n_rivers.abs() <= self.river_size_factor {
            // Unsuitable spawn point
            return MAX_MAP_GENERATION_LIMIT as i32;
        }

        let n_slope =
            noise_fractal_2d(&self.noise_inter_valley_slope.np, p.x as f32, p.y as f32, self.base.seed);
        let n_terrain_height =
            noise_fractal_2d(&self.noise_terrain_height.np, p.x as f32, p.y as f32, self.base.seed);
        let n_valley =
            noise_fractal_2d(&self.noise_valley_depth.np, p.x as f32, p.y as f32, self.base.seed);
        let n_valley_profile =
            noise_fractal_2d(&self.noise_valley_profile.np, p.x as f32, p.y as f32, self.base.seed);

        let valley_d = n_valley * n_valley;
        let base = n_terrain_height + valley_d;
        let river = n_rivers.abs() - self.river_size_factor;
        let tv = f32::max(river / n_valley_profile, 0.0);
        let valley_h = valley_d * (1.0 - f32::exp(-tv * tv));
        let surface_y = base + valley_h;
        let slope = n_slope * valley_h;
        let river_y = base - 1.0;

        // Raising the maximum spawn level above 'water_level + 16' is necessary
        // for custom parameters that set average terrain level much higher than
        // water_level.
        let max_spawn_y = f32::max(
            self.noise_terrain_height.np.offset
                + self.noise_valley_depth.np.offset * self.noise_valley_depth.np.offset,
            self.base.water_level as f32 + 16.0,
        ) as i16;

        // Starting spawn search at max_spawn_y + 128 ensures 128 nodes of open
        // space above spawn position. Avoids spawning in possibly sealed voids.
        let mut y = max_spawn_y.saturating_add(128);
        while y >= self.base.water_level {
            let n_fill = noise_fractal_3d(
                &self.noise_inter_valley_fill.np,
                p.x as f32,
                y as f32,
                p.y as f32,
                self.base.seed,
            );
            let surface_delta = y as f32 - surface_y;
            let density = slope * n_fill - surface_delta;

            if density > 0.0 {
                // If solid
                // Sometimes surface level is below river water level in places
                // that are not river channels.
                if y < self.base.water_level || y > max_spawn_y || y < river_y as i16 {
                    // Unsuitable spawn point
                    return MAX_MAP_GENERATION_LIMIT as i32;
                }

                // y + 2 because y is surface and due to biome 'dust' nodes.
                return y as i32 + 2;
            }
            y -= 1;
        }
        // Unsuitable spawn position, no ground found
        MAX_MAP_GENERATION_LIMIT as i32
    }

    /// Upstream `MapgenValleys::generateTerrain`.
    pub fn generate_terrain(
        &mut self,
        vm: &mut MMVManip,
        node_min: V3s16,
        node_max: V3s16,
        biome_maps: &mut BiomeOriginalMaps,
    ) -> i16 {
        let n_air = MapNode::from_content(CONTENT_AIR);
        let n_river_water = MapNode::from_content(self.c_river_water_source);
        let n_stone = MapNode::from_content(self.c_stone);
        let n_water = MapNode::from_content(self.c_water_source);

        self.noise_inter_valley_slope
            .noise_map_2d_mut(node_min.x as f32, node_min.z as f32, None);
        self.noise_rivers
            .noise_map_2d_mut(node_min.x as f32, node_min.z as f32, None);
        self.noise_terrain_height
            .noise_map_2d_mut(node_min.x as f32, node_min.z as f32, None);
        self.noise_valley_depth
            .noise_map_2d_mut(node_min.x as f32, node_min.z as f32, None);
        self.noise_valley_profile
            .noise_map_2d_mut(node_min.x as f32, node_min.z as f32, None);

        self.noise_inter_valley_fill.noise_map_3d_mut(
            node_min.x as f32,
            (node_min.y - 1) as f32,
            node_min.z as f32,
            None,
        );

        let em = vm.m_area.get_extent();
        let mut surface_max_y: i16 = -MAX_MAP_GENERATION_LIMIT;
        let mut index_2d: u32 = 0;

        let ystride = self.base.csize.x as u32;
        // Upstream `zstride_1u1d`: 1-up 1-down overgeneration stride
        let zstride_1u1d = self.base.zstride_1u1d as u32;

        let mut z = node_min.z;
        while z <= node_max.z {
            let mut x = node_min.x;
            while x <= node_max.x {
                let n_slope = self.noise_inter_valley_slope.result[index_2d as usize];
                let n_rivers = self.noise_rivers.result[index_2d as usize];
                let n_terrain_height = self.noise_terrain_height.result[index_2d as usize];
                let n_valley = self.noise_valley_depth.result[index_2d as usize];
                let n_valley_profile = self.noise_valley_profile.result[index_2d as usize];

                let valley_d = n_valley * n_valley;
                // 'base' represents the level of the river banks
                let base = n_terrain_height + valley_d;
                // 'river' represents the distance from the river edge
                let river = n_rivers.abs() - self.river_size_factor;
                // Use the curve of the function 1-exp(-(x/a)^2) to model valleys.
                let tv = f32::max(river / n_valley_profile, 0.0);
                let valley_h = valley_d * (1.0 - f32::exp(-tv * tv));
                // Approximate height of the terrain
                let mut surface_y = base + valley_h;
                let mut slope = n_slope * valley_h;
                // River water surface is 1 node below river banks
                let mut river_y = base - 1.0;

                // Rivers are placed where 'river' is negative
                if river < 0.0 {
                    // Use the function -sqrt(1-x^2) which models a circle
                    let tr = river / self.river_size_factor + 1.0;
                    let depth =
                        self.river_depth_bed * f32::sqrt(f32::max(0.0, 1.0 - tr * tr));
                    // There is no logical equivalent to this using rangelim
                    surface_y = f32::min(
                        f32::max(base - depth, self.base.water_level as f32 - 3.0),
                        surface_y,
                    );
                    slope = 0.0;
                }

                // Optionally vary river depth according to heat and humidity
                if (self.base.spflags & MGVALLEYS_VARY_RIVER_DEPTH) != 0 {
                    let t_heat = biome_maps.heatmap[index_2d as usize];
                    let heat = if (self.base.spflags & MGVALLEYS_ALT_CHILL) != 0 {
                        // Match heat value calculated below in
                        // 'Optionally decrease heat with altitude'.
                        t_heat + 5.0
                            - (base - self.base.water_level as f32) * 20.0 / self.altitude_chill
                    } else {
                        t_heat
                    };
                    let delta = biome_maps.humidmap[index_2d as usize] - 50.0;
                    if delta < 0.0 {
                        let t_evap = (heat - 32.0) / 300.0;
                        river_y += delta * f32::max(t_evap, 0.08);
                    }
                }

                // Highest solid node in column
                let mut column_max_y: i16 = surface_y as i16;
                let mut index_3d = (z - node_min.z) as u32 * zstride_1u1d + (x - node_min.x) as u32;
                let mut index_data = vm.m_area.index(x, node_min.y - 1, z) as u32;

                let mut y = node_min.y - 1;
                while y <= node_max.y + 1 {
                    if vm.m_data[index_data as usize].get_content() == CONTENT_IGNORE {
                        let n_fill = self.noise_inter_valley_fill.result[index_3d as usize];
                        let surface_delta = y as f32 - surface_y;
                        // Density = density noise + density gradient
                        let density = slope * n_fill - surface_delta;

                        if density > 0.0 {
                            vm.m_data[index_data as usize] = n_stone; // Stone
                            if y > surface_max_y {
                                surface_max_y = y;
                            }
                            if y > column_max_y {
                                column_max_y = y;
                            }
                        } else if y <= self.base.water_level {
                            vm.m_data[index_data as usize] = n_water; // Water
                        } else if y <= river_y as i16 {
                            vm.m_data[index_data as usize] = n_river_water; // River water
                        } else {
                            vm.m_data[index_data as usize] = n_air; // Air
                        }
                    }

                    VoxelArea::add_y(em, &mut index_data, 1);
                    index_3d += ystride;
                    y += 1;
                }

                // Optionally increase humidity around rivers
                if (self.base.spflags & MGVALLEYS_HUMID_RIVERS) != 0 {
                    // Compensate to avoid increasing average humidity
                    biome_maps.humidmap[index_2d as usize] *= 0.8;
                    // Ground height ignoring riverbeds
                    let t_alt = f32::max(base, column_max_y as f32);
                    let water_depth = (t_alt - base) / 4.0;
                    biome_maps.humidmap[index_2d as usize] *=
                        1.0 + f32::powf(0.5, f32::max(water_depth, 1.0));
                }

                // Optionally decrease humidity with altitude
                if (self.base.spflags & MGVALLEYS_ALT_DRY) != 0 {
                    // Ground height ignoring riverbeds
                    let t_alt = f32::max(base, column_max_y as f32);
                    // Only decrease above water_level
                    if t_alt > self.base.water_level as f32 {
                        biome_maps.humidmap[index_2d as usize] -=
                            (t_alt - self.base.water_level as f32) * 10.0 / self.altitude_chill;
                    }
                }

                // Optionally decrease heat with altitude
                if (self.base.spflags & MGVALLEYS_ALT_CHILL) != 0 {
                    // Compensate to avoid reducing the average heat
                    biome_maps.heatmap[index_2d as usize] += 5.0;
                    // Ground height ignoring riverbeds
                    let t_alt = f32::max(base, column_max_y as f32);
                    // Only decrease above water_level
                    if t_alt > self.base.water_level as f32 {
                        biome_maps.heatmap[index_2d as usize] -=
                            (t_alt - self.base.water_level as f32) * 20.0 / self.altitude_chill;
                    }
                }

                x += 1;
                index_2d += 1;
            }
            z += 1;
        }

        surface_max_y
    }
}
