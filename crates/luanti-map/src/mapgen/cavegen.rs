//! Cave generation classes used by MapgenV7 (upstream: src/mapgen/cavegen.cpp
//! — CavesNoiseIntersection, CavernsNoise, CavesRandomWalk; CavesV6 is not
//! part of this slice).
//!
//! Bit-exact quirks preserved:
//! - CavesNoiseIntersection/CavernsNoise use 3D noise with 1-down
//!   overgeneration (`csize.Y + 1`), noise origin `nmin.Y - 1`, and 3D noise
//!   indices based on `zstride_1d = csize.X * (csize.Y + 1)` starting at the
//!   column top.
//! - Tunnel rule: `contour(cave1) * contour(cave2) > cave_width`.
//! - Cavern rule: `|noise| * cavern_amp > threshold` where
//!   `cavern_amp = min((limit - y) / taper, 1)`, and `near_cavern` is set
//!   when the amplitude exceeds `threshold - 0.1`.
//! - CavesRandomWalk drives every PseudoRandom call identically to upstream,
//!   including calls skipped only by `continue` (order is preserved).

use super::biomegen::{BiomeGen, BiomeManager, BiomeT};
use super::{MMVManip, VMANIP_FLAG_CAVE};
use crate::irr_math::V3s16;
use crate::mapnode::{MapNode, CONTENT_AIR, CONTENT_IGNORE};
use crate::nodedef::NodeDefManager;
use crate::voxel::VoxelArea;
use luanti_util::noise::{contour, myfloor, noise_fractal_3d, Noise, NoiseParams, PseudoRandom};
use luanti_util::numeric::MAP_BLOCKSIZE;
use std::rc::Rc;

fn mymax(a: i32, b: i32) -> i32 {
    if a > b { a } else { b }
}

fn rangelim_i32(v: i32, min: i32, max: i32) -> i32 {
    if v < min {
        min
    } else if v > max {
        max
    } else {
        v
    }
}

/// Deprecated cave-liquid noise params (upstream static
/// nparams_caveliquids).
pub fn nparams_caveliquids() -> NoiseParams {
    NoiseParams::new(0.0, 1.0,
        luanti_util::vector::V3f::new(150.0, 150.0, 150.0),
        776, 3, 0.6, 2.0, luanti_util::noise::NOISE_FLAG_DEFAULTS)
}

/// Upstream class CavesNoiseIntersection.
pub struct CavesNoiseIntersection<'a> {
    ndef: &'a NodeDefManager,
    bmgr: Rc<BiomeManager>,
    bmgn: &'a dyn BiomeGen,

    csize: V3s16,
    cave_width: f32,

    ystride: i32,
    zstride_1d: i32,

    noise_cave1: Noise,
    noise_cave2: Noise,
}

impl<'a> CavesNoiseIntersection<'a> {
    /// Upstream CavesNoiseIntersection::CavesNoiseIntersection.
    pub fn new(
        nodedef: &'a NodeDefManager,
        biomemgr: &Rc<BiomeManager>,
        biomegen: &'a dyn BiomeGen,
        chunksize: V3s16,
        np_cave1: &NoiseParams,
        np_cave2: &NoiseParams,
        seed: i32,
        cave_width: f32,
    ) -> Result<Self, luanti_util::noise::InvalidNoiseParamsException> {
        // Noises are created using 1-down overgeneration
        // A Nx-by-1-by-Nz-sized plane is at the bottom of the desired for
        // re-carving the solid overtop placed for blocking sunlight
        Ok(CavesNoiseIntersection {
            ndef: nodedef,
            bmgr: Rc::new(BiomeManager { objects: biomemgr.objects.clone() }),
            bmgn: biomegen,
            csize: chunksize,
            cave_width,
            ystride: chunksize.x as i32,
            zstride_1d: (chunksize.x * (chunksize.y + 1)) as i32,
            noise_cave1: Noise::new(np_cave1, seed, chunksize.x as u32, (chunksize.y + 1) as u32, chunksize.z as u32)?,
            noise_cave2: Noise::new(np_cave2, seed, chunksize.x as u32, (chunksize.y + 1) as u32, chunksize.z as u32)?,
        })
    }

