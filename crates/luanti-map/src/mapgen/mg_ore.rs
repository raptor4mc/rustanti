//! 1:1 port of `mg_ore.cpp`/`mg_ore.h` (upstream: luanti-master/src/mapgen).
//!
//! Snapshot notes:
//! - `readParams`, `ore_chance` and `nth_size` do **not** exist in this
//!   snapshot of the upstream source (verified by grep); they are not ported.
//! - `OreManager` is ported as a plain `Vec<Box<dyn Ore>>` since the upstream
//!   `ObjDefManager` infrastructure is not part of this slice.
//!
//! SPDX-License-Identifier: LGPL-2.1-or-later

use std::collections::HashSet;

use luanti_util::noise::{
    contour, noise_fractal_2d, noise_fractal_3d, InvalidNoiseParamsException, Noise, NoiseParams,
};
use crate::irr_math::V3s16;
use luanti_util::PcgRandom;

use crate::mapnode::{ContentT, MapNode, CONTENT_AIR};
use crate::voxel::VoxelManipulator;

pub type Biome = u16;

//// Ore generation flags
pub const OREFLAG_ABSHEIGHT: u32 = 0x01; // Non-functional but kept to not break flags
pub const OREFLAG_PUFF_CLIFFS: u32 = 0x02;
pub const OREFLAG_PUFF_ADDITIVE: u32 = 0x04;
pub const OREFLAG_USE_NOISE: u32 = 0x08;
pub const OREFLAG_USE_NOISE2: u32 = 0x10;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OreType {
    Scatter,
    Sheet,
    Puff,
    Blob,
    Vein,
    Stratum,
}

/// Shared ore definition fields (upstream: the `Ore` base class members).
#[derive(Debug, Clone)]
pub struct OreParams {
    pub c_ore: ContentT,               // the node to place
    pub c_wherein: Vec<ContentT>,      // the nodes to be placed in
    pub clust_scarcity: u32,           // ore cluster has a 1-in-clust_scarcity chance of appearing at a node
    pub clust_num_ores: i16,           // how many ore nodes are in a chunk
    pub clust_size: i16,               // how large (in nodes) a chunk of ore is
    pub y_min: i16,
    pub y_max: i16,
    pub ore_param2: u8,                // to set node-specific attributes
    pub flags: u32,                    // attributes for this ore
    pub nthresh: f32,                  // threshold for noise at which an ore is placed
    pub np: NoiseParams,               // noise for distribution of clusters (uniform scattering if unused)
    pub biomes: HashSet<Biome>,
}

impl Default for OreParams {
    fn default() -> Self {
        OreParams {
            c_ore: CONTENT_AIR,
            c_wherein: Vec::new(),
            clust_scarcity: 1,
            clust_num_ores: 0,
            clust_size: 0,
            y_min: 0,
            y_max: 0,
            ore_param2: 0,
            flags: 0,
            nthresh: 0.0,
            np: NoiseParams::default(),
            biomes: HashSet::new(),
        }
    }
}

/// `Option<Noise>` accessors that panic instead of `unwrap` (denied lint).
fn noise_mut(o: &mut Option<Noise>) -> &mut Noise {
    match o {
        Some(n) => n,
        None => panic!("ore noise used before initialization"),
    }
}

fn noise_ref(o: &Option<Noise>) -> &Noise {
    match o {
        Some(n) => n,
        None => panic!("ore noise used before initialization"),
    }
}

fn check_noise(
    r: Result<Noise, InvalidNoiseParamsException>,
) -> Noise {
    match r {
        Ok(n) => n,
        Err(e) => panic!("InvalidNoiseParamsException: {}", e.0),
    }
}

fn check_range(pr: &mut PcgRandom, min: i32, max: i32) -> i32 {
    match pr.range(min, max) {
        Ok(v) => v,
        Err(e) => panic!("PrngException: {}", e.0),
    }
}

/// `CONTAINS(c_wherein, ...)` helper.
fn wherein_contains(p: &OreParams, c: ContentT) -> bool {
    p.c_wherein.contains(&c)
}

/// Upstream `Ore` base class: trait object with shared params + `generate`.
pub trait Ore {
    fn params(&self) -> &OreParams;
    fn params_mut(&mut self) -> &mut OreParams;

