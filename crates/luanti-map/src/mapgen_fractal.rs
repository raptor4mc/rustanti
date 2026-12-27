//! Port of upstream mapgen/mapgen_fractal.{h,cpp} (1:1).
//!
//! SPDX-License-Identifier: LGPL-2.1-or-later

use crate::irr_math::{V2, V3s16};
use crate::mapgen::{
    chunk_bounds, BlockMakeData, MapgenBase, MMVManip, MAX_MAP_GENERATION_LIMIT,
};
use crate::mapnode::{MapNode, CONTENT_AIR};
use luanti_util::noise::{
    noise_fractal_2d, FlagDesc, InvalidNoiseParamsException, Noise, NoiseParams,
};
use luanti_util::settings::Settings;
use luanti_util::vector::V3f;

///////////// Mapgen Fractal flags
pub const MGFRACTAL_TERRAIN: u32 = 0x01;

pub const FLAGDESC_MAPGEN_FRACTAL: &[FlagDesc] = &[FlagDesc {
    name: "terrain",
    flag: MGFRACTAL_TERRAIN,
}];

/// Upstream cavegen/mapgen.h helpers, local for bit-exactness.
#[inline]
fn sqr(v: f32) -> f32 {
    v * v
}

/// Upstream `is_zero` (mapgen_fractal.cpp).
#[inline]
pub fn is_zero(value: f32) -> bool {
    value.abs() < 0.000000001
}

/// Upstream: `formula = fractal / 2 + fractal % 2`.
#[inline]
pub fn fractal_formula(fractal: u16) -> u16 {
    fractal / 2 + fractal % 2
}

/// Upstream: `julia = fractal % 2 == 0`.
#[inline]
pub fn fractal_is_julia(fractal: u16) -> bool {
    fractal % 2 == 0
}

#[derive(Debug, Clone, PartialEq)]
pub struct MapgenFractalParams {
    pub spflags: u32,
    pub cave_width: f32,
    pub large_cave_depth: i16,
    pub small_cave_num_min: u16,
    pub small_cave_num_max: u16,
    pub large_cave_num_min: u16,
    pub large_cave_num_max: u16,
    pub large_cave_flooded: f32,
    pub dungeon_ymin: i16,
    pub dungeon_ymax: i16,
    pub fractal: u16,
    pub iterations: u16,
    pub scale: V3f,
    pub offset: V3f,
    pub slice_w: f32,
    pub julia_x: f32,
    pub julia_y: f32,
    pub julia_z: f32,
    pub julia_w: f32,

    pub np_seabed: NoiseParams,
    pub np_filler_depth: NoiseParams,
    pub np_cave1: NoiseParams,
    pub np_cave2: NoiseParams,
    pub np_dungeons: NoiseParams,
}

impl Default for MapgenFractalParams {
    /// Upstream `MapgenFractalParams::MapgenFractalParams()`.
    fn default() -> Self {
        MapgenFractalParams {
            spflags: 0,
            cave_width: 0.09,
            large_cave_depth: -33,
            small_cave_num_min: 0,
            small_cave_num_max: 0,
            large_cave_num_min: 0,
            large_cave_num_max: 2,
            large_cave_flooded: 0.5,
            dungeon_ymin: -31000,
            dungeon_ymax: 31000,
            fractal: 1,
            iterations: 11,
            scale: V3f::new(4096.0, 1024.0, 4096.0),
            offset: V3f::new(1.52, 0.0, 0.0),
            slice_w: 0.0,
            julia_x: 0.267,
            julia_y: 0.2,
            julia_z: 0.133,
            julia_w: 0.067,
            np_seabed: NoiseParams::new(-14.0, 9.0, V3f::new(600.0, 600.0, 600.0), 41900, 5, 0.6, 2.0, 0),
            np_filler_depth: NoiseParams::new(0.0, 1.2, V3f::new(150.0, 150.0, 150.0), 261, 3, 0.7, 2.0, 0),
            np_cave1: NoiseParams::new(0.0, 12.0, V3f::new(61.0, 61.0, 61.0), 52534, 3, 0.5, 2.0, 0),
            np_cave2: NoiseParams::new(0.0, 12.0, V3f::new(67.0, 67.0, 67.0), 10325, 3, 0.5, 2.0, 0),
            np_dungeons: NoiseParams::new(0.9, 0.5, V3f::new(500.0, 500.0, 500.0), 0, 2, 0.8, 2.0, 0),
        }
    }
}

