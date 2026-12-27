//! BiomeGenOriginal — the original biome algorithm (Whittaker's
//! classification + surface height) (upstream: src/mapgen/mg_biome.cpp).
//!
//! Bit-exact quirks preserved:
//! - Heat/humidity at a point: `NoiseFractal2D(np) + NoiseFractal2D(np_blend)`
//!   with the *same* seed for both.
//! - calcBiomeNoise adds the blend maps into the heat/humidity maps
//!   element-wise after computing all four 2D maps.
//! - The vertical-blend band rule and the exact-tie first-added rule live in
//!   `calc_biome_from_noise` (see biomegen.rs docs).
//! - Transition Y cache: biome max_pos.Y, and min_pos.Y - 1 when above
//!   -MAX_MAP_GENERATION_LIMIT, sorted descending, deduplicated.

use super::biomegen::{Biome, BiomeGen, BiomeManager, BiomeT, BIOME_NONE, MAX_MAP_GENERATION_LIMIT};
use crate::irr_math::V3s16;
use luanti_util::noise::{noise_fractal_2d, Noise, NoiseParams, PcgRandom};
use std::rc::Rc;

/// Upstream BiomeParams base subset (seed only).
#[derive(Debug, Clone, Default)]
pub struct BiomeParams {
    pub seed: i32,
}

/// Upstream BiomeParamsOriginal (mg_biome.h defaults).
#[derive(Debug, Clone)]
pub struct BiomeParamsOriginal {
    pub base: BiomeParams,
    pub np_heat: NoiseParams,
    pub np_humidity: NoiseParams,
    pub np_heat_blend: NoiseParams,
    pub np_humidity_blend: NoiseParams,
}

impl Default for BiomeParamsOriginal {
    fn default() -> Self {
        BiomeParamsOriginal {
            base: BiomeParams { seed: 0 },
            np_heat: NoiseParams::new(50.0, 50.0, v3f_1000(), 5349, 3, 0.5, 2.0, luanti_util::noise::NOISE_FLAG_DEFAULTS),
            np_humidity: NoiseParams::new(50.0, 50.0, v3f_1000(), 842, 3, 0.5, 2.0, luanti_util::noise::NOISE_FLAG_DEFAULTS),
            np_heat_blend: NoiseParams::new(0.0, 1.5, v3f_8(), 13, 2, 1.0, 2.0, luanti_util::noise::NOISE_FLAG_DEFAULTS),
            np_humidity_blend: NoiseParams::new(0.0, 1.5, v3f_8(), 90003, 2, 1.0, 2.0, luanti_util::noise::NOISE_FLAG_DEFAULTS),
        }
    }
}

fn v3f_1000() -> luanti_util::vector::V3f {
    luanti_util::vector::V3f::new(1000.0, 1000.0, 1000.0)
}
fn v3f_8() -> luanti_util::vector::V3f {
    luanti_util::vector::V3f::new(8.0, 8.0, 8.0)
}

impl BiomeParamsOriginal {
    /// Upstream BiomeParamsOriginal::readParams.
    pub fn read_params(&mut self, settings: &luanti_util::settings::Settings) {
        let _ = settings.get_noise_params("mg_biome_np_heat", &mut self.np_heat);
        let _ = settings.get_noise_params("mg_biome_np_heat_blend", &mut self.np_heat_blend);
        let _ = settings.get_noise_params("mg_biome_np_humidity", &mut self.np_humidity);
        let _ = settings.get_noise_params("mg_biome_np_humidity_blend", &mut self.np_humidity_blend);
    }

    /// Upstream BiomeParamsOriginal::writeParams.
    pub fn write_params(&self, settings: &mut luanti_util::settings::Settings) {
        settings.set_noise_params("mg_biome_np_heat", &self.np_heat);
        settings.set_noise_params("mg_biome_np_heat_blend", &self.np_heat_blend);
        settings.set_noise_params("mg_biome_np_humidity", &self.np_humidity);
        settings.set_noise_params("mg_biome_np_humidity_blend", &self.np_humidity_blend);
    }
}

/// Upstream class BiomeGenOriginal.
pub struct BiomeGenOriginal {
    bmgr: Rc<BiomeManager>,
    params_seed: i32,
    np_heat: NoiseParams,
    np_humidity: NoiseParams,
    np_heat_blend: NoiseParams,
    np_humidity_blend: NoiseParams,