    /// Whether the concrete type lazily needs a noise object (`needs_noise`).
    fn needs_noise(&self) -> bool;

    /// Upstream `Ore::generate` pure virtual.
    fn generate(
        &mut self,
        vm: &mut VoxelManipulator,
        mapseed: i32,
        blockseed: u32,
        nmin: V3s16,
        nmax: V3s16,
        biomemap: Option<&[Biome]>,
    );

    /// Upstream `Ore::placeOre` — Y range clamp and early outs.
    fn place_ore(
        &mut self,
        vm: &mut VoxelManipulator,
        mapseed: i32,
        blockseed: u32,
        nmin: V3s16,
        nmax: V3s16,
        biomemap: Option<&[Biome]>,
    ) -> usize {
        let p = self.params();
        if nmin.y > p.y_max || nmax.y < p.y_min {
            return 0;
        }

        let actual_ymin = nmin.y.max(p.y_min);
        let actual_ymax = nmax.y.min(p.y_max);
        if p.clust_size >= actual_ymax - actual_ymin + 1 {
            return 0;
        }

        let nmin = V3s16::new(nmin.x, actual_ymin, nmin.z);
        let nmax = V3s16::new(nmax.x, actual_ymax, nmax.z);
        self.generate(vm, mapseed, blockseed, nmin, nmax, biomemap);

        1
    }
}

/// Upstream `OreScatter`.
#[derive(Debug, Clone)]
pub struct OreScatter {
    pub p: OreParams,
}

impl OreScatter {
    pub fn new() -> Self {
        OreScatter { p: OreParams::default() }
    }
}

impl Default for OreScatter {
    fn default() -> Self {
        Self::new()
    }
}

impl Ore for OreScatter {
    fn params(&self) -> &OreParams {
        &self.p
    }
    fn params_mut(&mut self) -> &mut OreParams {
        &mut self.p
    }
    fn needs_noise(&self) -> bool {
        false
    }

    fn generate(
        &mut self,
        vm: &mut VoxelManipulator,
        _mapseed: i32,
        blockseed: u32,
        nmin: V3s16,
        nmax: V3s16,
        biomemap: Option<&[Biome]>,
    ) {
        let mut pr = PcgRandom::new(blockseed as u64);
        let p = self.params().clone();
        let n_ore = MapNode::new(p.c_ore, 0, p.ore_param2);

        let sizex = (nmax.x - nmin.x + 1) as u32;
        let volume = ((nmax.x - nmin.x + 1) as u32)
            * ((nmax.y - nmin.y + 1) as u32)
            * ((nmax.z - nmin.z + 1) as u32);
        let csize = p.clust_size as u32;
        let cvolume = csize * csize * csize;
        let nclusters = volume / p.clust_scarcity;

        for _ in 0..nclusters {
            let x0 = check_range(&mut pr, nmin.x as i32, nmax.x as i32 - csize as i32 + 1);
            let y0 = check_range(&mut pr, nmin.y as i32, nmax.y as i32 - csize as i32 + 1);
            let z0 = check_range(&mut pr, nmin.z as i32, nmax.z as i32 - csize as i32 + 1);

            if (p.flags & OREFLAG_USE_NOISE) != 0
                && noise_fractal_3d(&p.np, x0 as f32, y0 as f32, z0 as f32, _mapseed) < p.nthresh
            {
                continue;
            }

            if let Some(biomemap) = biomemap {
                if !p.biomes.is_empty() {
                    let index =
                        (sizex as i32 * (z0 - nmin.z as i32) + (x0 - nmin.x as i32)) as usize;
                    if !p.biomes.contains(&biomemap[index]) {
                        continue;
                    }
                }
            }

            for z1 in 0..csize {
                for y1 in 0..csize {
                    for x1 in 0..csize {
                        if check_range(&mut pr, 1, cvolume as i32) > p.clust_num_ores as i32 {
                            continue;
                        }

                        let i = vm.m_area.index(
                            (x0 + x1 as i32) as i16,
                            (y0 + y1 as i32) as i16,
                            (z0 + z1 as i32) as i16,
                        );
                        if !wherein_contains(&p, vm.m_data[i as usize].param0) {
                            continue;
                        }

                        vm.m_data[i as usize] = n_ore;
                    }
                }
            }
        }
    }
}