impl MapgenFractalParams {
    /// Upstream `MapgenFractalParams::readParams`.
    pub fn read_params(&mut self, settings: &Settings) {
        if let Some(v) = settings.get_flag_str_no_ex("mgfractal_spflags", Some(FLAGDESC_MAPGEN_FRACTAL)) {
            self.spflags = v;
        }
        if let Some(v) = settings.get_float_no_ex("mgfractal_cave_width") {
            self.cave_width = v;
        }
        if let Some(v) = settings.get_s16_no_ex("mgfractal_large_cave_depth") {
            self.large_cave_depth = v;
        }
        if let Some(v) = settings.get_u16_no_ex("mgfractal_small_cave_num_min") {
            self.small_cave_num_min = v;
        }
        if let Some(v) = settings.get_u16_no_ex("mgfractal_small_cave_num_max") {
            self.small_cave_num_max = v;
        }
        if let Some(v) = settings.get_u16_no_ex("mgfractal_large_cave_num_min") {
            self.large_cave_num_min = v;
        }
        if let Some(v) = settings.get_u16_no_ex("mgfractal_large_cave_num_max") {
            self.large_cave_num_max = v;
        }
        if let Some(v) = settings.get_float_no_ex("mgfractal_large_cave_flooded") {
            self.large_cave_flooded = v;
        }
        if let Some(v) = settings.get_s16_no_ex("mgfractal_dungeon_ymin") {
            self.dungeon_ymin = v;
        }
        if let Some(v) = settings.get_s16_no_ex("mgfractal_dungeon_ymax") {
            self.dungeon_ymax = v;
        }
        if let Some(v) = settings.get_u16_no_ex("mgfractal_fractal") {
            self.fractal = v;
        }
        if let Some(v) = settings.get_u16_no_ex("mgfractal_iterations") {
            self.iterations = v;
        }

        if let Some(v) = settings.get_v3f_no_ex("mgfractal_scale") {
            if let Some(v) = v {
                self.scale = v;
            }
        }

        if let Some(v) = settings.get_v3f_no_ex("mgfractal_offset") {
            if let Some(v) = v {
                self.offset = v;
            }
        }

        if let Some(v) = settings.get_float_no_ex("mgfractal_slice_w") {
            self.slice_w = v;
        }
        if let Some(v) = settings.get_float_no_ex("mgfractal_julia_x") {
            self.julia_x = v;
        }
        if let Some(v) = settings.get_float_no_ex("mgfractal_julia_y") {
            self.julia_y = v;
        }
        if let Some(v) = settings.get_float_no_ex("mgfractal_julia_z") {
            self.julia_z = v;
        }
        if let Some(v) = settings.get_float_no_ex("mgfractal_julia_w") {
            self.julia_w = v;
        }

        let _ = settings.get_noise_params("mgfractal_np_seabed", &mut self.np_seabed);
        let _ = settings.get_noise_params("mgfractal_np_filler_depth", &mut self.np_filler_depth);
        let _ = settings.get_noise_params("mgfractal_np_cave1", &mut self.np_cave1);
        let _ = settings.get_noise_params("mgfractal_np_cave2", &mut self.np_cave2);
        let _ = settings.get_noise_params("mgfractal_np_dungeons", &mut self.np_dungeons);

        // Upstream clamps after reading
        self.iterations = std::cmp::max(self.iterations, 1);
    }