    /// Upstream CavesNoiseIntersection::generateCaves.
    pub fn generate_caves(&mut self, vm: &mut MMVManip, nmin: V3s16, nmax: V3s16, biomemap: &[BiomeT]) {
        self.noise_cave1.noise_map_3d_mut(nmin.x as f32, (nmin.y - 1) as f32, nmin.z as f32, None);
        self.noise_cave2.noise_map_3d_mut(nmin.x as f32, (nmin.y - 1) as f32, nmin.z as f32, None);

        let em = vm.m_area.get_extent();
        let mut index2d = 0usize; // Biomemap index

        for z in nmin.z..=nmax.z {
            for x in nmin.x..=nmax.x {
                let mut column_is_open = false; // Is column open to overground
                let mut is_under_river = false; // Is column under river water
                let mut is_under_tunnel = false; // Is tunnel or is under tunnel
                let mut is_top_filler_above = false; // Is top or filler above node
                // Indexes at column top
                let mut vi = vm.m_area.index(x, nmax.y, z) as u32;
                let mut index3d = (z - nmin.z) as i32 * self.zstride_1d
                    + self.csize.y as i32 * self.ystride
                    + (x - nmin.x) as i32; // 3D noise index
                // Biome of column
                let mut biome = self.bmgr.get_raw(biomemap[index2d]).unwrap_or_else(|| panic!("unexpected None in mapgen state"));
                let depth_top = biome.depth_top;
                let base_filler = depth_top + biome.depth_filler;
                let depth_riverbed = biome.depth_riverbed;
                let mut nplaced: u16 = 0;

                let mut biome_y_next = self.bmgn.get_next_transition_y(nmax.y);

                // Don't excavate the overgenerated stone at nmax.Y + 1,
                // this creates a 'roof' over the tunnel, preventing light in
                // tunnels at mapchunk borders when generating mapchunks upwards.
                // This 'roof' is removed when the mapchunk above is generated.
                let mut y = nmax.y;
                while y >= nmin.y - 1 {
                    // We need this check to make sure that biomes don't generate too far down
                    if y <= biome_y_next {
                        biome = self.bmgn.get_biome_at_index(index2d, V3s16::new(x, y, z)).unwrap_or_else(|| panic!("unexpected None in mapgen state"));
                        biome_y_next = self.bmgn.get_next_transition_y(y);
                    }

                    let c = vm.m_data[vi as usize].get_content();

                    if c == CONTENT_AIR
                        || c == biome.c_water_top
                        || c == biome.c_water
                    {
                        column_is_open = true;
                        is_top_filler_above = false;
                        index3d -= self.ystride;
                        VoxelArea::add_y(em, &mut vi, -1);
                        y -= 1;
                        continue;
                    }

                    if c == biome.c_river_water {
                        column_is_open = true;
                        is_under_river = true;
                        is_top_filler_above = false;
                        index3d -= self.ystride;
                        VoxelArea::add_y(em, &mut vi, -1);
                        y -= 1;
                        continue;
                    }

                    // Ground
                    let d1 = contour(self.noise_cave1.result[index3d as usize]);
                    let d2 = contour(self.noise_cave2.result[index3d as usize]);

                    if d1 * d2 > self.cave_width && self.ndef.get(c).is_ground_content {
                        // In tunnel and ground content, excavate
                        vm.m_data[vi as usize] = MapNode::from_content(CONTENT_AIR);
                        is_under_tunnel = true;
                        // If tunnel roof is top or filler, replace with stone
                        if is_top_filler_above {
                            vm.m_data[(vi + em.x as u32) as usize] = MapNode::from_content(biome.c_stone);
                        }
                        is_top_filler_above = false;
                    } else if column_is_open
                        && is_under_tunnel
                        && (c == biome.c_stone || c == biome.c_filler)
                    {
                        // Tunnel entrance floor, place biome surface nodes
                        if is_under_river {
                            if nplaced < depth_riverbed as u16 {
                                vm.m_data[vi as usize] = MapNode::from_content(biome.c_riverbed);
                                is_top_filler_above = true;
                                nplaced += 1;
                            } else {
                                // Disable top/filler placement
                                column_is_open = false;
                                is_under_river = false;
                                is_under_tunnel = false;
                            }
                        } else if nplaced < depth_top as u16 {
                            vm.m_data[vi as usize] = MapNode::from_content(biome.c_top);
                            is_top_filler_above = true;
                            nplaced += 1;
                        } else if nplaced < base_filler as u16 {
                            vm.m_data[vi as usize] = MapNode::from_content(biome.c_filler);
                            is_top_filler_above = true;
                            nplaced += 1;
                        } else {
                            // Disable top/filler placement
                            column_is_open = false;
                            is_under_tunnel = false;
                        }
                    } else {
                        // Not tunnel or tunnel entrance floor
                        // Check node for possible replacing with stone for tunnel roof
                        if c == biome.c_top || c == biome.c_filler {
                            is_top_filler_above = true;
                        }
                        column_is_open = false;
                    }

                    index3d -= self.ystride;
                    VoxelArea::add_y(em, &mut vi, -1);
                    y -= 1;
                }

                index2d += 1;
            }
        }
    }
}

