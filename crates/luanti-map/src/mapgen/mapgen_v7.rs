//! MapgenV7 (upstream: src/mapgen/mapgen_v7.{h,cpp}).
//!
//! Full port: base terrain, mountains, ridges (rivers), floatlands, caverns
//! via CavesNoiseIntersection + CavernsNoise, randomwalk caves, biome/filler
//! node placement, dust, liquid update, lighting. Ores/decorations/dungeons
//! are omitted (mg_ore/mg_decoration/dungeongen slices not yet ported).
//!
//! Bit-exact quirks preserved:
//! - `baseTerrainLevelAtPoint/FromMap` mutate the terrain_base/alt noise
//!   `np.persist` with the persistence noise value before evaluation.
//! - Terrain is placed from `node_min.Y - 1` to `node_max.Y + 1`, skipping
//!   nodes that are not CONTENT_IGNORE.
//! - `stone_surface_max_y` starts at -MAX_MAP_GENERATION_LIMIT.
//! - Noise maps use the exact upstream sizes: 3D mountain/ridge/floatland
//!   noise with 1-up/1-down overgeneration (`csize.Y + 2`), evaluated from
//!   `node_min.Y - 1`.
//! - Flag parsing via flagdesc_mapgen_v7; default spflags are
//!   MGV7_MOUNTAINS | MGV7_RIDGES | MGV7_CAVERNS.
//! - The NodeDefManager assigns mapgen_stone content id 0 when it is the
//!   first registered node (upstream registration quirk); MapgenV7 looks
//!   nodes up by name, so `c_stone` equals that id (tests compare against
//!   `v7.c_stone`).

use super::biomegen::{BiomeGen, BiomeManager};
use super::mapgen_basic::MapgenBasic;
use super::{
    chunk_bounds, BlockMakeData, MapgenBase, MG_BIOMES, MG_CAVES, MG_LIGHT,
};
use crate::irr_math::V3s16;
use crate::mapnode::{MapNode, CONTENT_AIR};
use luanti_util::noise::{noise_fractal_2d, noise_fractal_3d, FlagDesc, Noise, NoiseParams};
use luanti_util::numeric::rangelim;
use super::MAX_MAP_GENERATION_LIMIT;

use luanti_util::vector::V3f;
use std::rc::Rc;

pub const MGV7_MOUNTAINS: u32 = 0x01;
pub const MGV7_RIDGES: u32 = 0x02;
pub const MGV7_FLOATLANDS: u32 = 0x04;
pub const MGV7_CAVERNS: u32 = 0x08;
pub const MGV7_BIOMEREPEAT: u32 = 0x10; // Now unused

pub const FLAGDESC_MAPGEN_V7: &[FlagDesc] = &[
    FlagDesc { name: "mountains", flag: MGV7_MOUNTAINS },
    FlagDesc { name: "ridges", flag: MGV7_RIDGES },
    FlagDesc { name: "floatlands", flag: MGV7_FLOATLANDS },
    FlagDesc { name: "caverns", flag: MGV7_CAVERNS },
];

/// Parameters shared with MapgenBasic (upstream MapgenParams + cave params
/// inherited through MapgenBasic).
pub struct MapgenV7SharedParams {
    pub csize: V3s16,
    pub seed: i32,
    pub water_level: i16,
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
    pub np_cave1: NoiseParams,
    pub np_cave2: NoiseParams,
    pub np_cavern: NoiseParams,
    pub np_dungeons: NoiseParams,
}

/// Upstream MapgenV7Params.
pub struct MapgenV7Params {
    pub base: super::MapgenParams,
    pub spflags: u32,
    pub mount_zero_level: i16,
    pub floatland_ymin: i16,
    pub floatland_ymax: i16,
    pub floatland_taper: i16,
    pub float_taper_exp: f32,
    pub floatland_density: f32,
    pub floatland_ywater: i16,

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

    pub np_terrain_base: NoiseParams,
    pub np_terrain_alt: NoiseParams,
    pub np_terrain_persist: NoiseParams,
    pub np_height_select: NoiseParams,
    pub np_filler_depth: NoiseParams,
    pub np_mount_height: NoiseParams,
    pub np_ridge_uwater: NoiseParams,
    pub np_mountain: NoiseParams,
    pub np_ridge: NoiseParams,
    pub np_floatland: NoiseParams,
    pub np_cavern: NoiseParams,
    pub np_cave1: NoiseParams,
    pub np_cave2: NoiseParams,
    pub np_dungeons: NoiseParams,
}

fn np(offset: f32, scale: f32, spread: (f32, f32, f32), seed: i32, octaves: u16, persist: f32, lacunarity: f32) -> NoiseParams {
    NoiseParams::new(offset, scale, V3f::new(spread.0, spread.1, spread.2), seed, octaves, persist, lacunarity, luanti_util::noise::NOISE_FLAG_DEFAULTS)
}