    /// Upstream `MapgenFractalParams::writeParams`.
    pub fn write_params(&self, settings: &mut Settings) {
        settings.set_flag_str("mgfractal_spflags", self.spflags, Some(FLAGDESC_MAPGEN_FRACTAL), u32::MAX);
        settings.set_float("mgfractal_cave_width", self.cave_width);
        settings.set_s16("mgfractal_large_cave_depth", self.large_cave_depth);
        settings.set_u16("mgfractal_small_cave_num_min", self.small_cave_num_min);
        settings.set_u16("mgfractal_small_cave_num_max", self.small_cave_num_max);
        settings.set_u16("mgfractal_large_cave_num_min", self.large_cave_num_min);
        settings.set_u16("mgfractal_large_cave_num_max", self.large_cave_num_max);
        settings.set_float("mgfractal_large_cave_flooded", self.large_cave_flooded);
        settings.set_s16("mgfractal_dungeon_ymin", self.dungeon_ymin);
        settings.set_s16("mgfractal_dungeon_ymax", self.dungeon_ymax);
        settings.set_u16("mgfractal_fractal", self.fractal);
        settings.set_u16("mgfractal_iterations", self.iterations);
        settings.set_v3f("mgfractal_scale", self.scale);
        settings.set_v3f("mgfractal_offset", self.offset);
        settings.set_float("mgfractal_slice_w", self.slice_w);
        settings.set_float("mgfractal_julia_x", self.julia_x);
        settings.set_float("mgfractal_julia_y", self.julia_y);
        settings.set_float("mgfractal_julia_z", self.julia_z);
        settings.set_float("mgfractal_julia_w", self.julia_w);

        settings.set_noise_params("mgfractal_np_seabed", &self.np_seabed);
        settings.set_noise_params("mgfractal_np_filler_depth", &self.np_filler_depth);
        settings.set_noise_params("mgfractal_np_cave1", &self.np_cave1);
        settings.set_noise_params("mgfractal_np_cave2", &self.np_cave2);
        settings.set_noise_params("mgfractal_np_dungeons", &self.np_dungeons);
    }
}

/// Upstream `MapgenFractal`.
pub type V2s16 = V2<i16>;

pub struct MapgenFractal {
    pub base: MapgenBase,

    pub c_stone: crate::mapnode::ContentT,
    pub c_water_source: crate::mapnode::ContentT,

    formula: u16,
    julia: bool,
    pub fractal: u16,
    pub iterations: u16,
    pub scale: V3f,
    pub offset: V3f,
    pub slice_w: f32,
    pub julia_x: f32,
    pub julia_y: f32,
    pub julia_z: f32,
    pub julia_w: f32,

    noise_seabed: Option<Noise>,
    pub noise_filler_depth: Noise,
}

impl MapgenFractal {
    /// Upstream `MapgenFractal::MapgenFractal`.
    pub fn new(
        params: &MapgenFractalParams,
        seed: i32,
        water_level: i16,
        csize: V3s16,
        c_stone: crate::mapnode::ContentT,
        c_water_source: crate::mapnode::ContentT,
    ) -> Result<Self, InvalidNoiseParamsException> {
        // 2D noise
        let noise_seabed = if params.spflags & MGFRACTAL_TERRAIN != 0 {
            Some(Noise::new(&params.np_seabed, seed, csize.x as u32, csize.z as u32, 1)?)
        } else {
            None
        };

        let noise_filler_depth =
            Noise::new(&params.np_filler_depth, seed, csize.x as u32, csize.z as u32, 1)?;

        let formula = fractal_formula(params.fractal);
        let julia = fractal_is_julia(params.fractal);

        Ok(MapgenFractal {
            base: MapgenBase::new(seed, water_level, 0, params.spflags, csize),
            c_stone,
            c_water_source,
            formula,
            julia,
            fractal: params.fractal,
            iterations: params.iterations,
            scale: params.scale,
            offset: params.offset,
            slice_w: params.slice_w,
            julia_x: params.julia_x,
            julia_y: params.julia_y,
            julia_z: params.julia_z,
            julia_w: params.julia_w,
            noise_seabed,
            noise_filler_depth,
        })
    }