/// Upstream class CavernsNoise.
pub struct CavernsNoise {
    csize: V3s16,
    cavern_limit: f32,
    cavern_taper: f32,
    cavern_threshold: f32,

    ystride: i32,
    zstride_1d: i32,

    noise_cavern: Noise,
}

impl CavernsNoise {
    /// Upstream CavernsNoise::CavernsNoise (ndef is only used for
    /// water/lava content lookup by the caller in this slice).
    pub fn new(
        chunksize: V3s16,
        np_cavern: &NoiseParams,
        seed: i32,
        cavern_limit: i16,
        cavern_taper: i16,
        cavern_threshold: f32,
    ) -> Result<Self, luanti_util::noise::InvalidNoiseParamsException> {
        // Noise is created using 1-down overgeneration
        // A Nx-by-1-by-Nz-sized plane is at the bottom of the desired for
        // re-carving the solid overtop placed for blocking sunlight
        Ok(CavernsNoise {
            csize: chunksize,
            cavern_limit: cavern_limit as f32,
            cavern_taper: cavern_taper as f32,
            cavern_threshold,
            ystride: chunksize.x as i32,
            zstride_1d: (chunksize.x * (chunksize.y + 1)) as i32,
            noise_cavern: Noise::new(np_cavern, seed, chunksize.x as u32, (chunksize.y + 1) as u32, chunksize.z as u32)?,
        })
    }

    /// Upstream CavernsNoise::generateCaverns (upstream stores m_ndef in the
    /// constructor; we take it per call).
    pub fn generate_caverns(&mut self, ndef: &NodeDefManager, vm: &mut MMVManip, nmin: V3s16, nmax: V3s16) -> bool {
        // Calculate noise
        self.noise_cavern.noise_map_3d_mut(nmin.x as f32, (nmin.y - 1) as f32, nmin.z as f32, None);

        // Cache cavern_amp values (index zero at column top)
        let mut cavern_amp: Vec<f32> = vec![0.0; (self.csize.y + 1) as usize];
        let mut idx = 0usize;
        let mut y = nmax.y;
        while y >= nmin.y - 1 {
            cavern_amp[idx] = ((self.cavern_limit - y as f32) / self.cavern_taper).min(1.0);
            idx += 1;
            y -= 1;
        }

        // Place nodes
        let mut near_cavern = false;
        let em = vm.m_area.get_extent();

        for z in nmin.z..=nmax.z {
            for x in nmin.x..=nmax.x {
                // Reset cave_amp index to column top
                let mut cavern_amp_index = 0usize;
                // Initial voxelmanip index at column top
                let mut vi = vm.m_area.index(x, nmax.y, z) as u32;
                // Initial 3D noise index at column top
                let mut index3d = (z - nmin.z) as i32 * self.zstride_1d
                    + self.csize.y as i32 * self.ystride
                    + (x - nmin.x) as i32;
                // Don't excavate the overgenerated stone at node_max.Y + 1,
                // this creates a 'roof' over the cavern, preventing light in
                // caverns at mapchunk borders when generating mapchunks upwards.
                // This 'roof' is excavated when the mapchunk above is generated.
                let mut y = nmax.y;
                while y >= nmin.y - 1 {
                    let c = vm.m_data[vi as usize].get_content();
                    let n_absamp_cavern =
                        self.noise_cavern.result[index3d as usize].abs() * cavern_amp[cavern_amp_index];
                    // Disable CavesRandomWalk at a safe distance from caverns
                    // to avoid excessively spreading liquids in caverns.
                    if n_absamp_cavern > self.cavern_threshold - 0.1 {
                        near_cavern = true;
                        if n_absamp_cavern > self.cavern_threshold
                            && ndef.get(c).is_ground_content
                        {
                            vm.m_data[vi as usize] = MapNode::from_content(CONTENT_AIR);
                        }
                    }
                    index3d -= self.ystride;
                    VoxelArea::add_y(em, &mut vi, -1);
                    cavern_amp_index += 1;
                    y -= 1;
                }
            }
        }

        near_cavern
    }
}