/// Upstream `OreSheet`.
pub struct OreSheet {
    pub p: OreParams,
    pub column_height_min: u16,
    pub column_height_max: u16,
    pub column_midpoint_factor: f32,
    /// Lazily created 2D noise (upstream `Ore::noise`, on demand).
    pub noise: Option<Noise>,
}

impl OreSheet {
    pub fn new() -> Self {
        OreSheet {
            p: OreParams::default(),
            column_height_min: 0,
            column_height_max: 0,
            column_midpoint_factor: 0.0,
            noise: None,
        }
    }
}

impl Default for OreSheet {
    fn default() -> Self {
        Self::new()
    }
}

impl Ore for OreSheet {
    fn params(&self) -> &OreParams {
        &self.p
    }
    fn params_mut(&mut self) -> &mut OreParams {
        &mut self.p
    }
    fn needs_noise(&self) -> bool {
        true
    }

    fn generate(
        &mut self,
        vm: &mut VoxelManipulator,
        mapseed: i32,
        blockseed: u32,
        nmin: V3s16,
        nmax: V3s16,
        biomemap: Option<&[Biome]>,
    ) {
        let mut pr = PcgRandom::new(blockseed as u64 + 4234);
        let p = self.params().clone();
        let n_ore = MapNode::new(p.c_ore, 0, p.ore_param2);

        let max_height = self.column_height_max;
        let y_start_min = nmin.y as i32 + max_height as i32;
        let y_start_max = nmax.y as i32 - max_height as i32;

        let y_start = if y_start_min < y_start_max {
            check_range(&mut pr, y_start_min, y_start_max)
        } else {
            (y_start_min + y_start_max) / 2
        };

        if self.noise.is_none() {
            let sx = (nmax.x - nmin.x + 1) as u32;
            let sz = (nmax.z - nmin.z + 1) as u32;
            self.noise = Some(check_noise(Noise::new(&p.np, 0, sx, sz, 1)));
        }
        let noise = noise_mut(&mut self.noise);
        noise.seed = mapseed + y_start;
        let result = noise.noise_map_2d(nmin.x as f32, nmin.z as f32, None).to_vec();

        let mut index = 0usize;
        for z in nmin.z..=nmax.z {
            for x in nmin.x..=nmax.x {
                let noiseval = result[index];
                if noiseval < p.nthresh {
                    index += 1;
                    continue;
                }

                if let Some(biomemap) = biomemap {
                    if !p.biomes.is_empty() && !p.biomes.contains(&biomemap[index]) {
                        index += 1;
                        continue;
                    }
                }

                let height =
                    check_range(&mut pr, self.column_height_min as i32, self.column_height_max as i32)
                        as u16;
                // `int ymidpoint = y_start + noiseval;` — float truncation quirk.
                let ymidpoint = (y_start as f32 + noiseval) as i32;
                let y0 = (nmin.y as i32)
                    .max((ymidpoint as f32 - height as f32 * (1.0 - self.column_midpoint_factor)) as i32);
                let y1 = (nmax.y as i32).min(y0 + height as i32 - 1);

                for y in y0..=y1 {
                    let i = vm.m_area.index(x, y as i16, z);
                    if i < 0 || i as usize >= vm.m_data.len() {
                        continue;
                    }
                    if !wherein_contains(&p, vm.m_data[i as usize].param0) {
                        continue;
                    }

                    vm.m_data[i as usize] = n_ore;
                }

                index += 1;
            }
        }
    }
}

/// Upstream `OrePuff`.
pub struct OrePuff {
    pub p: OreParams,
    pub np_puff_top: NoiseParams,
    pub np_puff_bottom: NoiseParams,
    /// Lazily created 2D noise (upstream `Ore::noise`, on demand).
    pub noise: Option<Noise>,
    pub noise_puff_top: Option<Noise>,
    pub noise_puff_bottom: Option<Noise>,
}

impl OrePuff {
    pub fn new() -> Self {
        OrePuff {
            p: OreParams::default(),
            np_puff_top: NoiseParams::default(),
            np_puff_bottom: NoiseParams::default(),
            noise: None,
            noise_puff_top: None,
            noise_puff_bottom: None,
        }
    }
}

impl Default for OrePuff {
    fn default() -> Self {
        Self::new()
    }
}