    noise_heat: Noise,
    noise_humidity: Noise,
    noise_heat_blend: Noise,
    noise_humidity_blend: Noise,

    biomemap: Vec<BiomeT>,
    pmin: V3s16,
    csize: V3s16,

    /// Y values at which biomes may transition (descending).
    /// This array may only be used for downwards scanning!
    transitions_y: Vec<i16>,
}

impl BiomeGenOriginal {
    /// Upstream BiomeGenOriginal::BiomeGenOriginal.
    pub fn new(
        biomemgr: &BiomeManager,
        params: &BiomeParamsOriginal,
        chunksize: V3s16,
    ) -> Result<Self, luanti_util::noise::InvalidNoiseParamsException> {
        let sx = chunksize.x as u32;
        let sz = chunksize.z as u32;
        let seed = params.base.seed;

        let noise_heat = Noise::new(&params.np_heat, seed, sx, sz, 1)?;
        let noise_humidity = Noise::new(&params.np_humidity, seed, sx, sz, 1)?;
        let noise_heat_blend = Noise::new(&params.np_heat_blend, seed, sx, sz, 1)?;
        let noise_humidity_blend = Noise::new(&params.np_humidity_blend, seed, sx, sz, 1)?;

        // Calculate cache of Y transition points
        let mut values: Vec<i16> = Vec::with_capacity(biomemgr.get_num_objects() * 2);
        for i in 0..biomemgr.get_num_objects() {
            let b = biomemgr.objects[i].clone();
            values.push(b.max_pos.y);
            // We scan for biomes from high Y to low Y (top to bottom). Hence,
            // biomes effectively transition at (min_pos.Y - 1).
            if b.min_pos.y > -MAX_MAP_GENERATION_LIMIT {
                values.push(b.min_pos.y - 1);
            }
        }

        values.sort_unstable_by(|a, b| b.cmp(a));
        values.dedup();

        Ok(BiomeGenOriginal {
            bmgr: Rc::new(BiomeManager { objects: biomemgr.objects.clone() }),
            params_seed: seed,
            np_heat: params.np_heat,
            np_humidity: params.np_humidity,
            np_heat_blend: params.np_heat_blend,
            np_humidity_blend: params.np_humidity_blend,
            noise_heat,
            noise_humidity,
            noise_heat_blend,
            noise_humidity_blend,
            biomemap: vec![0; (chunksize.x * chunksize.z) as usize],
            pmin: V3s16::new(0, 0, 0),
            csize: chunksize,
            transitions_y: values,
        })
    }

    /// Upstream BiomeGenOriginal::calcHeatAtPoint.
    pub fn calc_heat_at_point(&self, pos: V3s16) -> f32 {
        noise_fractal_2d(&self.np_heat, pos.x as f32, pos.z as f32, self.params_seed)
            + noise_fractal_2d(&self.np_heat_blend, pos.x as f32, pos.z as f32, self.params_seed)
    }

    /// Upstream BiomeGenOriginal::calcHumidityAtPoint.
    pub fn calc_humidity_at_point(&self, pos: V3s16) -> f32 {
        noise_fractal_2d(&self.np_humidity, pos.x as f32, pos.z as f32, self.params_seed)
            + noise_fractal_2d(&self.np_humidity_blend, pos.x as f32, pos.z as f32, self.params_seed)
    }