/// Upstream class CavesRandomWalk.
pub struct CavesRandomWalk<'a, 'b> {
    ndef: &'a NodeDefManager,
    gennotify: Option<&'a mut super::GenerateNotifier>,
    seed: i32,
    water_level: i16,
    np_caveliquids: NoiseParams,
    large_cave_flooded: f32,
    bmgn: Option<&'a dyn BiomeGen>,

    c_water_source: crate::mapnode::ContentT,
    c_lava_source: crate::mapnode::ContentT,

    // Configuration
    large_cave: bool,
    flooded: bool,
    use_biome_liquid: bool,
    c_biome_liquid: crate::mapnode::ContentT,

    // State
    node_min: V3s16,
    node_max: V3s16,
    heightmap: Option<&'b [i16]>,
    ystride: i32,

    min_tunnel_diameter: i16,
    max_tunnel_diameter: i16,
    tunnel_routepoints: u16,
    part_max_length_rs: i16,
    large_cave_is_flat: bool,

    // State for makeTunnel
    ps: Option<&'b mut PseudoRandom>,
    orp: crate::irr_math::V3f,
    ar: V3s16,
    of: V3s16,
    route_y_min: i32,
    route_y_max: i32,
    route_start_y_min: i32,
    route_start_y_max: i32,
    main_direction: crate::irr_math::V3f,
    rs: i16,
    vm: Option<&'b mut MMVManip>,
}