impl Ore for OrePuff {
    fn params(&self) -> &OreParams {
        &self.p
    }
    fn params_mut(&mut self) -> &mut OreParams {
        &mut self.p
    }
    fn needs_noise(&self) -> bool {
        true
    }

    fn generate(
        &mut self,
        vm: &mut VoxelManipulator,
        mapseed: i32,
        blockseed: u32,
        nmin: V3s16,
        nmax: V3s16,
        biomemap: Option<&[Biome]>,
    ) {
        let mut pr = PcgRandom::new(blockseed as u64 + 4234);
        let p = self.params().clone();
        let n_ore = MapNode::new(p.c_ore, 0, p.ore_param2);

        let y_start = check_range(&mut pr, nmin.y as i32, nmax.y as i32);

        if self.noise.is_none() {
            let sx = (nmax.x - nmin.x + 1) as u32;
            let sz = (nmax.z - nmin.z + 1) as u32;
            self.noise = Some(check_noise(Noise::new(&p.np, 0, sx, sz, 1)));
            self.noise_puff_top = Some(check_noise(Noise::new(&self.np_puff_top, 0, sx, sz, 1)));
            self.noise_puff_bottom =
                Some(check_noise(Noise::new(&self.np_puff_bottom, 0, sx, sz, 1)));
        }

        {
            let noise = noise_mut(&mut self.noise);
            noise.seed = mapseed + y_start;
        }
        let result = {
            let noise = noise_mut(&mut self.noise);
            noise.noise_map_2d(nmin.x as f32, nmin.z as f32, None).to_vec()
        };

        let mut noise_generated = false;

        let mut index = 0usize;
        for z in nmin.z..=nmax.z {
            for x in nmin.x..=nmax.x {
                let noiseval = result[index];
                if noiseval < p.nthresh {
                    index += 1;
                    continue;
                }

                if let Some(biomemap) = biomemap {
                    if !p.biomes.is_empty() && !p.biomes.contains(&biomemap[index]) {
                        index += 1;
                        continue;
                    }
                }

                if !noise_generated {
                    noise_generated = true;
                    noise_mut(&mut self.noise_puff_top)
                        .noise_map_2d_mut(nmin.x as f32, nmin.z as f32, None);
                    noise_mut(&mut self.noise_puff_bottom)
                        .noise_map_2d_mut(nmin.x as f32, nmin.z as f32, None);
                }

                let ntop = noise_ref(&self.noise_puff_top).result[index];
                let nbottom = noise_ref(&self.noise_puff_bottom).result[index];

                let (ntop, nbottom) = if (p.flags & OREFLAG_PUFF_CLIFFS) == 0 {
                    let ndiff = noiseval - p.nthresh;
                    if ndiff < 1.0 {
                        (ntop * ndiff, nbottom * ndiff)
                    } else {
                        (ntop, nbottom)
                    }
                } else {
                    (ntop, nbottom)
                };

                let ymid = y_start;
                let mut y0 = (ymid as f32 - nbottom) as i32;
                let mut y1 = (ymid as f32 + ntop) as i32;

                if (p.flags & OREFLAG_PUFF_ADDITIVE) != 0 && y0 > y1 {
                    std::mem::swap(&mut y0, &mut y1);
                }

                for y in y0..=y1 {
                    let i = vm.m_area.index(x, y as i16, z);
                    if i < 0 || i as usize >= vm.m_data.len() {
                        continue;
                    }
                    if !wherein_contains(&p, vm.m_data[i as usize].param0) {
                        continue;
                    }

                    vm.m_data[i as usize] = n_ore;
                }

                index += 1;
            }
        }
    }
}

/// Upstream `OreBlob`.
pub struct OreBlob {
    pub p: OreParams,
    /// Lazily created 3D noise (upstream `Ore::noise`, on demand).
    pub noise: Option<Noise>,
}

impl OreBlob {
    pub fn new() -> Self {
        OreBlob { p: OreParams::default(), noise: None }
    }
}

impl Default for OreBlob {
    fn default() -> Self {
        Self::new()
    }
}

impl Ore for OreBlob {
    fn params(&self) -> &OreParams {
        &self.p
    }
    fn params_mut(&mut self) -> &mut OreParams {
        &mut self.p
    }
    fn needs_noise(&self) -> bool {
        true
    }