    /// Upstream BiomeGenOriginal::calcBiomeFromNoise.
    pub fn calc_biome_from_noise(&self, heat: f32, humidity: f32, pos: V3s16) -> Rc<Biome> {
        let mut biome_closest: Option<Rc<Biome>> = None;
        let mut biome_closest_blend: Option<Rc<Biome>> = None;
        let mut dist_min = f32::MAX;
        let mut dist_min_blend = f32::MAX;

        for i in 1..self.bmgr.objects.len() {
            let b = self.bmgr.objects[i].clone();
            if pos.y < b.min_pos.y
                || pos.y > b.max_pos.y + b.vertical_blend
                || pos.x < b.min_pos.x
                || pos.x > b.max_pos.x
                || pos.z < b.min_pos.z
                || pos.z > b.max_pos.z
            {
                continue;
            }

            let d_heat = heat - b.heat_point;
            let d_humidity = humidity - b.humidity_point;
            let mut dist = (d_heat * d_heat) + (d_humidity * d_humidity);
            if b.weight > 0.0f32 {
                dist /= b.weight;
            }

            if pos.y <= b.max_pos.y {
                // Within y limits of biome b
                if dist < dist_min {
                    dist_min = dist;
                    biome_closest = Some(b);
                }
            } else if dist < dist_min_blend {
                // Blend area above biome b
                dist_min_blend = dist;
                biome_closest_blend = Some(b);
            }
        }

        // Carefully tune pseudorandom seed variation to avoid single node dither
        // and create larger scale blending patterns similar to horizontal biome
        // blend.
        // The calculation can be a negative floating point number, which is an
        // undefined behavior if assigned to unsigned integer. Cast the result
        // into signed integer before it is casted into unsigned integer to
        // eliminate the undefined behavior.
        let seed = (pos.y as i64 + ((heat + humidity) * 0.9f32) as i64) as u64;
        let mut rng = PcgRandom::new(seed);

        if let Some(blend) = &biome_closest_blend {
            if dist_min_blend <= dist_min
                && rng
                    .range(0, blend.vertical_blend as i32)
                    .unwrap_or(0)
                    >= (pos.y - blend.max_pos.y) as i32
            {
                return blend.clone();
            }
        }

        biome_closest.unwrap_or_else(|| self.bmgr.objects[BIOME_NONE as usize].clone())
    }

    /// The heat map result (upstream `heatmap` pointer).
    pub fn heat_map(&self) -> &[f32] {
        &self.noise_heat.result
    }

    /// The humidity map result (upstream `humidmap` pointer).
    pub fn humidity_map(&self) -> &[f32] {
        &self.noise_humidity.result
    }

    pub fn csize(&self) -> V3s16 {
        self.csize
    }
}

impl BiomeGen for BiomeGenOriginal {
    fn calc_biome_at_point(&self, pos: V3s16) -> Option<Rc<Biome>> {
        let heat = self.calc_heat_at_point(pos);
        let humidity = self.calc_humidity_at_point(pos);
        Some(self.calc_biome_from_noise(heat, humidity, pos))
    }

    /// Upstream BiomeGenOriginal::calcBiomeNoise.
    fn calc_biome_noise(&mut self, pmin: V3s16) {
        self.pmin = pmin;

        self.noise_heat.noise_map_2d_mut(pmin.x as f32, pmin.z as f32, None);
        self.noise_humidity.noise_map_2d_mut(pmin.x as f32, pmin.z as f32, None);
        self.noise_heat_blend.noise_map_2d_mut(pmin.x as f32, pmin.z as f32, None);
        self.noise_humidity_blend.noise_map_2d_mut(pmin.x as f32, pmin.z as f32, None);

        let n = (self.csize.x * self.csize.z) as usize;
        for i in 0..n {
            self.noise_heat.result[i] += self.noise_heat_blend.result[i];
            self.noise_humidity.result[i] += self.noise_humidity_blend.result[i];
        }
    }

    /// Upstream BiomeGenOriginal::getBiomes.
    fn get_biomes(&mut self, heightmap: &[i16], pmin: V3s16) {
        for zr in 0..self.csize.z {
            for xr in 0..self.csize.x {
                let i = (zr * self.csize.x + xr) as usize;
                let biome = self.calc_biome_from_noise(
                    self.noise_heat.result[i],
                    self.noise_humidity.result[i],
                    V3s16::new(pmin.x + xr, heightmap[i], pmin.z + zr),
                );
                self.biomemap[i] = biome.index;
            }
        }
    }

    /// Upstream BiomeGenOriginal::getBiomeAtPoint.
    fn get_biome_at_point(&self, pos: V3s16) -> Option<Rc<Biome>> {
        let index = ((pos.z - self.pmin.z) * self.csize.x + (pos.x - self.pmin.x)) as usize;
        self.get_biome_at_index(index, pos)
    }

    /// Upstream BiomeGenOriginal::getBiomeAtIndex.
    fn get_biome_at_index(&self, index: usize, pos: V3s16) -> Option<Rc<Biome>> {
        Some(self.calc_biome_from_noise(
            self.noise_heat.result[index],
            self.noise_humidity.result[index],
            pos,
        ))
    }