impl<'a, 'b> CavesRandomWalk<'a, 'b> {
    /// Upstream CavesRandomWalk::CavesRandomWalk.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        ndef: &'a NodeDefManager,
        gennotify: Option<&'a mut super::GenerateNotifier>,
        seed: i32,
        water_level: i16,
        water_source: crate::mapnode::ContentT,
        lava_source: crate::mapnode::ContentT,
        large_cave_flooded: f32,
        biomegen: Option<&'a dyn BiomeGen>,
    ) -> Self {
        let mut c_water_source = water_source;
        if c_water_source == CONTENT_IGNORE {
            c_water_source = ndef.get_id("mapgen_water_source").unwrap_or(CONTENT_IGNORE);
        }
        if c_water_source == CONTENT_IGNORE {
            c_water_source = CONTENT_AIR;
        }

        let mut c_lava_source = lava_source;
        if c_lava_source == CONTENT_IGNORE {
            c_lava_source = ndef.get_id("mapgen_lava_source").unwrap_or(CONTENT_IGNORE);
        }
        if c_lava_source == CONTENT_IGNORE {
            c_lava_source = CONTENT_AIR;
        }

        CavesRandomWalk {
            ndef,
            gennotify,
            seed,
            water_level,
            np_caveliquids: nparams_caveliquids(),
            large_cave_flooded,
            bmgn: biomegen,
            c_water_source,
            c_lava_source,
            large_cave: false,
            flooded: false,
            use_biome_liquid: false,
            c_biome_liquid: CONTENT_IGNORE,
            node_min: V3s16::new(0, 0, 0),
            node_max: V3s16::new(0, 0, 0),
            heightmap: None,
            ystride: 0,
            min_tunnel_diameter: 2,
            max_tunnel_diameter: 6,
            tunnel_routepoints: 0,
            part_max_length_rs: 0,
            large_cave_is_flat: false,
            ps: None,
            orp: crate::irr_math::V3f::new(0.0, 0.0, 0.0),
            ar: V3s16::new(0, 0, 0),
            of: V3s16::new(0, 0, 0),
            route_y_min: 0,
            route_y_max: 0,
            route_start_y_min: 0,
            route_start_y_max: 0,
            main_direction: crate::irr_math::V3f::new(0.0, 0.0, 0.0),
            rs: 0,
            vm: None,
        }
    }

    /// Upstream CavesRandomWalk::makeCave.
    pub fn make_cave(
        &mut self,
        vm: &'b mut MMVManip,
        nmin: V3s16,
        nmax: V3s16,
        ps: &'b mut PseudoRandom,
        is_large_cave: bool,
        max_stone_height: i16,
        heightmap: Option<&'b [i16]>,
    ) {
        self.vm = Some(vm);
        self.ps = Some(ps);
        self.node_min = nmin;
        self.node_max = nmax;
        self.heightmap = heightmap;
        self.large_cave = is_large_cave;

        self.ystride = (nmax.x - nmin.x + 1) as i32;

        let ps = self.ps.as_mut().unwrap_or_else(|| panic!("unexpected None in mapgen state"));
        self.flooded = ps.range(1, 1000).unwrap_or(0) as f32 <= self.large_cave_flooded * 1000.0;

        // If flooded:
        // Get biome at mapchunk midpoint. If cave liquid defined for biome, use it.
        // If defined liquid is "air", disable 'flooded' to avoid placing "air".
        self.use_biome_liquid = false;
        if self.flooded && self.bmgn.is_some() {
            let midp = V3s16::new(
                nmin.x + (nmax.x - nmin.x) / 2,
                nmin.y + (nmax.y - nmin.y) / 2,
                nmin.z + (nmax.z - nmin.z) / 2,
            );
            let biome = self.bmgn.as_ref().unwrap_or_else(|| panic!("unexpected None in mapgen state")).get_biome_at_point(midp).unwrap_or_else(|| panic!("unexpected None in mapgen state"));
            if biome.c_cave_liquid.first().copied().unwrap_or(CONTENT_IGNORE) != CONTENT_IGNORE {
                self.use_biome_liquid = true;
                let idx = ps
                    .range(0, biome.c_cave_liquid.len() as i32 - 1)
                    .unwrap_or(0) as usize;
                self.c_biome_liquid = biome.c_cave_liquid[idx];
                if self.c_biome_liquid == CONTENT_AIR {
                    self.flooded = false;
                }
            }
        }

        // Set initial parameters from randomness
        let dswitchint = ps.range(1, 14).unwrap_or(0);

        if self.large_cave {
            self.part_max_length_rs = ps.range(2, 4).unwrap_or(0) as i16;
            let inner = ps.range(15, 30).unwrap_or(15);
            self.tunnel_routepoints = ps.range(5, inner).unwrap_or(0) as u16;
            self.min_tunnel_diameter = 5;
            let inner = ps.range(8, 24).unwrap_or(8);
            self.max_tunnel_diameter = ps.range(7, inner).unwrap_or(0) as i16;
        } else {
            self.part_max_length_rs = ps.range(2, 9).unwrap_or(0) as i16;
            let inner = ps.range(15, 30).unwrap_or(15);
            self.tunnel_routepoints = ps.range(10, inner).unwrap_or(0) as u16;
            self.min_tunnel_diameter = 2;
            self.max_tunnel_diameter = ps.range(2, 6).unwrap_or(0) as i16;
        }

        self.large_cave_is_flat = ps.range(0, 1).unwrap_or(0) == 0;

        self.main_direction = crate::irr_math::V3f::new(0.0, 0.0, 0.0);

        // Allowed route area size in nodes
        self.ar = V3s16::new(nmax.x - nmin.x + 1, nmax.y - nmin.y + 1, nmax.z - nmin.z + 1);
        // Area starting point in nodes
        self.of = nmin;

        // Allow caves to extend up to 16 nodes beyond the mapchunk edge, to allow
        // connecting with caves of neighbor mapchunks.
        // 'insure' is needed to avoid many 'out of voxelmanip' cave nodes.
        let insure = 2i16;
        let more = mymax(MAP_BLOCKSIZE as i32 - self.max_tunnel_diameter as i32 / 2 - insure as i32, 1) as i16;
        self.ar = V3s16::new(self.ar.x + more * 2, self.ar.y + more * 2, self.ar.z + more * 2);
        self.of = V3s16::new(self.of.x - more, self.of.y - more, self.of.z - more);

        self.route_y_min = 0;
        // Allow half a diameter + 7 over stone surface
        self.route_y_max = -(self.of.y as i32) + max_stone_height as i32
            + self.max_tunnel_diameter as i32 / 2
            + 7;

        // Limit maximum to area
        self.route_y_max = rangelim_i32(self.route_y_max, 0, self.ar.y as i32 - 1);

        if self.large_cave {
            let mut minpos = 0i32;
            if nmin.y < self.water_level && nmax.y > self.water_level {
                minpos = self.water_level as i32 - self.max_tunnel_diameter as i32 / 3
                    - self.of.y as i32;
                self.route_y_max = self.water_level as i32
                    + self.max_tunnel_diameter as i32 / 3
                    - self.of.y as i32;
            }
            self.route_y_min = ps.range(minpos, minpos + self.max_tunnel_diameter as i32).unwrap_or(0);
            self.route_y_min = rangelim_i32(self.route_y_min, 0, self.route_y_max);
        }

        let route_start_y_min = self.route_y_min;
        let route_start_y_max = self.route_y_max;

        self.route_start_y_min = rangelim_i32(route_start_y_min, 0, self.ar.y as i32 - 1);
        self.route_start_y_max = rangelim_i32(route_start_y_max, self.route_start_y_min, self.ar.y as i32 - 1);

        // Randomize starting position
        self.orp.z = (ps.next() % self.ar.z as u32) as f32 + 0.5;
        self.orp.y = ps.range(self.route_start_y_min, self.route_start_y_max).unwrap_or(0) as f32 + 0.5;
        self.orp.x = (ps.next() % self.ar.x as u32) as f32 + 0.5;

        // Add generation notify begin event
        if let Some(gennotify) = self.gennotify.as_deref_mut() {
            let abs_pos = V3s16::new(
                self.of.x + self.orp.x as i16,
                self.of.y + self.orp.y as i16,
                self.of.z + self.orp.z as i16,
            );
            let notifytype = if self.large_cave {
                super::GenNotifyType::LargeCaveBegin
            } else {
                super::GenNotifyType::CaveBegin
            };
            gennotify.add_event(notifytype, abs_pos);
        }

        // Generate some tunnel starting from orp
        for j in 0..self.tunnel_routepoints {
            self.make_tunnel(j % dswitchint as u16 == 0);
        }

        // Add generation notify end event
        if let Some(gennotify) = self.gennotify.as_deref_mut() {
            let abs_pos = V3s16::new(
                self.of.x + self.orp.x as i16,
                self.of.y + self.orp.y as i16,
                self.of.z + self.orp.z as i16,
            );
            let notifytype = if self.large_cave {
                super::GenNotifyType::LargeCaveEnd
            } else {
                super::GenNotifyType::CaveEnd
            };
            gennotify.add_event(notifytype, abs_pos);
        }
    }

    fn ps_range(&mut self, min: i32, max: i32) -> i32 {
        self.ps.as_mut().unwrap_or_else(|| panic!("unexpected None in mapgen state")).range(min, max).unwrap_or(0)
    }

    fn ps_next(&mut self) -> u32 {
        self.ps.as_mut().unwrap_or_else(|| panic!("unexpected None in mapgen state")).next()
    }

    /// Upstream CavesRandomWalk::makeTunnel.
    fn make_tunnel(&mut self, dirswitch: bool) {
        if dirswitch && !self.large_cave {
            self.main_direction.z = ((self.ps_next() % 20) as f32 - 10.0) / 10.0;
            self.main_direction.y = ((self.ps_next() % 20) as f32 - 10.0) / 30.0;
            self.main_direction.x = ((self.ps_next() % 20) as f32 - 10.0) / 10.0;

            let f = self.ps_range(0, 10) as f32 / 10.0;
            self.main_direction.x *= f;
            self.main_direction.y *= f;
            self.main_direction.z *= f;
        }

        // Randomize size
        let min_d = self.min_tunnel_diameter;
        let max_d = self.max_tunnel_diameter;
        self.rs = self.ps_range(min_d as i32, max_d as i32) as i16;
        let rs_part_max_length_rs = self.rs as i32 * self.part_max_length_rs as i32;

        let maxlen = if self.large_cave {
            V3s16::new(
                rs_part_max_length_rs as i16,
                (rs_part_max_length_rs / 2) as i16,
                rs_part_max_length_rs as i16,
            )
        } else {
            V3s16::new(
                rs_part_max_length_rs as i16,
                self.ps_range(1, rs_part_max_length_rs) as i16,
                rs_part_max_length_rs as i16,
            )
        };

        // Jump downward sometimes
        let vec = if !self.large_cave && self.ps_range(0, 12) == 0 {
            V3s16::new(
                ((self.ps_next() % maxlen.x as u32) as f32 - maxlen.x as f32 / 2.0) as i16,
                ((self.ps_next() % (maxlen.y as u32 * 2)) as f32 - maxlen.y as f32) as i16,
                ((self.ps_next() % maxlen.z as u32) as f32 - maxlen.z as f32 / 2.0) as i16,
            )
        } else {
            V3s16::new(
                ((self.ps_next() % maxlen.x as u32) as f32 - maxlen.x as f32 / 2.0) as i16,
                ((self.ps_next() % maxlen.y as u32) as f32 - maxlen.y as f32 / 2.0) as i16,
                ((self.ps_next() % maxlen.z as u32) as f32 - maxlen.z as f32 / 2.0) as i16,
            )
        };

        // Do not make caves that are above ground.
        // It is only necessary to check the startpoint and endpoint.
        let p1 = V3s16::new(
            self.orp.x as i16,
            self.orp.y as i16,
            self.orp.z as i16,
        );
        let p1 = V3s16::new(p1.x + self.of.x + self.rs / 2, p1.y + self.of.y + self.rs / 2, p1.z + self.of.z + self.rs / 2);
        let p2 = V3s16::new(vec.x + p1.x, vec.y + p1.y, vec.z + p1.z);
        if self.is_pos_above_surface(p1) || self.is_pos_above_surface(p2) {
            return;
        }

        let mut vecf = crate::irr_math::V3f::new(vec.x as f32, vec.y as f32, vec.z as f32);
        vecf.x += self.main_direction.x;
        vecf.y += self.main_direction.y;
        vecf.z += self.main_direction.z;

        let mut rp = crate::irr_math::V3f::new(
            self.orp.x + vecf.x,
            self.orp.y + vecf.y,
            self.orp.z + vecf.z,
        );
        if rp.x < 0.0 {
            rp.x = 0.0;
        } else if rp.x >= self.ar.x as f32 {
            rp.x = self.ar.x as f32 - 1.0;
        }

        if rp.y < self.route_y_min as f32 {
            rp.y = self.route_y_min as f32;
        } else if rp.y >= self.route_y_max as f32 {
            rp.y = self.route_y_max as f32 - 1.0;
        }

        if rp.z < 0.0 {
            rp.z = 0.0;
        } else if rp.z >= self.ar.z as f32 {
            rp.z = self.ar.z as f32 - 1.0;
        }

        let vecf = crate::irr_math::V3f::new(rp.x - self.orp.x, rp.y - self.orp.y, rp.z - self.orp.z);

        let mut veclen = (vecf.x * vecf.x + vecf.y * vecf.y + vecf.z * vecf.z).sqrt();
        if veclen < 0.05 {
            veclen = 1.0;
        }

        // Every second section is rough
        let randomize_xz = self.ps_range(1, 2) == 1;

        // Carve routes
        let step = 1.0 / veclen;
        let mut f = 0.0f32;
        while f < 1.0 {
            self.carve_route(vecf, f, randomize_xz);
            f += step;
        }

        self.orp = rp;
    }

    /// Upstream CavesRandomWalk::carveRoute.
    fn carve_route(&mut self, vec: crate::irr_math::V3f, f: f32, randomize_xz: bool) {
        let airnode = MapNode::from_content(CONTENT_AIR);
        let waternode = MapNode::from_content(self.c_water_source);
        let lavanode = MapNode::from_content(self.c_lava_source);

        let mut startp = V3s16::new(self.orp.x as i16, self.orp.y as i16, self.orp.z as i16);
        startp = V3s16::new(startp.x + self.of.x, startp.y + self.of.y, startp.z + self.of.z);

        let mut fp = crate::irr_math::V3f::new(
            self.orp.x + vec.x * f,
            self.orp.y + vec.y * f,
            self.orp.z + vec.z * f,
        );
        fp.x += 0.1 * self.ps_range(-10, 10) as f32;
        fp.z += 0.1 * self.ps_range(-10, 10) as f32;
        let cp = V3s16::new(myfloor(fp.x) as i16, myfloor(fp.y) as i16, myfloor(fp.z) as i16);

        // Choose cave liquid
        let mut liquidnode = crate::mapnode::CONTENT_IGNORE;

        if self.flooded {
            if self.use_biome_liquid {
                liquidnode = self.c_biome_liquid;
            } else {
                // If cave liquid not defined by biome, fallback to old hardcoded behavior.
                // TODO 'np_caveliquids' is deprecated and should eventually be removed.
                // Cave liquids are now defined and located using biome definitions.
                let nval = noise_fractal_3d(
                    &self.np_caveliquids,
                    startp.x as f32,
                    startp.y as f32,
                    startp.z as f32,
                    self.seed,
                );
                liquidnode = if nval < 0.40 && (self.node_max.y as i32) < self.water_level as i32 - 256 {
                    lavanode.get_content()
                } else {
                    waternode.get_content()
                };
            }
        }

        let rs = self.rs;
        let mut d0 = -(rs / 2) as i32;
        let mut d1 = d0 + rs as i32;
        if randomize_xz {
            d0 += self.ps_range(-1, 1);
            d1 += self.ps_range(-1, 1);
        }

        let flat_cave_floor = !self.large_cave && self.ps_range(0, 2) == 2;

        let vm = self.vm.as_mut().unwrap_or_else(|| panic!("unexpected None in mapgen state"));
        let _em = vm.m_area.get_extent();
        let ps = self.ps.as_mut().unwrap_or_else(|| panic!("unexpected None in mapgen state"));

        for z0 in d0..=d1 {
            let si = (rs / 2) as i32 - mymax(0, z0.abs() - (rs / 7) as i32 - 1);
            let r1 = ps.range(0, 1).unwrap_or(0);
            let r2 = ps.range(0, 1).unwrap_or(0);
            let x_start = -si - r1;
            let x_end = si - 1 + r2;
            for x0 in x_start..=x_end {
                let maxabsxz = mymax(x0.abs(), z0.abs());

                let si2 = (rs / 2) as i32 - mymax(0, maxabsxz - (rs / 7) as i32 - 1);

                for y0 in -si2..=si2 {
                    // Make better floors in small caves
                    if flat_cave_floor && y0 <= -(rs / 2) as i32 && rs <= 7 {
                        continue;
                    }

                    if self.large_cave_is_flat {
                        // Make large caves not so tall
                        if rs > 7 && y0.abs() >= (rs / 3) as i32 {
                            continue;
                        }
                    }

                    let p = V3s16::new(cp.x + x0 as i16, cp.y + y0 as i16, cp.z + z0 as i16);
                    let p = V3s16::new(p.x + self.of.x, p.y + self.of.y, p.z + self.of.z);

                    if !vm.m_area.contains(p) {
                        continue;
                    }

                    let i = vm.m_area.index_p(p) as usize;
                    let c = vm.m_data[i].get_content();
                    if !self.ndef.get(c).is_ground_content {
                        continue;
                    }

                    if self.large_cave {
                        let full_ymin = self.node_min.y as i32 - MAP_BLOCKSIZE as i32;
                        let full_ymax = self.node_max.y as i32 + MAP_BLOCKSIZE as i32;

                        if self.flooded && full_ymin < self.water_level as i32 && full_ymax > self.water_level as i32 {
                            vm.m_data[i] = if p.y as i32 <= self.water_level as i32 { waternode } else { airnode };
                        } else if self.flooded && full_ymax < self.water_level as i32 {
                            vm.m_data[i] = if p.y < startp.y - 4 {
                                MapNode::from_content(liquidnode)
                            } else {
                                airnode
                            };
                        } else {
                            vm.m_data[i] = airnode;
                        }
                    } else {
                        vm.m_data[i] = airnode;
                        vm.m_flags[i] |= VMANIP_FLAG_CAVE;
                    }
                }
            }
        }
    }

    /// Upstream CavesRandomWalk::isPosAboveSurface.
    fn is_pos_above_surface(&self, p: V3s16) -> bool {
        if let Some(heightmap) = &self.heightmap {
            if p.z >= self.node_min.z
                && p.z <= self.node_max.z
                && p.x >= self.node_min.x
                && p.x <= self.node_max.x
            {
                let index = ((p.z - self.node_min.z) as i32 * self.ystride + (p.x - self.node_min.x) as i32) as usize;
                if heightmap[index] < p.y {
                    return true;
                }
            } else if p.y > self.water_level {
                return true;
            }
        } else if p.y > self.water_level {
            return true;
        }

        false
    }
}
