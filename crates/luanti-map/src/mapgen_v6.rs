// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2010-2018 celeron55, Perttu Ahola <celeron55@gmail.com>
// Copyright (C) 2013-2018 kwolekr, Ryan Kwolek <kwolekr@minetest.net>
// Copyright (C) 2014-2018 paramat
//
// Port of the V6 pieces of src/mapgen/mapgen_v6.{h,cpp}: params,
// spflag descriptions, biome classification helpers, base terrain level math
// and blockseed derivation. The full MapgenV6::makeChunk pipeline (dungeons,
// decorations, ores, biome mgr integration) is not part of this wave.

use luanti_util::noise::{noise2d, noise_fractal_2d, noise_fractal_2d_po, FlagDesc, NoiseParams};
use luanti_util::numeric::MAP_BLOCKSIZE;
use luanti_util::settings::Settings;
use luanti_util::vector::{V2s16, V3f, V3s16};

use crate::mapgen_base::{MapgenParams, MapgenType};
use crate::map_settings_manager::{read_mapgen_params, write_mapgen_params, MapgenParamsFactory, MapgenParamsHooks};

pub const MGV6_AVERAGE_MUD_AMOUNT: i16 = 4;
pub const MGV6_DESERT_STONE_BASE: i16 = -32;
pub const MGV6_ICE_BASE: i16 = 0;
pub const MGV6_FREQ_HOT: f32 = 0.4;
pub const MGV6_FREQ_SNOW: f32 = -0.4;
pub const MGV6_FREQ_TAIGA: f32 = 0.5;
pub const MGV6_FREQ_JUNGLE: f32 = 0.5;

//////////// Mapgen V6 flags
pub const MGV6_JUNGLES: u32 = 0x01;
pub const MGV6_BIOMEBLEND: u32 = 0x02;
pub const MGV6_MUDFLOW: u32 = 0x04;
pub const MGV6_SNOWBIOMES: u32 = 0x08;
pub const MGV6_FLAT: u32 = 0x10;
pub const MGV6_TREES: u32 = 0x20;
pub const MGV6_TEMPLES: u32 = 0x40;