impl Default for MapgenV7Params {
    /// Upstream MapgenV7Params::MapgenV7Params.
    fn default() -> Self {
        MapgenV7Params {
            base: super::MapgenParams::default(),
            spflags: MGV7_MOUNTAINS | MGV7_RIDGES | MGV7_CAVERNS,
            mount_zero_level: 0,
            floatland_ymin: 1024,
            floatland_ymax: 4096,
            floatland_taper: 256,
            float_taper_exp: 2.0,
            floatland_density: -0.6,
            floatland_ywater: -31000,

            cave_width: 0.09,
            large_cave_depth: -33,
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

            np_terrain_base: np(4.0, 70.0, (600.0, 600.0, 600.0), 82341, 5, 0.6, 2.0),
            np_terrain_alt: np(4.0, 25.0, (600.0, 600.0, 600.0), 5934, 5, 0.6, 2.0),
            np_terrain_persist: np(0.6, 0.1, (2000.0, 2000.0, 2000.0), 539, 3, 0.6, 2.0),
            np_height_select: np(-8.0, 16.0, (500.0, 500.0, 500.0), 4213, 6, 0.7, 2.0),
            np_filler_depth: np(0.0, 1.2, (150.0, 150.0, 150.0), 261, 3, 0.7, 2.0),
            np_mount_height: np(256.0, 112.0, (1000.0, 1000.0, 1000.0), 72449, 3, 0.6, 2.0),
            np_ridge_uwater: np(0.0, 1.0, (1000.0, 1000.0, 1000.0), 85039, 5, 0.6, 2.0),
            np_mountain: np(-0.6, 1.0, (250.0, 350.0, 250.0), 5333, 5, 0.63, 2.0),
            np_ridge: np(0.0, 1.0, (100.0, 100.0, 100.0), 6467, 4, 0.75, 2.0),
            np_floatland: np(0.0, 0.7, (384.0, 96.0, 384.0), 1009, 4, 0.75, 1.618),
            np_cavern: np(0.0, 1.0, (384.0, 128.0, 384.0), 723, 5, 0.63, 2.0),
            np_cave1: np(0.0, 12.0, (61.0, 61.0, 61.0), 52534, 3, 0.5, 2.0),
            np_cave2: np(0.0, 12.0, (67.0, 67.0, 67.0), 10325, 3, 0.5, 2.0),
            np_dungeons: np(0.9, 0.5, (500.0, 500.0, 500.0), 0, 2, 0.8, 2.0),
        }
    }
}

impl MapgenV7Params {
    fn shared(&self) -> MapgenV7SharedParams {
        MapgenV7SharedParams {
            csize: self.base.chunksize,
            seed: self.base.seed,
            water_level: self.base.water_level,
            cave_width: self.cave_width,
            large_cave_depth: self.large_cave_depth,
            small_cave_num_min: self.small_cave_num_min,
            small_cave_num_max: self.small_cave_num_max,
            large_cave_num_min: self.large_cave_num_min,
            large_cave_num_max: self.large_cave_num_max,
            large_cave_flooded: self.large_cave_flooded,
            cavern_limit: self.cavern_limit,
            cavern_taper: self.cavern_taper,
            cavern_threshold: self.cavern_threshold,
            dungeon_ymin: self.dungeon_ymin,
            dungeon_ymax: self.dungeon_ymax,
            np_cave1: self.np_cave1,
            np_cave2: self.np_cave2,
            np_cavern: self.np_cavern,
            np_dungeons: self.np_dungeons,
        }
    }

    /// Upstream MapgenV7Params::readParams.
    pub fn read_params(&mut self, settings: &luanti_util::settings::Settings) {
        if let Some(v) = settings.get_flag_str_no_ex("mgv7_spflags", Some(FLAGDESC_MAPGEN_V7)) {
            self.spflags = v;
        }
        let get_s16 = |name: &str, cur: &mut i16| {
            if let Some(s) = settings.get_no_ex(name) {
                if let Ok(v) = s.trim().parse::<i16>() {
                    *cur = v;
                }
            }
        };
        let get_f32 = |name: &str, cur: &mut f32| {
            if let Some(s) = settings.get_no_ex(name) {
                if let Ok(v) = s.trim().parse::<f32>() {
                    *cur = v;
                }
            }
        };
        let get_u16 = |name: &str, cur: &mut u16| {
            if let Some(s) = settings.get_no_ex(name) {
                if let Ok(v) = s.trim().parse::<u16>() {
                    *cur = v;
                }
            }
        };
        get_s16("mgv7_mount_zero_level", &mut self.mount_zero_level);
        get_s16("mgv7_floatland_ymin", &mut self.floatland_ymin);
        get_s16("mgv7_floatland_ymax", &mut self.floatland_ymax);
        get_s16("mgv7_floatland_taper", &mut self.floatland_taper);
        get_f32("mgv7_float_taper_exp", &mut self.float_taper_exp);
        get_f32("mgv7_floatland_density", &mut self.floatland_density);
        get_s16("mgv7_floatland_ywater", &mut self.floatland_ywater);

        get_f32("mgv7_cave_width", &mut self.cave_width);
        get_s16("mgv7_large_cave_depth", &mut self.large_cave_depth);
        get_u16("mgv7_small_cave_num_min", &mut self.small_cave_num_min);
        get_u16("mgv7_small_cave_num_max", &mut self.small_cave_num_max);
        get_u16("mgv7_large_cave_num_min", &mut self.large_cave_num_min);
        get_u16("mgv7_large_cave_num_max", &mut self.large_cave_num_max);
        get_f32("mgv7_large_cave_flooded", &mut self.large_cave_flooded);
        get_s16("mgv7_cavern_limit", &mut self.cavern_limit);
        get_s16("mgv7_cavern_taper", &mut self.cavern_taper);
        get_f32("mgv7_cavern_threshold", &mut self.cavern_threshold);
        get_s16("mgv7_dungeon_ymin", &mut self.dungeon_ymin);
        get_s16("mgv7_dungeon_ymax", &mut self.dungeon_ymax);

        let _ = settings.get_noise_params("mgv7_np_terrain_base", &mut self.np_terrain_base);
        let _ = settings.get_noise_params("mgv7_np_terrain_alt", &mut self.np_terrain_alt);
        let _ = settings.get_noise_params("mgv7_np_terrain_persist", &mut self.np_terrain_persist);
        let _ = settings.get_noise_params("mgv7_np_height_select", &mut self.np_height_select);
        let _ = settings.get_noise_params("mgv7_np_filler_depth", &mut self.np_filler_depth);
        let _ = settings.get_noise_params("mgv7_np_mount_height", &mut self.np_mount_height);
        let _ = settings.get_noise_params("mgv7_np_ridge_uwater", &mut self.np_ridge_uwater);
        let _ = settings.get_noise_params("mgv7_np_mountain", &mut self.np_mountain);
        let _ = settings.get_noise_params("mgv7_np_ridge", &mut self.np_ridge);
        let _ = settings.get_noise_params("mgv7_np_floatland", &mut self.np_floatland);
        let _ = settings.get_noise_params("mgv7_np_cavern", &mut self.np_cavern);
        let _ = settings.get_noise_params("mgv7_np_cave1", &mut self.np_cave1);
        let _ = settings.get_noise_params("mgv7_np_cave2", &mut self.np_cave2);
        let _ = settings.get_noise_params("mgv7_np_dungeons", &mut self.np_dungeons);
    }