    /// Upstream `MapgenFractal::getSpawnLevelAtPoint`.
    pub fn get_spawn_level_at_point(&self, p: V2s16) -> i32 {
        let mut solid_below = false; // Fractal node is present below to spawn on
        let mut air_count: u8 = 0; // Consecutive air nodes above a fractal node
        let mut search_start: i16 = 0; // No terrain search start

        // If terrain present, don't start search below terrain or water level
        if let Some(noise_seabed) = &self.noise_seabed {
            let seabed_level = noise_fractal_2d(
                &noise_seabed.np,
                p.x as f32,
                p.y as f32,
                self.base.seed,
            );
            search_start = mymax_i16(search_start, mymax_i16(seabed_level as i16, self.base.water_level));
        }

        let mut y = search_start;
        while y <= search_start.saturating_add(4096) {
            if self.get_fractal_at_point(p.x, y, p.y) {
                // Fractal node
                solid_below = true;
                air_count = 0;
            } else if solid_below {
                // Air above fractal node
                air_count += 1;
                // 3 and -2 to account for biome dust nodes
                if air_count == 3 {
                    return y as i32 - 2;
                }
            }
            y += 1;
        }

        MAX_MAP_GENERATION_LIMIT as i32 // Unsuitable spawn point
    }

    /// Upstream `MapgenFractal::makeChunk` (fractal/terrain stage; cave,
    /// biome, ore, decoration and lighting stages belong to the shared base
    /// mapgen / cavegen modules).
    pub fn make_chunk(&mut self, data: &mut BlockMakeData) -> i16 {
        self.base.generating = true;

        let (node_min, node_max, full_node_min, full_node_max) =
            chunk_bounds(data.blockpos_min, data.blockpos_max);
        self.base.node_min = node_min;
        self.base.node_max = node_max;
        self.base.full_node_min = full_node_min;
        self.base.full_node_max = full_node_max;

        self.base.blockseed = MapgenBase::get_block_seed2(full_node_min, self.base.seed);

        // Generate fractal and optional terrain
        let stone_surface_max_y = self.generate_terrain(data.vmanip, node_min, node_max);

        // Create heightmap
        self.base
            .update_heightmap(data.vmanip, data.nodedef, node_min, node_max);

        // Update liquids (only when terrain is generated, like upstream)
        if self.base.spflags & MGFRACTAL_TERRAIN != 0 {
            MapgenBase::update_liquid(
                data.vmanip,
                data.nodedef,
                &mut data.transforming_liquid,
                full_node_min,
                full_node_max,
            );
        }

        self.base.generating = false;
        stone_surface_max_y
    }