    /// Upstream BiomeGenOriginal::getNextTransitionY: find first value that
    /// is less than y using binary search.
    fn get_next_transition_y(&self, y: i16) -> i16 {
        // lower_bound with greater_equal<>: first element < y in a
        // descending-sorted array.
        let idx = self.transitions_y.partition_point(|&v| v >= y);
        if idx == self.transitions_y.len() {
            i16::MIN
        } else {
            self.transitions_y[idx]
        }
    }

    fn biomemap(&self) -> &[BiomeT] {
        &self.biomemap
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use crate::mapgen::biomegen::BiomeManager;
    use crate::mapgen::make_test_nodedef;

    fn setup() -> (Rc<BiomeManager>, BiomeParamsOriginal) {
        let ndef = make_test_nodedef();
        let mgr = Rc::new(BiomeManager::new(&ndef));
        (mgr, BiomeParamsOriginal::default())
    }

    #[test]
    fn test_default_biome_resolution() {
        let ndef = make_test_nodedef();
        let mgr = BiomeManager::new(&ndef);
        assert_eq!(mgr.get_num_objects(), 1);
        let b = mgr.get_raw(0).unwrap();
        assert_eq!(b.name, "default");
        let stone = ndef.get_id("mapgen_stone").unwrap();
        let water = ndef.get_id("mapgen_water_source").unwrap();
        let river = ndef.get_id("mapgen_river_water_source").unwrap();
        assert_eq!(b.c_top, stone);
        assert_eq!(b.c_filler, stone);
        assert_eq!(b.c_stone, stone);
        assert_eq!(b.c_water_top, water);
        assert_eq!(b.c_water, water);
        assert_eq!(b.c_river_water, river);
        assert_eq!(b.c_riverbed, stone);
        // 'ignore' entries resolve to CONTENT_IGNORE (never registered)
        assert_eq!(b.c_dust, crate::mapnode::CONTENT_IGNORE);
        assert_eq!(b.c_dungeon, crate::mapnode::CONTENT_IGNORE);
        assert_eq!(b.c_dungeon_alt, crate::mapnode::CONTENT_IGNORE);
        assert_eq!(b.c_dungeon_stair, crate::mapnode::CONTENT_IGNORE);
        assert_eq!(b.c_cave_liquid, vec![crate::mapnode::CONTENT_IGNORE]);
    }

    #[test]
    fn test_exact_tie_first_added_biome_wins() {
        let (mgr, params) = setup();
        let mut m = BiomeManager { objects: mgr.objects.clone() };

        // Two biomes equidistant from the query heat/humidity point (50, 50),
        // both valid at pos.y. First added must win (strict < comparison).
        let mut a = Biome::new();
        a.name = "a".into();
        a.heat_point = 50.0;
        a.humidity_point = 40.0;
        a.weight = 1.0;
        let idx_a = m.add(a);

        let mut b = Biome::new();
        b.name = "b".into();
        b.heat_point = 50.0;
        b.humidity_point = 60.0;
        b.weight = 1.0;
        let idx_b = m.add(b);

        let gen = BiomeGenOriginal::new(&m, &params, V3s16::new(1, 1, 1)).unwrap();
        let pos = V3s16::new(0, 0, 0);
        let heat = 50.0;
        let humidity = 50.0;
        let r = gen.calc_biome_from_noise(heat, humidity, pos);
        assert_eq!(r.index, idx_a);
        assert_ne!(r.index, idx_b);
    }

    #[test]
    fn test_weight_zero_guard() {
        let (mgr, params) = setup();
        let mut m = BiomeManager { objects: mgr.objects.clone() };

        // weight=0: distance is not divided by weight (guard), so this biome
        // competes with its raw distance, not 0.
        let mut a = Biome::new();
        a.name = "w0".into();
        a.heat_point = 50.0;
        a.humidity_point = 50.0;
        a.weight = 0.0;
        let idx_a = m.add(a);

        let mut b = Biome::new();
        b.name = "w1".into();
        b.heat_point = 51.0;
        b.humidity_point = 50.0;
        b.weight = 0.01; // very high effective weight
        m.add(b);

        let gen = BiomeGenOriginal::new(&m, &params, V3s16::new(1, 1, 1)).unwrap();
        // Query at (50.5, 50): distance to a = 0.25 (unnormalized, weight=0),
        // distance to b = 0.25/0.01 = 25. a must win.
        let r = gen.calc_biome_from_noise(50.5, 50.0, V3s16::new(0, 0, 0));
        assert_eq!(r.index, idx_a);
    }

    #[test]
    fn test_vertical_blend_band_rule() {
        let (mgr, params) = setup();
        let mut m = BiomeManager { objects: mgr.objects.clone() };

        // Biome a ends at y=10, b starts at y=11. Blend zone is y 11..=10+3.
        let mut a = Biome::new();
        a.name = "low".into();
        a.heat_point = 50.0;
        a.humidity_point = 50.0;
        a.max_pos = V3s16::new(MAX_MAP_GENERATION_LIMIT, 10, MAX_MAP_GENERATION_LIMIT);
        a.vertical_blend = 3;
        m.add(a);

        let mut b = Biome::new();
        b.name = "high".into();
        b.heat_point = 50.0;
        b.humidity_point = 50.0;
        b.min_pos = V3s16::new(-MAX_MAP_GENERATION_LIMIT, 11, -MAX_MAP_GENERATION_LIMIT);
        m.add(b);

        let gen = BiomeGenOriginal::new(&m, &params, V3s16::new(1, 1, 1)).unwrap();
        // Query in blend zone: both biomes are candidates (a via blend).
        // Whether a wins depends on the PcgRandom band rule with seed
        // s64(y + (heat+humidity)*0.9). With identical heat points
        // dist_min_blend == dist_min so the band rule decides.
        let r11 = gen.calc_biome_from_noise(50.0, 50.0, V3s16::new(0, 11, 0));
        let r14 = gen.calc_biome_from_noise(50.0, 50.0, V3s16::new(0, 14, 0));
        let r15 = gen.calc_biome_from_noise(50.0, 50.0, V3s16::new(0, 15, 0));
        // y=11 is inside the band (0 <= vertical_blend=3); y=14 is outside
        // (4 > 3): blend candidate rejected, so b wins.
        assert_eq!(r15.index, 2);
        // y=14: rng.range(0,3) >= 4 is impossible, so b wins.
        assert_eq!(r14.index, 2);
        // y=11 must be one of the two; the band rule picks deterministically.
        let seed = (11i64 + ((50.0f32 + 50.0f32) * 0.9f32) as i64) as u64;
        let mut rng = PcgRandom::new(seed);
        let roll = rng.range(0, 3).unwrap();
        let expect = if roll >= 1 { 1 } else { 2 };
        assert_eq!(r11.index, expect);
    }

    #[test]
    fn test_get_next_transition_y() {
        let (mgr, params) = setup();
        let mut m = BiomeManager { objects: mgr.objects.clone() };

        let mut a = Biome::new();
        a.name = "a".into();
        a.max_pos = V3s16::new(MAX_MAP_GENERATION_LIMIT, 100, MAX_MAP_GENERATION_LIMIT);
        a.min_pos = V3s16::new(-MAX_MAP_GENERATION_LIMIT, 20, -MAX_MAP_GENERATION_LIMIT);
        m.add(a);

        let gen = BiomeGenOriginal::new(&m, &params, V3s16::new(1, 1, 1)).unwrap();
        // Transitions: 100 (max_pos.Y) and 19 (min_pos.Y - 1), descending.
        assert_eq!(gen.get_next_transition_y(200), 100);
        assert_eq!(gen.get_next_transition_y(100), 19);
        assert_eq!(gen.get_next_transition_y(50), 19);
        assert_eq!(gen.get_next_transition_y(19), i16::MIN);
        // Default trait behavior for the base BiomeGen contract
        let _ = BiomeGen::get_next_transition_y(&gen as &dyn BiomeGen, 5); // overridden
    }

    #[test]
    fn test_params_roundtrip() {
        let params = BiomeParamsOriginal::default();
        let mut s = luanti_util::settings::Settings::new("");
        params.write_params(&mut s);
        let mut q = BiomeParamsOriginal::default();
        q.read_params(&s);
        assert_eq!(q.np_heat, params.np_heat);
        assert_eq!(q.np_humidity, params.np_humidity);
        assert_eq!(q.np_heat_blend, params.np_heat_blend);
        assert_eq!(q.np_humidity_blend, params.np_humidity_blend);
    }
}