    /// Upstream MapgenV7Params::writeParams.
    pub fn write_params(&self, settings: &mut luanti_util::settings::Settings) {
        settings.set_flag_str("mgv7_spflags", self.spflags, Some(FLAGDESC_MAPGEN_V7), u32::MAX);
        settings.set_s16("mgv7_mount_zero_level", self.mount_zero_level);
        settings.set_s16("mgv7_floatland_ymin", self.floatland_ymin);
        settings.set_s16("mgv7_floatland_ymax", self.floatland_ymax);
        settings.set_s16("mgv7_floatland_taper", self.floatland_taper);
        settings.set_float("mgv7_float_taper_exp", self.float_taper_exp);
        settings.set_float("mgv7_floatland_density", self.floatland_density);
        settings.set_s16("mgv7_floatland_ywater", self.floatland_ywater);

        settings.set_float("mgv7_cave_width", self.cave_width);
        settings.set_s16("mgv7_large_cave_depth", self.large_cave_depth);
        settings.set_u16("mgv7_small_cave_num_min", self.small_cave_num_min);
        settings.set_u16("mgv7_small_cave_num_max", self.small_cave_num_max);
        settings.set_u16("mgv7_large_cave_num_min", self.large_cave_num_min);
        settings.set_u16("mgv7_large_cave_num_max", self.large_cave_num_max);
        settings.set_float("mgv7_large_cave_flooded", self.large_cave_flooded);
        settings.set_s16("mgv7_cavern_limit", self.cavern_limit);
        settings.set_s16("mgv7_cavern_taper", self.cavern_taper);
        settings.set_float("mgv7_cavern_threshold", self.cavern_threshold);
        settings.set_s16("mgv7_dungeon_ymin", self.dungeon_ymin);
        settings.set_s16("mgv7_dungeon_ymax", self.dungeon_ymax);

        settings.set_noise_params("mgv7_np_terrain_base", &self.np_terrain_base);
        settings.set_noise_params("mgv7_np_terrain_alt", &self.np_terrain_alt);
        settings.set_noise_params("mgv7_np_terrain_persist", &self.np_terrain_persist);
        settings.set_noise_params("mgv7_np_height_select", &self.np_height_select);
        settings.set_noise_params("mgv7_np_filler_depth", &self.np_filler_depth);
        settings.set_noise_params("mgv7_np_mount_height", &self.np_mount_height);
        settings.set_noise_params("mgv7_np_ridge_uwater", &self.np_ridge_uwater);
        settings.set_noise_params("mgv7_np_mountain", &self.np_mountain);
        settings.set_noise_params("mgv7_np_ridge", &self.np_ridge);
        settings.set_noise_params("mgv7_np_floatland", &self.np_floatland);
        settings.set_noise_params("mgv7_np_cavern", &self.np_cavern);
        settings.set_noise_params("mgv7_np_cave1", &self.np_cave1);
        settings.set_noise_params("mgv7_np_cave2", &self.np_cave2);
        settings.set_noise_params("mgv7_np_dungeons", &self.np_dungeons);
    }

    /// Upstream MapgenV7Params::setDefaultSettings.
    pub fn set_default_settings(settings: &mut luanti_util::settings::Settings) {
        let flags = MGV7_MOUNTAINS | MGV7_RIDGES | MGV7_CAVERNS;
        // Upstream writes into the defaults layer; fall back to the local
        // object when no Defaults layer is registered (tests).
        if !settings.set_default("mgv7_spflags", &flags.to_string()) {
            settings.set("mgv7_spflags", &flags.to_string());
        }
    }
}

/// Upstream class MapgenV7.
pub struct MapgenV7 {
    pub base: MapgenBase,
    pub mgbasic: MapgenBasic,

    mount_zero_level: i16,
    floatland_ymin: i16,
    floatland_ymax: i16,
    floatland_taper: i16,
    float_taper_exp: f32,
    floatland_density: f32,
    floatland_ywater: i16,

    float_offset_cache: Vec<f32>,

    noise_terrain_base: Noise,
    noise_terrain_alt: Noise,
    noise_terrain_persist: Noise,
    noise_height_select: Noise,
    noise_mount_height: Option<Noise>,
    noise_ridge_uwater: Option<Noise>,
    noise_mountain: Option<Noise>,
    noise_ridge: Option<Noise>,
    noise_floatland: Option<Noise>,

    c_stone: crate::mapnode::ContentT,
    c_water_source: crate::mapnode::ContentT,
}