    /// Upstream `MapgenFractal::getFractalAtPoint` — all nine formulae
    /// including the Mandelbulb 4D with its `is_zero` divide-by-zero guards.
    pub fn get_fractal_at_point(&self, x: i16, y: i16, z: i16) -> bool {
        let (mut cx, mut cy, mut cz, mut cw, mut ox, mut oy, mut oz, mut ow);

        if self.julia {
            // Julia set
            cx = self.julia_x;
            cy = self.julia_y;
            cz = self.julia_z;
            cw = self.julia_w;
            ox = x as f32 / self.scale.x - self.offset.x;
            oy = y as f32 / self.scale.y - self.offset.y;
            oz = z as f32 / self.scale.z - self.offset.z;
            ow = self.slice_w;
        } else {
            // Mandelbrot set
            cx = x as f32 / self.scale.x - self.offset.x;
            cy = y as f32 / self.scale.y - self.offset.y;
            cz = z as f32 / self.scale.z - self.offset.z;
            cw = self.slice_w;
            ox = 0.0;
            oy = 0.0;
            oz = 0.0;
            ow = 0.0;
        }

        let mut nx;
        let mut ny;
        let mut nz;
        let mut nw;

        for _iter in 0..self.iterations {
            match self.formula {
                1 => {
                    // 4D "Roundy"
                    nx = sqr(ox) - sqr(oy) - sqr(oz) - sqr(ow) + cx;
                    ny = 2.0 * (ox * oy + oz * ow) + cy;
                    nz = 2.0 * (ox * oz + oy * ow) + cz;
                    nw = 2.0 * (ox * ow + oy * oz) + cw;
                }
                2 => {
                    // 4D "Squarry"
                    nx = sqr(ox) - sqr(oy) - sqr(oz) - sqr(ow) + cx;
                    ny = 2.0 * (ox * oy + oz * ow) + cy;
                    nz = 2.0 * (ox * oz + oy * ow) + cz;
                    nw = 2.0 * (ox * ow - oy * oz) + cw;
                }
                3 => {
                    // 4D "Mandy Cousin"
                    nx = sqr(ox) - sqr(oy) - sqr(oz) + sqr(ow) + cx;
                    ny = 2.0 * (ox * oy + oz * ow) + cy;
                    nz = 2.0 * (ox * oz + oy * ow) + cz;
                    nw = 2.0 * (ox * ow + oy * oz) + cw;
                }
                4 => {
                    // 4D "Variation"
                    nx = sqr(ox) - sqr(oy) - sqr(oz) - sqr(ow) + cx;
                    ny = 2.0 * (ox * oy + oz * ow) + cy;
                    nz = 2.0 * (ox * oz - oy * ow) + cz;
                    nw = 2.0 * (ox * ow + oy * oz) + cw;
                }
                5 => {
                    // 3D "Mandelbrot/Mandelbar"
                    nx = sqr(ox) - sqr(oy) - sqr(oz) + cx;
                    ny = 2.0 * ox * oy + cy;
                    nz = -2.0 * ox * oz + cz;
                    nw = 0.0;
                }
                6 => {
                    // 3D "Christmas Tree"
                    // Altering the formula here is necessary to avoid division
                    // by zero
                    if is_zero(oz) {
                        nx = sqr(ox) - sqr(oy) - sqr(oz) + cx;
                        ny = 2.0 * oy * ox + cy;
                        nz = 4.0 * oz * ox + cz;
                    } else {
                        let a = (2.0 * ox) / f32::hypot(ox, oy);
                        nx = sqr(ox) - sqr(oy) - sqr(oz) - sqr(ow) + cx;
                        ny = a * (oy * oy - oz * oz) + cy;
                        nz = a * 2.0 * oy * oz + cz;
                    }
                    nw = 0.0;
                }
                7 => {
                    // 3D "Mandelbulb"
                    if is_zero(oy) {
                        nx = sqr(ox) - sqr(oz) + cx;
                        ny = cy;
                        nz = -2.0 * oz * ox.abs() + cz;
                    } else {
                        let a = 1.0 - sqr(oz) / (sqr(ox) + sqr(oy));
                        nx = (sqr(ox) - sqr(oy)) * a + cx;
                        ny = 2.0 * ox * oy * a + cy;
                        nz = -2.0 * oz * f32::hypot(ox, oy) + cz;
                    }
                    nw = 0.0;
                }
                8 => {
                    // 3D "Cosine Mandelbulb"
                    if is_zero(oy) {
                        nx = 2.0 * ox * oz + cx;
                        ny = 4.0 * oy * oz + cy;
                        nz = sqr(oz) - sqr(ox) - sqr(oy) + cz;
                    } else {
                        let a = 2.0 * oz / f32::hypot(ox, oy);
                        nx = (sqr(ox) - sqr(oy)) * a + cx;
                        ny = 2.0 * ox * oy * a + cy;
                        nz = sqr(oz) - sqr(ox) - sqr(oy) + cz;
                    }
                    nw = 0.0;
                }
                // 9 and the upstream `default` case (which maps to 1)
                _ => {
                    // 4D "Mandelbulb"
                    let rxy = f32::hypot(ox, oy);
                    let rxyz = (sqr(ox) + sqr(oy) + sqr(oz)).sqrt();
                    if is_zero(ow) && is_zero(oz) {
                        nx = sqr(ox) - sqr(oy) + cx;
                        ny = 2.0 * ox * oy + cy;
                        nz = -2.0 * rxy * oz + cz;
                        nw = 2.0 * rxyz * ow + cw;
                    } else {
                        let a = 1.0 - sqr(ow) / sqr(rxyz);
                        let b = a * (1.0 - sqr(oz) / sqr(rxy));
                        nx = (sqr(ox) - sqr(oy)) * b + cx;
                        ny = 2.0 * ox * oy * b + cy;
                        nz = -2.0 * rxy * oz * a + cz;
                        nw = 2.0 * rxyz * ow + cw;
                    }
                }
            }

            if sqr(nx) + sqr(ny) + sqr(nz) + sqr(nw) > 4.0 {
                return false;
            }

            ox = nx;
            oy = ny;
            oz = nz;
            ow = nw;
        }

        true
    }