    fn generate(
        &mut self,
        vm: &mut VoxelManipulator,
        mapseed: i32,
        blockseed: u32,
        nmin: V3s16,
        nmax: V3s16,
        biomemap: Option<&[Biome]>,
    ) {
        let mut pr = PcgRandom::new(blockseed as u64 + 2404);
        let p = self.params().clone();
        let n_ore = MapNode::new(p.c_ore, 0, p.ore_param2);

        let sizex = (nmax.x - nmin.x + 1) as u32;
        let volume = ((nmax.x - nmin.x + 1) as u32)
            * ((nmax.y - nmin.y + 1) as u32)
            * ((nmax.z - nmin.z + 1) as u32);
        let csize = p.clust_size as u32;
        let nblobs = volume / p.clust_scarcity;

        if self.noise.is_none() {
            self.noise = Some(check_noise(Noise::new(&p.np, mapseed, csize, csize, csize)));
        }

        for i in 0..nblobs {
            let x0 = check_range(&mut pr, nmin.x as i32, nmax.x as i32 - csize as i32 + 1);
            let y0 = check_range(&mut pr, nmin.y as i32, nmax.y as i32 - csize as i32 + 1);
            let z0 = check_range(&mut pr, nmin.z as i32, nmax.z as i32 - csize as i32 + 1);

            if let Some(biomemap) = biomemap {
                if !p.biomes.is_empty() {
                    let bmapidx =
                        (sizex as i32 * (z0 - nmin.z as i32) + (x0 - nmin.x as i32)) as usize;
                    if !p.biomes.contains(&biomemap[bmapidx]) {
                        continue;
                    }
                }
            }

            let mut noise_generated = false;
            {
                let noise = noise_mut(&mut self.noise);
                noise.seed = blockseed as i32 + i as i32;
            }

            let mut index = 0usize;
            for z1 in 0..csize {
                for y1 in 0..csize {
                    for x1 in 0..csize {
                        let vi = vm.m_area.index(
                            (x0 + x1 as i32) as i16,
                            (y0 + y1 as i32) as i16,
                            (z0 + z1 as i32) as i16,
                        );
                        if !wherein_contains(&p, vm.m_data[vi as usize].param0) {
                            index += 1;
                            continue;
                        }

                        // Lazily generate noise only if there's a chance of ore
                        // being placed. This simple optimization makes calls 6x
                        // faster on average.
                        if !noise_generated {
                            noise_generated = true;
                            noise_mut(&mut self.noise)
                                .noise_map_3d_mut(x0 as f32, y0 as f32, z0 as f32, None);
                        }

                        let noiseval = noise_ref(&self.noise).result[index];

                        let xdist = x1 as i32 - (csize / 2) as i32;
                        let ydist = y1 as i32 - (csize / 2) as i32;
                        let zdist = z1 as i32 - (csize / 2) as i32;

                        let noiseval = noiseval
                            - ((xdist * xdist + ydist * ydist + zdist * zdist) as f32).sqrt()
                                / csize as f32;

                        if noiseval < p.nthresh {
                            index += 1;
                            continue;
                        }

                        vm.m_data[vi as usize] = n_ore;
                        index += 1;
                    }
                }
            }
        }
    }
}

/// Upstream `OreVein`.
pub struct OreVein {
    pub p: OreParams,
    pub random_factor: f32,
    pub noise: Option<Noise>,
    pub noise2: Option<Noise>,
    pub sizey_prev: i32,
}

impl OreVein {
    pub fn new() -> Self {
        OreVein {
            p: OreParams::default(),
            random_factor: 0.0,
            noise: None,
            noise2: None,
            sizey_prev: 0,
        }
    }
}

impl Default for OreVein {
    fn default() -> Self {
        Self::new()
    }
}

impl Ore for OreVein {
    fn params(&self) -> &OreParams {
        &self.p
    }
    fn params_mut(&mut self) -> &mut OreParams {
        &mut self.p
    }
    fn needs_noise(&self) -> bool {
        true
    }