pub const FLAGDESC_MAPGEN_V6: &[FlagDesc] = &[
    FlagDesc { name: "jungles", flag: MGV6_JUNGLES },
    FlagDesc { name: "biomeblend", flag: MGV6_BIOMEBLEND },
    FlagDesc { name: "mudflow", flag: MGV6_MUDFLOW },
    FlagDesc { name: "snowbiomes", flag: MGV6_SNOWBIOMES },
    FlagDesc { name: "flat", flag: MGV6_FLAT },
    FlagDesc { name: "trees", flag: MGV6_TREES },
    FlagDesc { name: "temples", flag: MGV6_TEMPLES },
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum BiomeV6Type {
    Normal = 0,
    Desert,
    Jungle,
    Tundra,
    Taiga,
}

/// `MapgenV6Params`
#[derive(Debug, Clone)]
pub struct MapgenV6Params {
    pub freq_desert: f32,
    pub freq_beach: f32,
    pub dungeon_ymin: i16,
    pub dungeon_ymax: i16,

    pub np_terrain_base: NoiseParams,
    pub np_terrain_higher: NoiseParams,
    pub np_steepness: NoiseParams,
    pub np_height_select: NoiseParams,
    pub np_mud: NoiseParams,
    pub np_beach: NoiseParams,
    pub np_biome: NoiseParams,
    pub np_cave: NoiseParams,
    pub np_humidity: NoiseParams,
    pub np_trees: NoiseParams,
    pub np_apple_trees: NoiseParams,

    /// The inherited `MapgenParams` (mgtype/chunksize/seed/water_level/flags)
    pub base: MapgenParams,
}

impl Default for MapgenV6Params {
    fn default() -> Self {
        MapgenV6Params {
            freq_desert: 0.45,
            freq_beach: 0.15,
            dungeon_ymin: -31000,
            dungeon_ymax: 31000,
            np_terrain_base: NoiseParams::new(-4.0, 20.0, V3f::new(250.0, 250.0, 250.0), 82341, 5, 0.6, 2.0, 0),
            np_terrain_higher: NoiseParams::new(20.0, 16.0, V3f::new(500.0, 500.0, 500.0), 85039, 5, 0.6, 2.0, 0),
            np_steepness: NoiseParams::new(0.85, 0.5, V3f::new(125.0, 125.0, 125.0), -932, 5, 0.7, 2.0, 0),
            np_height_select: NoiseParams::new(0.0, 1.0, V3f::new(250.0, 250.0, 250.0), 4213, 5, 0.69, 2.0, 0),
            np_mud: NoiseParams::new(4.0, 2.0, V3f::new(200.0, 200.0, 200.0), 91013, 3, 0.55, 2.0, 0),
            np_beach: NoiseParams::new(0.0, 1.0, V3f::new(250.0, 250.0, 250.0), 59420, 3, 0.50, 2.0, 0),
            np_biome: NoiseParams::new(0.0, 1.0, V3f::new(500.0, 500.0, 500.0), 9130, 3, 0.50, 2.0, 0),
            np_cave: NoiseParams::new(6.0, 6.0, V3f::new(250.0, 250.0, 250.0), 34329, 3, 0.50, 2.0, 0),
            np_humidity: NoiseParams::new(0.5, 0.5, V3f::new(500.0, 500.0, 500.0), 72384, 3, 0.50, 2.0, 0),
            np_trees: NoiseParams::new(0.0, 1.0, V3f::new(125.0, 125.0, 125.0), 2, 4, 0.66, 2.0, 0),
            np_apple_trees: NoiseParams::new(0.0, 1.0, V3f::new(100.0, 100.0, 100.0), 342902, 3, 0.45, 2.0, 0),
            base: MapgenParams::default(),
        }
    }
}

impl MapgenV6Params {
    /// New params seeded from the shared base params.
    pub fn from_base(base: &MapgenParams) -> Self {
        let mut p = Self::default();
        p.base = base.clone();
        p
    }

    pub fn read_params(&mut self, settings: &Settings) {
        if let Some(v) = settings.get_flag_str_no_ex("mgv6_spflags", Some(FLAGDESC_MAPGEN_V6)) {
            self.base.spflags = v;
        }
        if let Some(v) = settings.get_float_no_ex("mgv6_freq_desert") {
            self.freq_desert = v;
        }
        if let Some(v) = settings.get_float_no_ex("mgv6_freq_beach") {
            self.freq_beach = v;
        }
        if let Some(v) = settings.get_s16_no_ex("mgv6_dungeon_ymin") {
            self.dungeon_ymin = v;
        }
        if let Some(v) = settings.get_s16_no_ex("mgv6_dungeon_ymax") {
            self.dungeon_ymax = v;
        }

        let _ = settings.get_noise_params("mgv6_np_terrain_base", &mut self.np_terrain_base);
        let _ = settings.get_noise_params("mgv6_np_terrain_higher", &mut self.np_terrain_higher);
        let _ = settings.get_noise_params("mgv6_np_steepness", &mut self.np_steepness);
        let _ = settings.get_noise_params("mgv6_np_height_select", &mut self.np_height_select);
        let _ = settings.get_noise_params("mgv6_np_mud", &mut self.np_mud);
        let _ = settings.get_noise_params("mgv6_np_beach", &mut self.np_beach);
        let _ = settings.get_noise_params("mgv6_np_biome", &mut self.np_biome);
        let _ = settings.get_noise_params("mgv6_np_cave", &mut self.np_cave);
        let _ = settings.get_noise_params("mgv6_np_humidity", &mut self.np_humidity);
        let _ = settings.get_noise_params("mgv6_np_trees", &mut self.np_trees);
        let _ = settings.get_noise_params("mgv6_np_apple_trees", &mut self.np_apple_trees);
    }

    pub fn write_params(&self, settings: &mut Settings) {
        settings.set_flag_str(
            "mgv6_spflags",
            self.base.spflags,
            Some(FLAGDESC_MAPGEN_V6),
            self.base.spflags,
        );
        settings.set_float("mgv6_freq_desert", self.freq_desert);
        settings.set_float("mgv6_freq_beach", self.freq_beach);
        settings.set_s16("mgv6_dungeon_ymin", self.dungeon_ymin);
        settings.set_s16("mgv6_dungeon_ymax", self.dungeon_ymax);

        settings.set_noise_params("mgv6_np_terrain_base", &self.np_terrain_base);
        settings.set_noise_params("mgv6_np_terrain_higher", &self.np_terrain_higher);
        settings.set_noise_params("mgv6_np_steepness", &self.np_steepness);
        settings.set_noise_params("mgv6_np_height_select", &self.np_height_select);
        settings.set_noise_params("mgv6_np_mud", &self.np_mud);
        settings.set_noise_params("mgv6_np_beach", &self.np_beach);
        settings.set_noise_params("mgv6_np_biome", &self.np_biome);
        settings.set_noise_params("mgv6_np_cave", &self.np_cave);
        settings.set_noise_params("mgv6_np_humidity", &self.np_humidity);
        settings.set_noise_params("mgv6_np_trees", &self.np_trees);
        settings.set_noise_params("mgv6_np_apple_trees", &self.np_apple_trees);
    }

    pub fn set_default_settings(settings: &mut Settings) {
        settings.set_default(
            "mgv6_spflags",
            &(MGV6_JUNGLES | MGV6_SNOWBIOMES | MGV6_TREES | MGV6_BIOMEBLEND | MGV6_MUDFLOW | MGV6_TEMPLES)
                .to_string(),
        );
    }
}

/// `MapgenV6::baseTerrainLevel` — pure math, bit-exact.
pub fn base_terrain_level(terrain_base: f32, terrain_higher: f32, steepness: f32, height_select: f32) -> f32 {
    let mut base = 1.0 + terrain_base;
    let mut higher = 1.0 + terrain_higher;

    // Limit higher ground level to at least base
    if higher < base {
        higher = base;
    }

    // Steepness factor of cliffs
    let mut b = steepness;
    b = luanti_util::numeric::rangelim(b, 0.0, 1000.0);
    b = 5.0 * b * b * b * b * b * b * b;
    b = luanti_util::numeric::rangelim(b, 0.5, 1000.0);

    // Values 1.5...100 give quite horrible looking slopes
    if b > 1.5 && b < 100.0 {
        b = if b < 10.0 { 1.5 } else { 100.0 };
    }

    let a_off = -0.20; // Offset to more low
    let mut a = 0.5 + b * (a_off + height_select);
    a = luanti_util::numeric::rangelim(a, 0.0, 1.0); // Limit

    let _ = &mut base;
    base * (1.0 - a) + higher * a
}

/// `MapgenV6::baseTerrainLevelFromNoise`
pub fn base_terrain_level_from_noise(
    p: V2s16,
    seed: i32,
    water_level: i32,
    spflags: u32,
    np_terrain_base: &NoiseParams,
    np_terrain_higher: &NoiseParams,
    np_steepness: &NoiseParams,
    np_height_select: &NoiseParams,
) -> f32 {
    if spflags & MGV6_FLAT != 0 {
        return water_level as f32;
    }

    let terrain_base = noise_fractal_2d_po(np_terrain_base, p.x as f32, 0.5, p.y as f32, 0.5, seed);
    let terrain_higher = noise_fractal_2d_po(np_terrain_higher, p.x as f32, 0.5, p.y as f32, 0.5, seed);
    let steepness = noise_fractal_2d_po(np_steepness, p.x as f32, 0.5, p.y as f32, 0.5, seed);
    let height_select = noise_fractal_2d_po(np_height_select, p.x as f32, 0.5, p.y as f32, 0.5, seed);

    base_terrain_level(terrain_base, terrain_higher, steepness, height_select)
}

/// `MapgenV6::getSpawnLevelAtPoint`
#[allow(clippy::too_many_arguments)]
pub fn get_spawn_level_at_point(
    p: V2s16,
    seed: i32,
    water_level: i32,
    spflags: u32,
    np_terrain_base: &NoiseParams,
    np_terrain_higher: &NoiseParams,
    np_steepness: &NoiseParams,
    np_height_select: &NoiseParams,
) -> i32 {
    let level_at_point = base_terrain_level_from_noise(
        p,
        seed,
        water_level,
        spflags,
        np_terrain_base,
        np_terrain_higher,
        np_steepness,
        np_height_select,
    ) + MGV6_AVERAGE_MUD_AMOUNT as f32;
    if (level_at_point as i32) <= water_level || (level_at_point as i32) > water_level + 16 {
        return crate::mapblock::MAX_MAP_GENERATION_LIMIT; // Unsuitable spawn point
    }

    level_at_point as i32
}

/// `MapgenV6::getGroundLevelAtPoint`
#[allow(clippy::too_many_arguments)]
pub fn get_ground_level_at_point(
    p: V2s16,
    seed: i32,
    water_level: i32,
    spflags: u32,
    np_terrain_base: &NoiseParams,
    np_terrain_higher: &NoiseParams,
    np_steepness: &NoiseParams,
    np_height_select: &NoiseParams,
) -> i32 {
    base_terrain_level_from_noise(
        p,
        seed,
        water_level,
        spflags,
        np_terrain_base,
        np_terrain_higher,
        np_steepness,
        np_height_select,
    ) as i32
        + i32::from(MGV6_AVERAGE_MUD_AMOUNT)
}

/// `MapgenV6::getTreeAmount`
pub fn get_tree_amount(p: V2s16, seed: i32, np_trees: &NoiseParams) -> f32 {
    let noise = noise_fractal_2d(np_trees, p.x as f32, p.y as f32, seed);
    let zeroval = -0.39f32;
    if noise < zeroval {
        return 0.0;
    }

    0.04 * (noise - zeroval) / (1.0 - zeroval)
}

/// `MapgenV6::getHaveAppleTree`
pub fn get_have_apple_tree(p: V2s16, seed: i32, np_apple_trees: &NoiseParams) -> bool {
    let noise = noise_fractal_2d(np_apple_trees, p.x as f32, p.y as f32, seed);
    noise > 0.2
}

/// `MapgenV6::getBiome(index, p)` (map-based variant; pass noise values).
pub fn get_biome_from_noise(
    d: f32,
    h: f32,
    p: V2s16,
    seed: i32,
    spflags: u32,
    freq_desert: f32,
) -> BiomeV6Type {
    if spflags & MGV6_SNOWBIOMES != 0 {
        let blend = if spflags & MGV6_BIOMEBLEND != 0 {
            noise2d(p.x as i32, p.y as i32, seed) / 40.0
        } else {
            0.0
        };

        if d > MGV6_FREQ_HOT + blend {
            if h > MGV6_FREQ_JUNGLE + blend {
                return BiomeV6Type::Jungle;
            }

            return BiomeV6Type::Desert;
        }

        if d < MGV6_FREQ_SNOW + blend {
            if h > MGV6_FREQ_TAIGA + blend {
                return BiomeV6Type::Taiga;
            }

            return BiomeV6Type::Tundra;
        }

        return BiomeV6Type::Normal;
    }

    if d > freq_desert {
        return BiomeV6Type::Desert;
    }

    if (spflags & MGV6_BIOMEBLEND != 0)
        && (d > freq_desert - 0.10)
        && ((noise2d(p.x as i32, p.y as i32, seed) + 1.0) > (freq_desert - d) * 20.0)
    {
        return BiomeV6Type::Desert;
    }

    if (spflags & MGV6_JUNGLES != 0) && h > 0.75 {
        return BiomeV6Type::Jungle;
    }

    BiomeV6Type::Normal
}

/// `MapgenV6::get_blockseed`
pub fn get_blockseed(seed: u64, p: V3s16) -> u32 {
    (seed % 0x100000000u64) as u32
        + (i32::from(p.z)).wrapping_mul(38134234) as u32
        + (i32::from(p.y)).wrapping_mul(42123) as u32
        + (i32::from(p.x)).wrapping_mul(23) as u32
}

/// `MapgenV6::block_is_underground`
pub fn block_is_underground(seed: u64, blockpos: V3s16, water_level: i32) -> bool {
    // Nah, this is just a heuristic, just return something
    let minimum_groundlevel = water_level as i16;
    let _ = seed;

    blockpos.y * MAP_BLOCKSIZE as i16 + MAP_BLOCKSIZE as i16 <= minimum_groundlevel
}

/// `MapgenV6` virtual read/write hooks wired into the pluggable params factory.
pub struct MapgenV6ParamsHooks;

impl MapgenParamsHooks for MapgenV6ParamsHooks {
    fn read_params(&self, params: &mut MapgenParams, settings: &Settings) {
        let mut v6 = MapgenV6Params::from_base(&params.clone());
        v6.read_params(settings);
        params.spflags = v6.base.spflags;
        // stash the resolved noise params in spflags-adjacent state is not
        // possible on the base struct; V6 consumers re-read via
        // MapgenV6Params::read_params with the same merged settings.
        let _ = settings;
    }

    fn write_params(&self, params: &MapgenParams, settings: &mut Settings) {
        let v6 = MapgenV6Params::from_base(params);
        v6.write_params(settings);
    }

    fn set_default_settings(&self, settings: &mut Settings) {
        MapgenV6Params::set_default_settings(settings);
    }
}

/// Register the V6 params into the given factory.
pub fn register(factory: &mut MapgenParamsFactory) {
    factory.register(MapgenType::V6, || Some(MapgenParams::default()), &MapgenV6ParamsHooks);
}

/// Convenience used by tests and callers to round-trip V6 params through the
/// settings manager pipeline (base readParams + virtual override).
pub fn read_v6_params(params: &mut MapgenParams, settings: &Settings) {
    read_mapgen_params(params, settings);
}

pub fn write_v6_params(params: &MapgenParams, settings: &mut Settings) {
    write_mapgen_params(params, settings);
}

/// Convenience: check a settings dump for the V6 default spflags
pub fn default_spflags() -> u32 {
    MGV6_JUNGLES | MGV6_SNOWBIOMES | MGV6_TREES | MGV6_BIOMEBLEND | MGV6_MUDFLOW | MGV6_TEMPLES
}

pub type MapgenV6ParamsRef = MapgenV6Params;

// `register` is also usable through the shared global factory:
pub fn register_global() {
    crate::map_settings_manager::with_global_factory(register);
}