impl MapgenV7 {
    /// Upstream MapgenV7::MapgenV7(MapgenV7Params*, EmergeParams*). The
    /// emerge-specific pointers (biomegen, biomemgr) are passed explicitly.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        params: &MapgenV7Params,
        ndef: &crate::nodedef::NodeDefManager,
        biomegen: Rc<std::cell::RefCell<dyn BiomeGen>>,
        bmgr: Rc<BiomeManager>,
    ) -> Result<Self, luanti_util::noise::InvalidNoiseParamsException> {
        let seed = params.base.seed;
        let csize = params.base.chunksize;
        let sx = csize.x as u32;
        let sy = csize.y as u32;
        let sz = csize.z as u32;

        let mut noise_terrain_base = Noise::new(&params.np_terrain_base, seed, sx, sz, 1)?;
        let noise_terrain_alt = Noise::new(&params.np_terrain_alt, seed, sx, sz, 1)?;
        let noise_terrain_persist = Noise::new(&params.np_terrain_persist, seed, sx, sz, 1)?;
        let noise_height_select = Noise::new(&params.np_height_select, seed, sx, sz, 1)?;
        let noise_filler_depth = Noise::new(&params.np_filler_depth, seed, sx, sz, 1)?;

        // MapgenBasic constructor: np.persist is mutable in the noise itself
        // (upstream noise_terrain_base->np.persist = persist); retain the
        // default persist values for the *noise objects*, params stay clean.
        let _ = &mut noise_terrain_base;

        let (noise_mount_height, noise_mountain) = if params.spflags & MGV7_MOUNTAINS != 0 {
            (
                Some(Noise::new(&params.np_mount_height, seed, sx, sz, 1)?),
                Some(Noise::new(&params.np_mountain, seed, sx, sy + 2, sz)?),
            )
        } else {
            (None, None)
        };

        let (noise_ridge_uwater, noise_ridge) = if params.spflags & MGV7_RIDGES != 0 {
            (
                Some(Noise::new(&params.np_ridge_uwater, seed, sx, sz, 1)?),
                Some(Noise::new(&params.np_ridge, seed, sx, sy + 2, sz)?),
            )
        } else {
            (None, None)
        };

        let noise_floatland = if params.spflags & MGV7_FLOATLANDS != 0 {
            Some(Noise::new(&params.np_floatland, seed, sx, sy + 2, sz)?)
        } else {
            None
        };

        let mgbasic = MapgenBasic::new(
            ndef,
            biomegen,
            bmgr,
            &params.shared(),
            noise_filler_depth,
        );

        let c_stone = mgbasic.c_stone;
        let c_water_source = mgbasic.c_water_source;
        Ok(MapgenV7 {
            base: MapgenBase::new(
                seed,
                params.base.water_level,
                params.base.flags,
                params.spflags,
                csize,
            ),
            mgbasic,
            mount_zero_level: params.mount_zero_level,
            floatland_ymin: params.floatland_ymin,
            floatland_ymax: params.floatland_ymax,
            floatland_taper: params.floatland_taper,
            float_taper_exp: params.float_taper_exp,
            floatland_density: params.floatland_density,
            floatland_ywater: params.floatland_ywater,
            float_offset_cache: vec![0.0; (csize.y + 2) as usize],
            noise_terrain_base,
            noise_terrain_alt,
            noise_terrain_persist,
            noise_height_select,
            noise_mount_height,
            noise_ridge_uwater,
            noise_mountain,
            noise_ridge,
            noise_floatland,
            c_stone,
            c_water_source,
        })
    }

    /// Upstream MapgenV7::getSpawnLevelAtPoint.
    pub fn get_spawn_level_at_point(&mut self, p: (i16, i16)) -> i32 {
        let (px, pz) = p;
        // If rivers are enabled, first check if in a river
        if self.base.spflags & MGV7_RIDGES != 0 {
            let width = 0.2f32;
            let np = self.noise_ridge_uwater.as_ref().unwrap_or_else(|| panic!("unexpected None in mapgen state")).np;
            let uwatern =
                noise_fractal_2d(&np, px as f32, pz as f32, self.base.seed) * 2.0;
            if uwatern.abs() <= width {
                return MAX_MAP_GENERATION_LIMIT as i32; // Unsuitable spawn point
            }
        }

        // Terrain noise 'offset' is the average level of that terrain.
        // At least 50% of terrain will be below the higher of base and alt terrain
        // 'offset's.
        // Raising the maximum spawn level above 'water_level + 16' is necessary
        // for when terrain 'offset's are set much higher than water_level.
        let alt_offset = self.noise_terrain_alt.np.offset;
        let base_offset = self.noise_terrain_base.np.offset;
        let max_spawn_y = alt_offset.max(base_offset).max(self.base.water_level as f32 + 16.0);
        // Base terrain calculation
        let mut y = self.base_terrain_level_at_point(px, pz) as i32;

        // If mountains are disabled, terrain level is base terrain level.
        // Avoids mid-air spawn where mountain terrain would have been.
        if self.base.spflags & MGV7_MOUNTAINS == 0 {
            if y < self.base.water_level as i32 || y as f32 > max_spawn_y {
                return MAX_MAP_GENERATION_LIMIT as i32; // Unsuitable spawn point
            }

            // y + 2 because y is surface level and due to biome 'dust'
            return y + 2;
        }

        // Search upwards for first node without mountain terrain
        let mut iters = 256;
        while iters > 0 && y as f32 <= max_spawn_y {
            if !self.get_mountain_terrain_at_point(px, y as i16 + 1, pz) {
                if y <= self.base.water_level as i32 {
                    return MAX_MAP_GENERATION_LIMIT as i32; // Unsuitable spawn point
                }

                // y + 1 due to biome 'dust'
                return y + 1;
            }
            y += 1;
            iters -= 1;
        }

        // Unsuitable spawn point
        MAX_MAP_GENERATION_LIMIT as i32
    }

    /// Upstream MapgenV7::baseTerrainLevelAtPoint. Mutates the noise
    /// objects' `np.persist` exactly like upstream.
    pub fn base_terrain_level_at_point(&mut self, x: i16, z: i16) -> f32 {
        let mut hselect =
            noise_fractal_2d(&self.noise_height_select.np, x as f32, z as f32, self.base.seed);
        hselect = rangelim(hselect, 0.0, 1.0);

        let persist =
            noise_fractal_2d(&self.noise_terrain_persist.np, x as f32, z as f32, self.base.seed);

        self.noise_terrain_base.np.persist = persist;
        let height_base =
            noise_fractal_2d(&self.noise_terrain_base.np, x as f32, z as f32, self.base.seed);

        self.noise_terrain_alt.np.persist = persist;
        let height_alt =
            noise_fractal_2d(&self.noise_terrain_alt.np, x as f32, z as f32, self.base.seed);

        if height_alt > height_base {
            return height_alt;
        }

        (height_base * hselect) + (height_alt * (1.0 - hselect))
    }

    /// Upstream MapgenV7::baseTerrainLevelFromMap.
    pub fn base_terrain_level_from_map(&self, index: usize) -> f32 {
        let hselect = rangelim(self.noise_height_select.result[index], 0.0, 1.0);
        let height_base = self.noise_terrain_base.result[index];
        let height_alt = self.noise_terrain_alt.result[index];

        if height_alt > height_base {
            return height_alt;
        }

        (height_base * hselect) + (height_alt * (1.0 - hselect))
    }

    /// Upstream MapgenV7::getMountainTerrainAtPoint.
    pub fn get_mountain_terrain_at_point(&self, x: i16, y: i16, z: i16) -> bool {
        let np = &self.noise_mount_height.as_ref().unwrap_or_else(|| panic!("unexpected None in mapgen state")).np;
        let mnt_h_n = noise_fractal_2d(np, x as f32, z as f32, self.base.seed).max(1.0);
        let density_gradient = -((y - self.mount_zero_level) as f32 / mnt_h_n);
        let np = &self.noise_mountain.as_ref().unwrap_or_else(|| panic!("unexpected None in mapgen state")).np;
        let mnt_n = noise_fractal_3d(np, x as f32, y as f32, z as f32, self.base.seed);

        mnt_n + density_gradient >= 0.0
    }

    /// Upstream MapgenV7::getMountainTerrainFromMap.
    pub fn get_mountain_terrain_from_map(&self, idx_xyz: usize, idx_xz: usize, y: i16) -> bool {
        let mounthn = self.noise_mount_height.as_ref().unwrap_or_else(|| panic!("unexpected None in mapgen state")).result[idx_xz].max(1.0);
        let density_gradient = -((y - self.mount_zero_level) as f32 / mounthn);
        let mountn = self.noise_mountain.as_ref().unwrap_or_else(|| panic!("unexpected None in mapgen state")).result[idx_xyz];

        mountn + density_gradient >= 0.0
    }

    /// Upstream MapgenV7::getRiverChannelFromMap.
    pub fn get_river_channel_from_map(&self, idx_xyz: usize, idx_xz: usize, y: i16) -> bool {
        // Maximum width of river channel. Creates the vertical canyon walls
        let width = 0.2f32;
        let absuwatern = self.noise_ridge_uwater.as_ref().unwrap_or_else(|| panic!("unexpected None in mapgen state")).result[idx_xz].abs() * 2.0;
        if absuwatern > width {
            return false;
        }

        let altitude = (y - self.base.water_level) as f32;
        let height_mod = (altitude + 17.0) / 2.5;
        let width_mod = width - absuwatern;
        let nridge = self.noise_ridge.as_ref().unwrap_or_else(|| panic!("unexpected None in mapgen state")).result[idx_xyz] * altitude.max(0.0) / 7.0;

        nridge + width_mod * height_mod >= 0.6
    }

    /// Upstream MapgenV7::getFloatlandTerrainFromMap.
    pub fn get_floatland_terrain_from_map(&self, idx_xyz: usize, float_offset: f32) -> bool {
        self.noise_floatland.as_ref().unwrap_or_else(|| panic!("unexpected None in mapgen state")).result[idx_xyz] + self.floatland_density - float_offset
            >= 0.0
    }

    /// Upstream MapgenV7::generateTerrain.
    pub fn generate_terrain(&mut self, vm: &mut super::MMVManip) -> i16 {
        let n_stone = MapNode::from_content(self.c_stone);
        let n_water = MapNode::from_content(self.c_water_source);
        let n_air = MapNode::from_content(CONTENT_AIR);

        let node_min = self.base.node_min;
        let node_max = self.base.node_max;

        // Calculate noise for terrain generation
        self.noise_terrain_persist
            .noise_map_2d_mut(node_min.x as f32, node_min.z as f32, None);
        // Persist map is shared into base/alt noise (upstream passes
        // persistmap as the persistence map).
        let persistmap: Vec<f32> = self.noise_terrain_persist.result.clone();
        self.noise_terrain_base
            .noise_map_2d_mut(node_min.x as f32, node_min.z as f32, Some(&persistmap));
        self.noise_terrain_alt
            .noise_map_2d_mut(node_min.x as f32, node_min.z as f32, Some(&persistmap));
        self.noise_height_select
            .noise_map_2d_mut(node_min.x as f32, node_min.z as f32, None);

        if self.base.spflags & MGV7_MOUNTAINS != 0 {
            self.noise_mount_height
                .as_mut()
                .unwrap_or_else(|| panic!("unexpected None in mapgen state"))
                .noise_map_2d_mut(node_min.x as f32, node_min.z as f32, None);
            self.noise_mountain
                .as_mut()
                .unwrap_or_else(|| panic!("unexpected None in mapgen state"))
                .noise_map_3d_mut(node_min.x as f32, (node_min.y - 1) as f32, node_min.z as f32, None);
        }

        // Floatlands
        // 'Generate floatlands in this mapchunk' bool for
        // simplification of condition checks in y-loop.
        let mut gen_floatlands = false;
        let mut cache_index = 0usize;
        // Y values where floatland tapering starts
        let float_taper_ymax = self.floatland_ymax - self.floatland_taper;
        let float_taper_ymin = self.floatland_ymin + self.floatland_taper;

        if (self.base.spflags & MGV7_FLOATLANDS != 0)
            && node_max.y >= self.floatland_ymin
            && node_min.y <= self.floatland_ymax
        {
            gen_floatlands = true;
            // Calculate noise for floatland generation
            self.noise_floatland
                .as_mut()
                .unwrap_or_else(|| panic!("unexpected None in mapgen state"))
                .noise_map_3d_mut(node_min.x as f32, (node_min.y - 1) as f32, node_min.z as f32, None);

            // Cache floatland noise offset values, for floatland tapering
            let mut y = node_min.y - 1;
            while y <= node_max.y + 1 {
                let mut float_offset = 0.0f32;
                if y > float_taper_ymax {
                    float_offset =
                        ((y - float_taper_ymax) as f32 / self.floatland_taper as f32)
                            .powf(self.float_taper_exp)
                            * 4.0;
                } else if y < float_taper_ymin {
                    float_offset =
                        ((float_taper_ymin - y) as f32 / self.floatland_taper as f32)
                            .powf(self.float_taper_exp)
                            * 4.0;
                }
                self.float_offset_cache[cache_index] = float_offset;
                cache_index += 1;
                y += 1;
            }
        }

        // 'Generate rivers in this mapchunk' bool for
        // simplification of condition checks in y-loop.
        let gen_rivers = (self.base.spflags & MGV7_RIDGES != 0)
            && node_max.y >= self.base.water_level - 16
            && !gen_floatlands;
        if gen_rivers {
            self.noise_ridge
                .as_mut()
                .unwrap_or_else(|| panic!("unexpected None in mapgen state"))
                .noise_map_3d_mut(node_min.x as f32, (node_min.y - 1) as f32, node_min.z as f32, None);
            self.noise_ridge_uwater
                .as_mut()
                .unwrap_or_else(|| panic!("unexpected None in mapgen state"))
                .noise_map_2d_mut(node_min.x as f32, node_min.z as f32, None);
        }

        // Place nodes
        let em = vm.m_area.get_extent();
        let mut stone_surface_max_y: i16 = -MAX_MAP_GENERATION_LIMIT;
        let mut index2d = 0usize;

        for z in node_min.z..=node_max.z {
            for x in node_min.x..=node_max.x {
                let surface_y = self.base_terrain_level_from_map(index2d) as i16;
                if surface_y > stone_surface_max_y {
                    stone_surface_max_y = surface_y;
                }

                let mut cache_index = 0usize;
                let mut vi = vm.m_area.index(x, node_min.y - 1, z) as u32;
                let mut index3d = ((z - node_min.z) as i32 * self.base.zstride_1u1d
                    + (x - node_min.x) as i32) as usize;

                let mut y = node_min.y - 1;
                while y <= node_max.y + 1 {
                    if vm.m_data[vi as usize].get_content()
                        != crate::mapnode::CONTENT_IGNORE
                    {
                        index3d += self.base.ystride as usize;
                        crate::voxel::VoxelArea::add_y(em, &mut vi, 1);
                        cache_index += 1;
                        y += 1;
                        continue;
                    }

                    let is_river_channel = gen_rivers
                        && self.get_river_channel_from_map(index3d, index2d, y);
                    if y <= surface_y && !is_river_channel {
                        vm.m_data[vi as usize] = n_stone; // Base terrain
                    } else if (self.base.spflags & MGV7_MOUNTAINS != 0)
                        && self.get_mountain_terrain_from_map(index3d, index2d, y)
                        && !is_river_channel
                    {
                        vm.m_data[vi as usize] = n_stone; // Mountain terrain
                        if y > stone_surface_max_y {
                            stone_surface_max_y = y;
                        }
                    } else if gen_floatlands
                        && self.get_floatland_terrain_from_map(
                            index3d,
                            self.float_offset_cache[cache_index],
                        )
                    {
                        vm.m_data[vi as usize] = n_stone; // Floatland terrain
                        if y > stone_surface_max_y {
                            stone_surface_max_y = y;
                        }
                    } else if y <= self.base.water_level {
                        // Surface water
                        vm.m_data[vi as usize] = n_water;
                    } else if gen_floatlands
                        && y >= float_taper_ymax
                        && y <= self.floatland_ywater
                    {
                        vm.m_data[vi as usize] = n_water; // Water for solid floatland layer only
                    } else {
                        vm.m_data[vi as usize] = n_air; // Air
                    }

                    index3d += self.base.ystride as usize;
                    crate::voxel::VoxelArea::add_y(em, &mut vi, 1);
                    cache_index += 1;
                    y += 1;
                }

                index2d += 1;
            }
        }

        stone_surface_max_y
    }

    /// Upstream MapgenV7::makeChunk. Ores/decorations/dungeons are not part
    /// of this slice (their manager infrastructure is not ported); the
    /// biome, cave, liquid and lighting stages are bit-exact.
    pub fn make_chunk(&mut self, data: &mut BlockMakeData) {
        // Pre-conditions
        assert!(!data.vmanip.m_data.is_empty());

        self.base.generating = true;

        let (node_min, node_max, full_node_min, full_node_max) =
            chunk_bounds(data.blockpos_min, data.blockpos_max);
        self.base.node_min = node_min;
        self.base.node_max = node_max;
        self.base.full_node_min = full_node_min;
        self.base.full_node_max = full_node_max;

        self.base.blockseed =
            MapgenBase::get_block_seed2(full_node_min, self.base.seed);

        // Generate base and mountain terrain
        let stone_surface_max_y = self.generate_terrain(data.vmanip);

        // Create heightmap
        {
            let ndef: &crate::nodedef::NodeDefManager = data.nodedef;
            self.base.update_heightmap(data.vmanip, ndef, node_min, node_max);
        }
        self.mgbasic.heightmap = self.base.heightmap.clone();

        // Init biome generator, place biome-specific nodes, and build biomemap
        if self.base.flags & MG_BIOMES != 0 {
            self.mgbasic
                .biomegen
                .borrow_mut()
                .calc_biome_noise(node_min);
            self.mgbasic.generate_biomes(data.vmanip, data.nodedef, node_min, node_max);
        }

        // Generate tunnels, caverns and large randomwalk caves
        if self.base.flags & MG_CAVES != 0 {
            // Generate tunnels first as caverns confuse them
            let _ = self.mgbasic.generate_caves_noise_intersection(
                data.nodedef,
                data.vmanip,
                node_min,
                node_max,
                stone_surface_max_y,
            );

            // Generate caverns
            let mut near_cavern = false;
            if self.base.spflags & MGV7_CAVERNS != 0 {
                near_cavern = self
                    .mgbasic
                    .generate_caverns_noise(
                        data.nodedef,
                        data.vmanip,
                        node_min,
                        node_max,
                        stone_surface_max_y,
                    )
                    .unwrap_or(false);
            }

            // Generate large randomwalk caves
            if near_cavern {
                // Disable large randomwalk caves in this mapchunk by setting
                // 'large cave depth' to world base. Avoids excessive liquid in
                // large caverns and floating blobs of overgenerated liquid.
                self.mgbasic.generate_caves_random_walk(
                    data.nodedef,
                    data.vmanip,
                    node_min,
                    node_max,
                    stone_surface_max_y,
                    -MAX_MAP_GENERATION_LIMIT,
                    self.base.blockseed,
                );
            } else {
                self.mgbasic.generate_caves_random_walk(
                    data.nodedef,
                    data.vmanip,
                    node_min,
                    node_max,
                    stone_surface_max_y,
                    self.mgbasic.large_cave_depth,
                    self.base.blockseed,
                );
            }
        }

        // Generate the registered ores — omitted (mg_ore slice not ported).

        // Generate dungeons — omitted (dungeongen slice not ported).

        // Generate the registered decorations — omitted (mg_decoration slice
        // not ported).

        // Sprinkle some dust on top after everything else was generated
        if self.base.flags & MG_BIOMES != 0 {
            self.mgbasic
                .dust_top_nodes(data.vmanip, data.nodedef, node_min, node_max, full_node_max);
        }

        // Update liquids
        MapgenBase::update_liquid(
            data.vmanip,
            data.nodedef,
            &mut data.transforming_liquid,
            full_node_min,
            full_node_max,
        );

        // Calculate lighting
        // Limit floatland shadows
        let propagate_shadow = !((self.base.spflags & MGV7_FLOATLANDS != 0)
            && node_max.y >= self.floatland_ymin - self.base.csize.y * 2
            && node_min.y <= self.floatland_ymax);

        if self.base.flags & MG_LIGHT != 0 {
            MapgenBase::calc_lighting(
                data.vmanip,
                data.nodedef,
                self.base.water_level,
                V3s16::new(node_min.x, node_min.y - 1, node_min.z),
                V3s16::new(node_max.x, node_max.y + 1, node_max.z),
                full_node_min,
                full_node_max,
                propagate_shadow,
            );
        }

        self.base.generating = false;
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use crate::irr_math::V3s16;
    use crate::mapgen::biomegen::{BiomeGen, BiomeManager};
    use crate::mapgen::mg_biome::{BiomeGenOriginal, BiomeParamsOriginal};
    use crate::mapgen::make_test_nodedef;

    const CSIZE: V3s16 = V3s16::new(16, 32, 16); // mapchunk size in NODES (upstream params.csize)

pub(crate) fn setup_mgr() -> Rc<BiomeManager> {
        let ndef = make_test_nodedef();
        Rc::new(BiomeManager::new(&ndef))
    }

    fn setup_biomegen(bmgr: &Rc<BiomeManager>) -> Rc<std::cell::RefCell<dyn BiomeGen>> {
        biomegen_for(bmgr, 12345)
    }

pub(crate) fn biomegen_for(bmgr: &Rc<BiomeManager>, seed: i32) -> Rc<std::cell::RefCell<dyn BiomeGen>> {
        let mut params = BiomeParamsOriginal::default();
        params.base.seed = seed;
        Rc::new(std::cell::RefCell::new(
            BiomeGenOriginal::new(bmgr, &params, CSIZE).unwrap(),
        ))
    }

pub(crate) fn make_v7(
        bmgr: &Rc<BiomeManager>,
        biomegen: Rc<std::cell::RefCell<dyn BiomeGen>>,
        spflags: u32,
        seed: i32,
    ) -> MapgenV7 {
        let ndef = make_test_nodedef();
        let mut params = MapgenV7Params::default();
        params.base.seed = seed;
        params.base.flags = MG_BIOMES | MG_CAVES | MG_LIGHT;
        params.spflags = spflags;
        params.base.chunksize = CSIZE;
        MapgenV7::new(&params, &ndef, biomegen, bmgr.clone()).unwrap()
    }

pub(crate) fn run_chunk(vm: &mut super::super::MMVManip, v7: &mut MapgenV7, blockpos: V3s16) {
        let ndef = make_test_nodedef();
        let mut data = super::super::BlockMakeData::new(vm, &ndef, blockpos, blockpos);
        v7.make_chunk(&mut data);
    }

    #[test]
    fn test_v7_stone_id_zero_quirk() {
        // NodeDefManager assigns the first registered node content id 0;
        // mapgen_stone is registered first in make_test_nodedef, so
        // MapgenV7's c_stone lookup by name must equal 0.
        let bmgr = setup_mgr();
        let bg = biomegen_for(&bmgr, 1);
        let v7 = make_v7(&bmgr, bg, MGV7_MOUNTAINS | MGV7_RIDGES | MGV7_CAVERNS, 1);
        assert_eq!(v7.c_stone, 0);
    }

    #[test]
    fn test_terrain_base_config_has_stone_and_water() {
        // Base-only config (no mountains/ridges/floatlands) over a small
        // vmanip: terrain presence must appear. Seed 999 has a terrain level
        // (~4) inside chunk y0, so stone AND air both appear.
        let bmgr = setup_mgr();
        let bg = biomegen_for(&bmgr, 999);
        let mut v7 = make_v7(&bmgr, bg, 0, 999);

        let (nmin, nmax, _fmin, _fmax) = crate::mapgen::chunk_bounds(V3s16::new(0, 0, 0), V3s16::new(0, 0, 0));
        let mut vm = super::super::MMVManip::new();
        super::super::init_vmanip(&mut vm, V3s16::new(nmin.x - 16, nmin.y - 16, nmin.z - 16), V3s16::new(nmax.x + 16, nmax.y + 16, nmax.z + 16));

        run_chunk(&mut vm, &mut v7, V3s16::new(0, 0, 0));

        let stone = vm_count_content(&vm, v7.mgbasic.c_stone);
        let water = vm_count_content(&vm, v7.mgbasic.c_water_source);
        let air = vm_count_content(&vm, CONTENT_AIR);
        // Deterministic seed: some stone must exist, and either water or air
        assert!(stone > 0, "expected stone in base terrain");
        assert!(water + air > 0, "expected air/water above terrain");
    }

    #[test]
    fn test_terrain_byte_exact_rerun() {
        // Byte-exact re-run: same seed + config => identical mapchunk bytes.
        let bmgr = setup_mgr();
        let run = || -> Vec<(u8, u8)> {
            let bg = biomegen_for(&bmgr, 777);
            let mut v7 = make_v7(&bmgr, bg, MGV7_MOUNTAINS | MGV7_RIDGES | MGV7_CAVERNS, 777);
            let (nmin, nmax, _, _) = crate::mapgen::chunk_bounds(V3s16::new(3, -3, 0), V3s16::new(3, -3, 0));
            let mut vm = super::super::MMVManip::new();
            super::super::init_vmanip(&mut vm, V3s16::new(nmin.x - 16, nmin.y - 16, nmin.z - 16), V3s16::new(nmax.x + 16, nmax.y + 16, nmax.z + 16));
            run_chunk(&mut vm, &mut v7, V3s16::new(3, -3, 0));
            vm.m_data.iter().map(|n| (n.param0 as u8, n.param1)).collect()
        };
        let a = run();
        let b = run();
        assert_eq!(a.len(), b.len());
        for (x, y) in a.iter().zip(b.iter()) {
            assert_eq!(x, y, "mapchunk bytes differ between identical runs");
        }
        // sanity: the chunk is not trivially uniform
        let stone_runs = a.iter().filter(|(c, _)| *c == 0).count();
        assert!(stone_runs > 0);
    }

    #[test]
    fn test_terrain_differs_across_spflag_configs() {
        let bmgr = setup_mgr();
        let snap = |spflags: u32| -> usize {
            let bg = biomegen_for(&bmgr, 999);
            let mut v7 = make_v7(&bmgr, bg, spflags, 999);
            let (nmin, nmax, _, _) = super::super::chunk_bounds(V3s16::new(0, 0, 0), V3s16::new(0, 0, 0));
            let mut vm = super::super::MMVManip::new();
            super::super::init_vmanip(&mut vm, V3s16::new(nmin.x - 16, nmin.y - 16, nmin.z - 16), V3s16::new(nmax.x + 16, nmax.y + 16, nmax.z + 16));
            run_chunk(&mut vm, &mut v7, V3s16::new(0, 0, 0));
            vm_count_content(&vm, v7.mgbasic.c_stone)
        };
        let base = snap(0);
        let mountains = snap(MGV7_MOUNTAINS);
        let ridges = snap(MGV7_RIDGES);
        // Mountains carve additional stone above base surface; rivers carve
        // river channels below. At least one config must differ from base.
        assert!(
            mountains != base || ridges != base,
            "spflag configs must change terrain composition"
        );
    }

    #[test]
    fn test_floatlands_config_generates_high_terrain() {
        let bmgr = setup_mgr();
        let bg = biomegen_for(&bmgr, 1);
        // floatland band y 1024..4096 with default params (floatland_density
        // -0.6 requires noise >= 0.6; seed 1 has floatland stone at y 1600+)
        let mut v7 = make_v7(&bmgr, bg, MGV7_FLOATLANDS, 1);
        let (nmin, nmax, _, _) = crate::mapgen::chunk_bounds(V3s16::new(0, 100, 0), V3s16::new(0, 100, 0));
        let mut vm = super::super::MMVManip::new();
        super::super::init_vmanip(&mut vm, V3s16::new(nmin.x - 16, nmin.y - 16, nmin.z - 16), V3s16::new(nmax.x + 16, nmax.y + 16, nmax.z + 16));
        run_chunk(&mut vm, &mut v7, V3s16::new(0, 100, 0));
        let stone = vm_count_content(&vm, v7.mgbasic.c_stone);
        assert!(stone > 0, "expected floatland stone in floatland band");
    }

    #[test]
    fn test_params_roundtrip_via_settings() {
        let mut params = MapgenV7Params::default();
        params.base.seed = 991;
        params.spflags = MGV7_MOUNTAINS | MGV7_FLOATLANDS;
        params.mount_zero_level = 7;
        params.cave_width = 0.15;
        params.cavern_limit = -100;
        params.np_terrain_base = np(1.0, 2.0, (3.0, 4.0, 5.0), 42, 4, 0.5, 3.0);

        let mut s = luanti_util::settings::Settings::new("");
        params.write_params(&mut s);
        let mut q = MapgenV7Params::default();
        q.read_params(&s);

        assert_eq!(q.spflags, params.spflags);
        assert_eq!(q.mount_zero_level, params.mount_zero_level);
        assert_eq!(q.cave_width, params.cave_width);
        assert_eq!(q.cavern_limit, params.cavern_limit);
        assert_eq!(q.np_terrain_base, params.np_terrain_base);
        assert_eq!(q.np_cave1, params.np_cave1);
    }

    #[test]
    fn test_default_settings() {
        let s = luanti_util::settings::Settings::create_layer(
            luanti_util::settings::SettingsLayer::Defaults,
            "",
        );
        MapgenV7Params::set_default_settings(&mut s.borrow_mut());
        let mut p = MapgenV7Params::default();
        p.read_params(&s.borrow());
        assert_eq!(p.spflags, MGV7_MOUNTAINS | MGV7_RIDGES | MGV7_CAVERNS);
    }

    #[test]
    fn test_base_terrain_at_point_matches_from_map() {
        // generateTerrain computes noise maps at node_min; point variant must
        // agree with map variant at node_min for the same coordinates.
        let bmgr = setup_mgr();
        let bg = biomegen_for(&bmgr, 55);
        let mut v7 = make_v7(&bmgr, bg, 0, 55);
        let x = 3i16;
        let z = 7i16;
        let at_point = v7.base_terrain_level_at_point(x, z);
        // evaluate the map-based variant at index 0 after computing maps
        v7.noise_terrain_persist.noise_map_2d_mut(x as f32, z as f32, None);
        let persistmap = v7.noise_terrain_persist.result.clone();
        v7.noise_terrain_base.noise_map_2d_mut(x as f32, z as f32, Some(&persistmap));
        v7.noise_terrain_alt.noise_map_2d_mut(x as f32, z as f32, Some(&persistmap));
        v7.noise_height_select.noise_map_2d_mut(x as f32, z as f32, None);
        let from_map = v7.base_terrain_level_from_map(0);
        assert!((at_point - from_map).abs() < 1e-4);
    }

pub(crate) fn vm_count_content(vm: &super::super::MMVManip, content: crate::mapnode::ContentT) -> usize {
        vm.m_data.iter().filter(|n| n.get_content() == content).count()
    }
}