    fn generate(
        &mut self,
        vm: &mut VoxelManipulator,
        mapseed: i32,
        blockseed: u32,
        nmin: V3s16,
        nmax: V3s16,
        biomemap: Option<&[Biome]>,
    ) {
        let mut pr = PcgRandom::new(blockseed as u64 + 520);
        let p = self.params().clone();
        let n_ore = MapNode::new(p.c_ore, 0, p.ore_param2);

        let sizex = nmax.x - nmin.x + 1;
        let sizey = nmax.y - nmin.y + 1;
        // Because this ore uses 3D noise the noisemap Y size can be different in
        // different mapchunks due to ore Y limits. So recreate the noise objects
        // if Y size has changed.
        // Because these noise objects are created multiple times for this ore type
        // it is necessary to recreate them here.
        if self.noise.is_none() || sizey as i32 != self.sizey_prev {
            let sizez = nmax.z - nmin.z + 1;
            self.noise = Some(check_noise(Noise::new(
                &p.np,
                mapseed,
                sizex as u32,
                sizey as u32,
                sizez as u32,
            )));
            self.noise2 = Some(check_noise(Noise::new(
                &p.np,
                mapseed + 436,
                sizex as u32,
                sizey as u32,
                sizez as u32,
            )));
            self.sizey_prev = sizey as i32;
        }

        let mut noise_generated = false;
        let mut result = Vec::new();
        let mut result2 = Vec::new();

        let mut index = 0usize;
        for z in nmin.z..=nmax.z {
            for y in nmin.y..=nmax.y {
                for x in nmin.x..=nmax.x {
                    let vi = vm.m_area.index(x, y, z);
                    if vi < 0 || vi as usize >= vm.m_data.len() {
                        index += 1;
                        continue;
                    }
                    if !wherein_contains(&p, vm.m_data[vi as usize].param0) {
                        index += 1;
                        continue;
                    }

                    if let Some(biomemap) = biomemap {
                        if !p.biomes.is_empty() {
                            let bmapidx =
                                (sizex as i32 * (z - nmin.z) as i32 + (x - nmin.x) as i32) as usize;
                            if !p.biomes.contains(&biomemap[bmapidx]) {
                                index += 1;
                                continue;
                            }
                        }
                    }

                    // Same lazy generation optimization as in OreBlob
                    if !noise_generated {
                        noise_generated = true;
                        result = noise_mut(&mut self.noise)
                            .noise_map_3d(nmin.x as f32, nmin.y as f32, nmin.z as f32, None)
                            .to_vec();
                        result2 = noise_mut(&mut self.noise2)
                            .noise_map_3d(nmin.x as f32, nmin.y as f32, nmin.z as f32, None)
                            .to_vec();
                    }

                    // randval ranges from -1..1
                    //
                    // Note: can generate values slightly larger than 1 but this
                    // can't be changed as mapgen must be deterministic across
                    // versions.
                    let randval = (pr.next() as f32
                        / ((PcgRandom::RANDOM_RANGE / 2) as f32))
                        - 1.0;
                    let noiseval = contour(result[index]);
                    let noiseval2 = contour(result2[index]);
                    if noiseval * noiseval2 + randval * self.random_factor < p.nthresh {
                        index += 1;
                        continue;
                    }

                    vm.m_data[vi as usize] = n_ore;
                    index += 1;
                }
            }
        }
    }
}

/// Upstream `OreStratum`.
pub struct OreStratum {
    pub p: OreParams,
    pub np_stratum_thickness: NoiseParams,
    pub noise_stratum_thickness: Option<Noise>,
    pub stratum_thickness: u16,
    /// Lazily created 2D noise for the stratum midpoint (upstream `Ore::noise`).
    pub noise: Option<Noise>,
}

impl OreStratum {
    pub fn new() -> Self {
        OreStratum {
            p: OreParams::default(),
            np_stratum_thickness: NoiseParams::default(),
            noise_stratum_thickness: None,
            stratum_thickness: 0,
            noise: None,
        }
    }
}

impl Default for OreStratum {
    fn default() -> Self {
        Self::new()
    }
}

impl Ore for OreStratum {
    fn params(&self) -> &OreParams {
        &self.p
    }
    fn params_mut(&mut self) -> &mut OreParams {
        &mut self.p
    }
    fn needs_noise(&self) -> bool {
        false
    }