    /// Upstream `MapgenFractal::generateTerrain`.
    pub fn generate_terrain(
        &mut self,
        vm: &mut MMVManip,
        node_min: V3s16,
        node_max: V3s16,
    ) -> i16 {
        let n_air = MapNode::from_content(CONTENT_AIR);
        let n_stone = MapNode::from_content(self.c_stone);
        let n_water = MapNode::from_content(self.c_water_source);

        let mut stone_surface_max_y: i16 = -MAX_MAP_GENERATION_LIMIT;
        let mut index2d: u32 = 0;

        if let Some(noise_seabed) = &mut self.noise_seabed {
            noise_seabed.noise_map_2d_mut(node_min.x as f32, node_min.z as f32, None);
        }

        let ystride = self.base.csize.x as u32;

        let mut z = node_min.z;
        while z <= node_max.z {
            let mut y = node_min.y - 1;
            while y <= node_max.y + 1 {
                let mut vi = vm.m_area.index(node_min.x, y, z) as usize;
                let mut x = node_min.x;
                while x <= node_max.x {
                    if vm.m_data[vi].get_content() != crate::mapnode::CONTENT_IGNORE {
                        x += 1;
                        vi += 1;
                        index2d += 1;
                        continue;
                    }

                    let mut seabed_height: i16 = -MAX_MAP_GENERATION_LIMIT;
                    if let Some(noise_seabed) = &self.noise_seabed {
                        seabed_height = noise_seabed.result[index2d as usize] as i16;
                    }

                    if ((self.base.spflags & MGFRACTAL_TERRAIN) != 0 && y <= seabed_height)
                        || self.get_fractal_at_point(x, y, z)
                    {
                        vm.m_data[vi] = n_stone;
                        if y > stone_surface_max_y {
                            stone_surface_max_y = y;
                        }
                    } else if (self.base.spflags & MGFRACTAL_TERRAIN) != 0
                        && y <= self.base.water_level
                    {
                        vm.m_data[vi] = n_water;
                    } else {
                        vm.m_data[vi] = n_air;
                    }

                    x += 1;
                    vi += 1;
                    index2d += 1;
                }
                // Upstream index2d adjustment (see mapgen_v5): net no-op.
                index2d -= ystride;
                y += 1;
            }
            index2d += ystride;
            z += 1;
        }

        stone_surface_max_y
    }
}

fn mymax_i16(a: i16, b: i16) -> i16 {
    if a > b {
        a
    } else {
        b
    }
}