    fn generate(
        &mut self,
        vm: &mut VoxelManipulator,
        _mapseed: i32,
        blockseed: u32,
        nmin: V3s16,
        nmax: V3s16,
        biomemap: Option<&[Biome]>,
    ) {
        let mut pr = PcgRandom::new(blockseed as u64 + 4234);
        let p = self.params().clone();
        let n_ore = MapNode::new(p.c_ore, 0, p.ore_param2);

        let mut midpoint_result = Vec::new();
        let mut thickness_result = Vec::new();

        if (p.flags & OREFLAG_USE_NOISE) != 0 {
            if self.noise.is_none() {
                let sx = (nmax.x - nmin.x + 1) as u32;
                let sz = (nmax.z - nmin.z + 1) as u32;
                self.noise = Some(check_noise(Noise::new(&p.np, 0, sx, sz, 1)));
            }
            midpoint_result = noise_mut(&mut self.noise)
                .noise_map_2d(nmin.x as f32, nmin.z as f32, None)
                .to_vec();
        }

        if (p.flags & OREFLAG_USE_NOISE2) != 0 {
            if self.noise_stratum_thickness.is_none() {
                let sx = (nmax.x - nmin.x + 1) as u32;
                let sz = (nmax.z - nmin.z + 1) as u32;
                self.noise_stratum_thickness = Some(check_noise(Noise::new(
                    &self.np_stratum_thickness,
                    0,
                    sx,
                    sz,
                    1,
                )));
            }
            thickness_result = noise_mut(&mut self.noise_stratum_thickness)
                .noise_map_2d(nmin.x as f32, nmin.z as f32, None)
                .to_vec();
        }

        let mut index = 0usize;

        for z in nmin.z..=nmax.z {
            for x in nmin.x..=nmax.x {
                if let Some(biomemap) = biomemap {
                    if !p.biomes.is_empty() && !p.biomes.contains(&biomemap[index]) {
                        index += 1;
                        continue;
                    }
                }

                let y0;
                let y1;

                if (p.flags & OREFLAG_USE_NOISE) != 0 {
                    let nhalfthick = if (p.flags & OREFLAG_USE_NOISE2) != 0 {
                        thickness_result[index]
                    } else {
                        self.stratum_thickness as f32
                    } / 2.0;
                    let nmid = midpoint_result[index];
                    y0 = (nmin.y as i32).max((nmid - nhalfthick).ceil() as i32);
                    y1 = (nmax.y as i32).min((nmid + nhalfthick) as i32);
                } else {
                    // Simple horizontal stratum
                    y0 = nmin.y as i32;
                    y1 = nmax.y as i32;
                }

                for y in y0..=y1 {
                    if check_range(&mut pr, 1, p.clust_scarcity as i32) != 1 {
                        continue;
                    }

                    let i = vm.m_area.index(x, y as i16, z);
                    if i < 0 || i as usize >= vm.m_data.len() {
                        continue;
                    }
                    if !wherein_contains(&p, vm.m_data[i as usize].param0) {
                        continue;
                    }

                    vm.m_data[i as usize] = n_ore;
                }

                index += 1;
            }
        }
    }
}

/// Upstream `OreManager` — snapshot port is a `Vec` of boxed trait objects.
#[derive(Default)]
pub struct OreManager {
    pub ores: Vec<Box<dyn Ore>>,
}

impl OreManager {
    /// Upstream `OreManager::create` (per-type constructor).
    pub fn create(ore_type: OreType) -> Box<dyn Ore> {
        match ore_type {
            OreType::Scatter => Box::new(OreScatter::new()),
            OreType::Sheet => Box::new(OreSheet::new()),
            OreType::Puff => Box::new(OrePuff::new()),
            OreType::Blob => Box::new(OreBlob::new()),
            OreType::Vein => Box::new(OreVein::new()),
            OreType::Stratum => Box::new(OreStratum::new()),
        }
    }

    pub fn clear(&mut self) {
        self.ores.clear();
    }

    /// Upstream `OreManager::placeAllOres`.
    pub fn place_all_ores(
        &mut self,
        vm: &mut VoxelManipulator,
        mapseed: i32,
        mut blockseed: u32,
        nmin: V3s16,
        nmax: V3s16,
        biomemap: Option<&[Biome]>,
    ) -> usize {
        let mut nplaced = 0usize;

        for ore in self.ores.iter_mut() {
            nplaced += ore.place_ore(vm, mapseed, blockseed, nmin, nmax, biomemap);
            blockseed = blockseed.wrapping_add(1);
        }

        nplaced
    }
}
