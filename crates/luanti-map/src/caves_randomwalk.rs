// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2015-2020 paramat
// Copyright (C) 2010-2016 kwolekr, Ryan Kwolek <kwolekr@minetest.net>
//
// Port of src/mapgen/cavegen.{h,cpp}.
// CavesNoiseIntersection and CavernsNoise are omitted (they depend on the
// BiomeGen/BiomeManager infrastructure, which is not ported in this wave).

use luanti_util::noise::{noise_fractal_3d, NoiseParams, PseudoRandom, PrngException};
use luanti_util::numeric::{rangelim, MAP_BLOCKSIZE};
use luanti_util::vector::V3f;

use crate::irr_math::V3s16;

#[inline]
fn mymax<T: PartialOrd>(a: T, b: T) -> T {
    if a > b {
        a
    } else {
        b
    }
}

use crate::mapgen_base::{GenerateNotifier, GenNotifyType};
use crate::mapnode::{MapNode, CONTENT_AIR, CONTENT_IGNORE};
use crate::nodedef::NodeDefManager;
use crate::voxel::{VoxelManipulator, VOXELFLAG_CHECKED1};

/// `VMANIP_FLAG_CAVE`
pub const VMANIP_FLAG_CAVE: u8 = VOXELFLAG_CHECKED1;

// TODO Remove this. Cave liquids are now defined and located using biome
// definitions (deprecated upstream too; kept for bit-exact liquid choice).
pub fn nparams_caveliquids() -> NoiseParams {
    NoiseParams::new(0.0, 1.0, V3f::new(150.0, 150.0, 150.0), 776, 3, 0.6, 2.0, 0)
}

/*
    CavesRandomWalk is an implementation of a cave-digging algorithm that
    operates on the principle of a "random walk" to approximate the stochastic
    activity of cavern development.

    In summary, this algorithm works by carving a randomly sized tunnel in a
    random direction a random amount of times, randomly varying in width.
    All randomness here is uniformly distributed; alternative distributions have
    not yet been implemented.
*/
type ContentT = crate::mapnode::ContentT;

pub struct CavesRandomWalk<'a> {
    pub ndef: &'a NodeDefManager,
    pub gennotify: Option<&'a mut GenerateNotifier>,
    pub seed: i32,
    pub water_level: i32,
    pub large_cave_flooded: f32,
    pub np_caveliquids: NoiseParams,
    pub bmgn: Option<&'a (dyn Fn(V3s16) -> Vec<ContentT> + 'a)>,

    pub ystride: u16,
    pub min_tunnel_diameter: i16,
    pub max_tunnel_diameter: i16,
    pub tunnel_routepoints: u16,
    pub part_max_length_rs: i32,
    pub large_cave: bool,
    pub large_cave_is_flat: bool,
    pub flooded: bool,
    pub use_biome_liquid: bool,
    pub node_min: V3s16,
    pub node_max: V3s16,
    pub orp: V3f,
    pub of: V3s16,
    pub ar: V3s16,
    pub rs: i16,
    pub main_direction: V3f,
    pub route_y_min: i16,
    pub route_y_max: i16,
    pub c_water_source: ContentT,
    pub c_lava_source: ContentT,
    pub c_biome_liquid: ContentT,
    pub heightmap: Option<&'a [i16]>,
}

impl<'a> CavesRandomWalk<'a> {
    /// `ndef` is a mandatory parameter.
    /// If gennotify is None, generation events are not logged.
    ///
    /// Upstream takes an optional `BiomeGen *` for biome-defined cave liquids.
    /// The biome system is not part of this wave, so `biome_cave_liquid` is a
    /// closure returning the biome's candidate cave liquids at the mapchunk
    /// midpoint (empty = classic behavior).
    pub fn new(
        ndef: &'a NodeDefManager,
        gennotify: Option<&'a mut GenerateNotifier>,
        seed: i32,
        water_level: i32,
        water_source: ContentT,
        lava_source: ContentT,
        large_cave_flooded: f32,
        biome_cave_liquid: Option<&'a dyn Fn(V3s16) -> Vec<ContentT>>,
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
            large_cave_flooded,
            np_caveliquids: nparams_caveliquids(),
            bmgn: biome_cave_liquid,
            ystride: 0,
            min_tunnel_diameter: 0,
            max_tunnel_diameter: 0,
            tunnel_routepoints: 0,
            part_max_length_rs: 0,
            large_cave: false,
            large_cave_is_flat: false,
            flooded: false,
            use_biome_liquid: false,
            node_min: V3s16::new(0, 0, 0),
            node_max: V3s16::new(0, 0, 0),
            heightmap: None,
            orp: V3f::new(0.0, 0.0, 0.0),
            of: V3s16::new(0, 0, 0),
            ar: V3s16::new(0, 0, 0),
            rs: 0,
            main_direction: V3f::new(0.0, 0.0, 0.0),
            route_y_min: 0,
            route_y_max: 0,
            c_water_source,
            c_lava_source,
            c_biome_liquid: CONTENT_IGNORE,
        }
    }

    /// vm and ps are mandatory parameters.
    /// If heightmap is None, the surface level at all points is assumed to be
    /// water_level.
    pub fn make_cave(
        &mut self,
        vm: &mut VoxelManipulator,
        nmin: V3s16,
        nmax: V3s16,
        ps: &mut PseudoRandom,
        is_large_cave: bool,
        max_stone_height: i32,
        heightmap: Option<&'a [i16]>,
    ) {
        self.node_min = nmin;
        self.node_max = nmax;
        self.large_cave = is_large_cave;
        self.heightmap = heightmap;
        self.ystride = (nmax.x - nmin.x + 1) as u16;

        self.flooded = ps.range(1, 1000).unwrap_or_else(|_: PrngException| 1) as f32
            <= self.large_cave_flooded * 1000.0;

        // If flooded:
        // Get biome at mapchunk midpoint. If cave liquid defined for biome, use it.
        // If defined liquid is "air", disable 'flooded' to avoid placing "air".
        self.use_biome_liquid = false;
        if self.flooded {
            if let Some(bmgn) = self.bmgn {
                let midp = V3s16::new(
                    nmin.x + (nmax.x - nmin.x) / 2,
                    nmin.y + (nmax.y - nmin.y) / 2,
                    nmin.z + (nmax.z - nmin.z) / 2,
                );
                let liquids = bmgn(midp);
                if !liquids.is_empty() && liquids[0] != CONTENT_IGNORE {
                    self.use_biome_liquid = true;
                    let idx = ps.range(0, liquids.len() as i32 - 1).unwrap_or(0) as usize;
                    self.c_biome_liquid = liquids[idx];
                    if self.c_biome_liquid == CONTENT_AIR {
                        self.flooded = false;
                    }
                }
            }
        }

        // Set initial parameters from randomness
        let dswitchint = ps.range(1, 14).unwrap_or(1);

        if self.large_cave {
            self.part_max_length_rs = ps.range(2, 4).unwrap_or(2);
            let rp = ps.range(15, 30).unwrap_or(30);
            self.tunnel_routepoints = ps.range(5, rp).unwrap_or(30) as u16;
            self.min_tunnel_diameter = 5;
            let mt = ps.range(8, 24).unwrap_or(24);
            self.max_tunnel_diameter = ps.range(7, mt).unwrap_or(24) as i16;
        } else {
            self.part_max_length_rs = ps.range(2, 9).unwrap_or(9);
            let rp = ps.range(15, 30).unwrap_or(30);
            self.tunnel_routepoints = ps.range(10, rp).unwrap_or(30) as u16;
            self.min_tunnel_diameter = 2;
            self.max_tunnel_diameter = ps.range(2, 6).unwrap_or(6) as i16;
        }

        self.large_cave_is_flat = ps.range(0, 1).unwrap_or(1) == 0;

        self.main_direction = V3f::new(0.0, 0.0, 0.0);

        // Allowed route area size in nodes
        self.ar = V3s16::new(
            nmax.x - nmin.x + 1,
            nmax.y - nmin.y + 1,
            nmax.z - nmin.z + 1,
        );
        // Area starting point in nodes
        self.of = nmin;

        // Allow caves to extend up to 16 nodes beyond the mapchunk edge, to allow
        // connecting with caves of neighbor mapchunks.
        // 'insure' is needed to avoid many 'out of voxelmanip' cave nodes.
        let insure: i16 = 2;
        let more = (MAP_BLOCKSIZE as i16 - self.max_tunnel_diameter / 2 - insure).max(1);
        self.ar = V3s16::new(
            self.ar.x + more * 2,
            self.ar.y + more * 2,
            self.ar.z + more * 2,
        );
        self.of = V3s16::new(self.of.x - more, self.of.y - more, self.of.z - more);

        self.route_y_min = 0;
        // Allow half a diameter + 7 over stone surface
        self.route_y_max =
            -self.of.y + max_stone_height as i16 + self.max_tunnel_diameter / 2 + 7;

        // Limit maximum to area
        self.route_y_max = rangelim(self.route_y_max, 0, self.ar.y - 1);

        if self.large_cave {
            let mut minpos: i16 = 0;
            if nmin.y < self.water_level as i16 && nmax.y > self.water_level as i16 {
                minpos = self.water_level as i16 - self.max_tunnel_diameter / 3 - self.of.y;
                self.route_y_max =
                    self.water_level as i16 + self.max_tunnel_diameter / 3 - self.of.y;
            }
            self.route_y_min = ps
                .range(i32::from(minpos), i32::from(minpos) + i32::from(self.max_tunnel_diameter))
                .unwrap_or(0) as i16;
            self.route_y_min = rangelim(self.route_y_min, 0, self.route_y_max);
        }

        let mut route_start_y_min = self.route_y_min;
        let mut route_start_y_max = self.route_y_max;

        route_start_y_min = rangelim(route_start_y_min, 0, self.ar.y - 1);
        route_start_y_max =
            rangelim(route_start_y_max, route_start_y_min, self.ar.y - 1);

        // Randomize starting position
        self.orp.z = ((ps.next() % self.ar.z as u32) as i16) as f32 + 0.5;
        self.orp.y = (ps
            .range(i32::from(route_start_y_min), i32::from(route_start_y_max))
            .unwrap_or(0)) as f32
            + 0.5;
        self.orp.x = ((ps.next() % self.ar.x as u32) as i16) as f32 + 0.5;

        // Add generation notify begin event
        if let Some(gennotify) = &mut self.gennotify {
            let abs_pos = V3s16::new(
                self.of.x + self.orp.x as i16,
                self.of.y + self.orp.y as i16,
                self.of.z + self.orp.z as i16,
            );
            let notifytype = if self.large_cave {
                GenNotifyType::LargeCaveBegin
            } else {
                GenNotifyType::CaveBegin
            };
            gennotify.add_event(notifytype, abs_pos);
        }

        // Generate some tunnel starting from orp
        for j in 0..self.tunnel_routepoints {
            self.make_tunnel(vm, ps, j % dswitchint as u16 == 0);
        }

        // Add generation notify end event
        if let Some(gennotify) = &mut self.gennotify {
            let abs_pos = V3s16::new(
                self.of.x + self.orp.x as i16,
                self.of.y + self.orp.y as i16,
                self.of.z + self.orp.z as i16,
            );
            let notifytype = if self.large_cave {
                GenNotifyType::LargeCaveEnd
            } else {
                GenNotifyType::CaveEnd
            };
            gennotify.add_event(notifytype, abs_pos);
        }
    }

    fn make_tunnel(&mut self, vm: &mut VoxelManipulator, ps: &mut PseudoRandom, dirswitch: bool) {
        if dirswitch && !self.large_cave {
            self.main_direction.z = ((ps.next() % 20) as f32 - 10.0) / 10.0;
            self.main_direction.y = ((ps.next() % 20) as f32 - 10.0) / 30.0;
            self.main_direction.x = ((ps.next() % 20) as f32 - 10.0) / 10.0;

            let scale = ps.range(0, 10).unwrap_or(0) as f32 / 10.0;
            self.main_direction = V3f::new(
                self.main_direction.x * scale,
                self.main_direction.y * scale,
                self.main_direction.z * scale,
            );
        }

        // Randomize size
        let min_d = self.min_tunnel_diameter;
        let max_d = self.max_tunnel_diameter;
        self.rs = ps.range(i32::from(min_d), i32::from(max_d)).unwrap_or(0) as i16;
        let rs_part_max_length_rs = self.rs * self.part_max_length_rs as i16;

        let maxlen: V3s16;
        if self.large_cave {
            maxlen = V3s16::new(
                rs_part_max_length_rs,
                rs_part_max_length_rs / 2,
                rs_part_max_length_rs,
            );
        } else {
            maxlen = V3s16::new(
                rs_part_max_length_rs,
                ps.range(1, i32::from(rs_part_max_length_rs)).unwrap_or(1) as i16,
                rs_part_max_length_rs,
            );
        }

        let mut vec = V3f::new(0.0, 0.0, 0.0);
        // Jump downward sometimes
        if !self.large_cave && ps.range(0, 12).unwrap_or(1) == 0 {
            vec.z = ((ps.next() % maxlen.z.max(1) as u32) as i32) as f32 - f32::from(maxlen.z) / 2.0;
            vec.y = ((ps.next() % (maxlen.y * 2).max(1) as u32) as i32) as f32 - f32::from(maxlen.y);
            vec.x = ((ps.next() % maxlen.x.max(1) as u32) as i32) as f32 - f32::from(maxlen.x) / 2.0;
        } else {
            vec.z = ((ps.next() % maxlen.z.max(1) as u32) as i32) as f32 - f32::from(maxlen.z) / 2.0;
            vec.y = ((ps.next() % maxlen.y.max(1) as u32) as i32) as f32 - f32::from(maxlen.y) / 2.0;
            vec.x = ((ps.next() % maxlen.x.max(1) as u32) as i32) as f32 - f32::from(maxlen.x) / 2.0;
        }

        // Do not make caves that are above ground.
        // It is only necessary to check the startpoint and endpoint.
        let p1 = V3s16::new(
            self.orp.x as i16,
            self.orp.y as i16,
            self.orp.z as i16,
        );
        let p1 = V3s16::new(p1.x + self.of.x, p1.y + self.of.y, p1.z + self.of.z);
        let p1 = V3s16::new(p1.x + self.rs / 2, p1.y + self.rs / 2, p1.z + self.rs / 2);
        let p2 = V3s16::new(
            p1.x + vec.x as i16,
            p1.y + vec.y as i16,
            p1.z + vec.z as i16,
        );
        if self.is_pos_above_surface(p1) || self.is_pos_above_surface(p2) {
            return;
        }

        vec = V3f::new(vec.x + self.main_direction.x, vec.y + self.main_direction.y, vec.z + self.main_direction.z);

        let mut rp = V3f::new(
            self.orp.x + vec.x,
            self.orp.y + vec.y,
            self.orp.z + vec.z,
        );
        if rp.x < 0.0 {
            rp.x = 0.0;
        } else if rp.x >= f32::from(self.ar.x) {
            rp.x = f32::from(self.ar.x) - 1.0;
        }

        if rp.y < f32::from(self.route_y_min) {
            rp.y = f32::from(self.route_y_min);
        } else if rp.y >= f32::from(self.route_y_max) {
            rp.y = f32::from(self.route_y_max) - 1.0;
        }

        if rp.z < 0.0 {
            rp.z = 0.0;
        } else if rp.z >= f32::from(self.ar.z) {
            rp.z = f32::from(self.ar.z) - 1.0;
        }

        vec = V3f::new(rp.x - self.orp.x, rp.y - self.orp.y, rp.z - self.orp.z);

        let mut veclen = vec.get_length();
        if veclen < 0.05 {
            veclen = 1.0;
        }

        // Every second section is rough
        let randomize_xz = ps.range(1, 2).unwrap_or(1) == 1;

        // Carve routes
        let mut f = 0.0f32;
        while f < 1.0 {
            self.carve_route(vm, ps, vec, f, randomize_xz);
            f += 1.0 / veclen;
        }

        self.orp = rp;
    }

    fn carve_route(
        &mut self,
        vm: &mut VoxelManipulator,
        ps: &mut PseudoRandom,
        vec: V3f,
        f: f32,
        randomize_xz: bool,
    ) {
        let airnode = MapNode::from_content(CONTENT_AIR);
        let waternode = MapNode::from_content(self.c_water_source);
        let lavanode = MapNode::from_content(self.c_lava_source);

        let mut startp = V3s16::new(
            self.orp.x as i16,
            self.orp.y as i16,
            self.orp.z as i16,
        );
        startp = V3s16::new(startp.x + self.of.x, startp.y + self.of.y, startp.z + self.of.z);

        let mut fp = V3f::new(
            self.orp.x + vec.x * f,
            self.orp.y + vec.y * f,
            self.orp.z + vec.z * f,
        );
        fp.x += 0.1 * ps.range(-10, 10).unwrap_or(0) as f32;
        fp.z += 0.1 * ps.range(-10, 10).unwrap_or(0) as f32;
        let cp = V3s16::new(fp.x as i16, fp.y as i16, fp.z as i16);

        // Choose cave liquid
        let mut liquidnode = CONTENT_IGNORE;

        if self.flooded {
            if self.use_biome_liquid {
                liquidnode = self.c_biome_liquid;
            } else {
                // If cave liquid not defined by biome, fallback to old hardcoded
                // behavior. 'np_caveliquids' is deprecated upstream and should
                // eventually be removed.
                let nval = noise_fractal_3d(
                    &self.np_caveliquids,
                    startp.x as f32,
                    startp.y as f32,
                    startp.z as f32,
                    self.seed,
                );
                liquidnode = if nval < 0.40 && (i32::from(self.node_max.y)) < self.water_level - 256
                {
                    lavanode.get_content()
                } else {
                    waternode.get_content()
                };
            }
        }

        let mut d0 = -self.rs / 2;
        let mut d1 = d0 + self.rs;
        if randomize_xz {
            d0 += ps.range(-1, 1).unwrap_or(0) as i16;
            d1 += ps.range(-1, 1).unwrap_or(0) as i16;
        }

        let flat_cave_floor = !self.large_cave && ps.range(0, 2).unwrap_or(0) == 2;

        for z0 in d0..=d1 {
            let si = self.rs / 2 - mymax(0, z0.abs() - self.rs / 7 - 1);
            let x_start = -si - ps.range(0, 1).unwrap_or(0) as i16;
            let x_end = si - 1 + ps.range(0, 1).unwrap_or(0) as i16;
            for x0 in x_start..=x_end {
                let maxabsxz = mymax(x0.abs(), z0.abs());

                let si2 = self.rs / 2 - mymax(0, maxabsxz - self.rs / 7 - 1);

                for y0 in -si2..=si2 {
                    // Make better floors in small caves
                    if flat_cave_floor && y0 <= -self.rs / 2 && self.rs <= 7 {
                        continue;
                    }

                    if self.large_cave_is_flat {
                        // Make large caves not so tall
                        if self.rs > 7 && y0.abs() >= self.rs / 3 {
                            continue;
                        }
                    }

                    let mut p = V3s16::new(cp.x + x0, cp.y + y0, cp.z + z0);
                    p = V3s16::new(p.x + self.of.x, p.y + self.of.y, p.z + self.of.z);

                    if !self.vm_area_contains(vm, p) {
                        continue;
                    }

                    let i = vm.m_area.index_p(p) as usize;
                    let c = vm.m_data[i].get_content();
                    if !self.ndef.get(c).is_ground_content {
                        continue;
                    }

                    if self.large_cave {
                        let full_ymin = i32::from(self.node_min.y - MAP_BLOCKSIZE as i16);
                        let full_ymax = i32::from(self.node_max.y + MAP_BLOCKSIZE as i16);

                        if self.flooded && full_ymin < self.water_level && full_ymax > self.water_level
                        {
                            vm.m_data[i] = if p.y <= self.water_level as i16 {
                                waternode
                            } else {
                                airnode
                            };
                        } else if self.flooded && full_ymax < self.water_level {
                            vm.m_data[i] = if i32::from(p.y) < i32::from(startp.y) - 4 {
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

    fn vm_area_contains(&self, vm: &VoxelManipulator, p: V3s16) -> bool {
        vm.m_area.contains(p)
    }

    #[inline]
    fn is_pos_above_surface(&self, p: V3s16) -> bool {
        if p.z >= self.node_min.z
            && p.z <= self.node_max.z
            && p.x >= self.node_min.x
            && p.x <= self.node_max.x
        {
            if let Some(hm) = self.heightmap.as_deref() {
                let index = (p.z - self.node_min.z) * self.ystride as i16 + (p.x - self.node_min.x);
                if hm[index as usize] < p.y {
                    return true;
                }
                return false;
            }
        }
        // No heightmap: fall back to the water level check (also used for
        // points outside the mapchunk, exactly as upstream).
        if p.y > self.water_level as i16 {
            return true;
        }
        false
    }
}

/*
    CavesV6 is the original version of caves used with Mapgen V6.

    Though it uses the same fundamental algorithm as CavesRandomWalk, it is made
    separate to preserve the exact sequence of PseudoRandom calls - any change
    to this ordering results in the output being radically different.
    Because caves in Mapgen V6 are responsible for a large portion of the basic
    terrain shape, modifying this will break our contract of reverse
    compatibility for a 'stable' mapgen such as V6.

    *** DO NOT TOUCH THIS CLASS UNLESS YOU KNOW WHAT YOU ARE DOING ***
*/
pub struct CavesV6<'a> {
    pub ndef: &'a NodeDefManager,
    pub gennotify: Option<&'a mut GenerateNotifier>,
    // configurable parameters
    pub c_water_source: ContentT,
    pub c_lava_source: ContentT,
    pub water_level: i32,

    // intermediate state variables
    pub ystride: u16,
    pub min_tunnel_diameter: i16,
    pub max_tunnel_diameter: i16,
    pub tunnel_routepoints: u16,
    pub part_max_length_rs: i32,
    pub large_cave: bool,
    pub large_cave_is_flat: bool,
    pub node_min: V3s16,
    pub node_max: V3s16,
    pub orp: V3f,
    pub of: V3s16,
    pub ar: V3s16,
    pub rs: i16,
    pub main_direction: V3f,
    pub route_y_min: i16,
    pub route_y_max: i16,
    pub heightmap: Option<&'a [i16]>,
}

impl<'a> CavesV6<'a> {
    /// `ndef` is a mandatory parameter.
    /// If gennotify is None, generation events are not logged.
    pub fn new(
        ndef: &'a NodeDefManager,
        gennotify: Option<&'a mut GenerateNotifier>,
        water_level: i32,
        water_source: ContentT,
        lava_source: ContentT,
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

        CavesV6 {
            ndef,
            gennotify,
            water_level,
            c_water_source,
            c_lava_source,
            ystride: 0,
            min_tunnel_diameter: 0,
            max_tunnel_diameter: 0,
            tunnel_routepoints: 0,
            part_max_length_rs: 0,
            large_cave: false,
            large_cave_is_flat: false,
            node_min: V3s16::new(0, 0, 0),
            node_max: V3s16::new(0, 0, 0),
            orp: V3f::new(0.0, 0.0, 0.0),
            of: V3s16::new(0, 0, 0),
            ar: V3s16::new(0, 0, 0),
            rs: 0,
            main_direction: V3f::new(0.0, 0.0, 0.0),
            route_y_min: 0,
            route_y_max: 0,
            heightmap: None,
        }
    }

    /// vm, ps, and ps2 are mandatory parameters.
    /// If heightmap is None, the surface level at all points is assumed to be
    /// water_level.
    pub fn make_cave(
        &mut self,
        vm: &mut VoxelManipulator,
        nmin: V3s16,
        nmax: V3s16,
        ps: &mut PseudoRandom,
        ps2: &mut PseudoRandom,
        is_large_cave: bool,
        max_stone_height: i32,
        heightmap: Option<&'a [i16]>,
    ) {
        self.node_min = nmin;
        self.node_max = nmax;
        self.heightmap = heightmap;
        self.large_cave = is_large_cave;
        self.ystride = (nmax.x - nmin.x + 1) as u16;

        // Set initial parameters from randomness
        self.min_tunnel_diameter = 2;
        self.max_tunnel_diameter = ps.range(2, 6).unwrap_or(6) as i16;
        let dswitchint = ps.range(1, 14).unwrap_or(1);
        if self.large_cave {
            self.part_max_length_rs = ps.range(2, 4).unwrap_or(2);
            let rp = ps.range(15, 30).unwrap_or(30);
            self.tunnel_routepoints = ps.range(5, rp).unwrap_or(30) as u16;
            self.min_tunnel_diameter = 5;
            let mt = ps.range(8, 24).unwrap_or(24);
            self.max_tunnel_diameter = ps.range(7, mt).unwrap_or(24) as i16;
        } else {
            self.part_max_length_rs = ps.range(2, 9).unwrap_or(9);
            let rp = ps.range(15, 30).unwrap_or(30);
            self.tunnel_routepoints = ps.range(10, rp).unwrap_or(30) as u16;
        }
        self.large_cave_is_flat = ps.range(0, 1).unwrap_or(1) == 0;

        self.main_direction = V3f::new(0.0, 0.0, 0.0);

        // Allowed route area size in nodes
        self.ar = V3s16::new(
            nmax.x - nmin.x + 1,
            nmax.y - nmin.y + 1,
            nmax.z - nmin.z + 1,
        );
        // Area starting point in nodes
        self.of = nmin;

        // Allow a bit more
        // (this should be more than the maximum radius of the tunnel)
        let max_spread_amount = MAP_BLOCKSIZE as i16;
        let insure: i16 = 10;
        let more = (max_spread_amount - self.max_tunnel_diameter / 2 - insure).max(1);
        self.ar = V3s16::new(self.ar.x + more * 2, self.ar.y, self.ar.z + more * 2);
        self.of = V3s16::new(self.of.x - more, self.of.y, self.of.z - more);

        self.route_y_min = 0;
        // Allow half a diameter + 7 over stone surface
        self.route_y_max =
            -self.of.y + max_stone_height as i16 + self.max_tunnel_diameter / 2 + 7;

        // Limit maximum to area
        self.route_y_max = rangelim(self.route_y_max, 0, self.ar.y - 1);

        if self.large_cave {
            let mut minpos: i16 = 0;
            if nmin.y < self.water_level as i16 && nmax.y > self.water_level as i16 {
                minpos = self.water_level as i16 - self.max_tunnel_diameter / 3 - self.of.y;
                self.route_y_max =
                    self.water_level as i16 + self.max_tunnel_diameter / 3 - self.of.y;
            }
            self.route_y_min = ps
                .range(i32::from(minpos), i32::from(minpos) + i32::from(self.max_tunnel_diameter))
                .unwrap_or(0) as i16;
            self.route_y_min = rangelim(self.route_y_min, 0, self.route_y_max);
        }

        let mut route_start_y_min = self.route_y_min;
        let mut route_start_y_max = self.route_y_max;

        route_start_y_min = rangelim(route_start_y_min, 0, self.ar.y - 1);
        route_start_y_max = rangelim(route_start_y_max, route_start_y_min, self.ar.y - 1);

        // Randomize starting position
        self.orp.z = ((ps.next() % self.ar.z as u32) as i16) as f32 + 0.5;
        self.orp.y = (ps
            .range(i32::from(route_start_y_min), i32::from(route_start_y_max))
            .unwrap_or(0)) as f32
            + 0.5;
        self.orp.x = ((ps.next() % self.ar.x as u32) as i16) as f32 + 0.5;

        // Add generation notify begin event
        if let Some(gennotify) = &mut self.gennotify {
            let abs_pos = V3s16::new(
                self.of.x + self.orp.x as i16,
                self.of.y + self.orp.y as i16,
                self.of.z + self.orp.z as i16,
            );
            let notifytype = if self.large_cave {
                GenNotifyType::LargeCaveBegin
            } else {
                GenNotifyType::CaveBegin
            };
            gennotify.add_event(notifytype, abs_pos);
        }

        // Generate some tunnel starting from orp
        for j in 0..self.tunnel_routepoints {
            self.make_tunnel(vm, ps, ps2, j % dswitchint as u16 == 0);
        }

        // Add generation notify end event
        if let Some(gennotify) = &mut self.gennotify {
            let abs_pos = V3s16::new(
                self.of.x + self.orp.x as i16,
                self.of.y + self.orp.y as i16,
                self.of.z + self.orp.z as i16,
            );
            let notifytype = if self.large_cave {
                GenNotifyType::LargeCaveEnd
            } else {
                GenNotifyType::CaveEnd
            };
            gennotify.add_event(notifytype, abs_pos);
        }
    }

    fn make_tunnel(
        &mut self,
        vm: &mut VoxelManipulator,
        ps: &mut PseudoRandom,
        ps2: &mut PseudoRandom,
        dirswitch: bool,
    ) {
        if dirswitch && !self.large_cave {
            self.main_direction.z = ((ps.next() % 20) as f32 - 10.0) / 10.0;
            self.main_direction.y = ((ps.next() % 20) as f32 - 10.0) / 30.0;
            self.main_direction.x = ((ps.next() % 20) as f32 - 10.0) / 10.0;

            let scale = ps.range(0, 10).unwrap_or(0) as f32 / 10.0;
            self.main_direction = V3f::new(
                self.main_direction.x * scale,
                self.main_direction.y * scale,
                self.main_direction.z * scale,
            );
        }

        // Randomize size
        let min_d = self.min_tunnel_diameter;
        let max_d = self.max_tunnel_diameter;
        self.rs = ps.range(i32::from(min_d), i32::from(max_d)).unwrap_or(0) as i16;
        let rs_part_max_length_rs = self.rs * self.part_max_length_rs as i16;

        let maxlen: V3s16;
        if self.large_cave {
            maxlen = V3s16::new(
                rs_part_max_length_rs,
                rs_part_max_length_rs / 2,
                rs_part_max_length_rs,
            );
        } else {
            maxlen = V3s16::new(
                rs_part_max_length_rs,
                ps.range(1, i32::from(rs_part_max_length_rs)).unwrap_or(1) as i16,
                rs_part_max_length_rs,
            );
        }

        let mut vec = V3f::new(0.0, 0.0, 0.0);
        vec.z = ((ps.next() % maxlen.z.max(1) as u32) as i32) as f32 - f32::from(maxlen.z) / 2.0;
        vec.y = ((ps.next() % maxlen.y.max(1) as u32) as i32) as f32 - f32::from(maxlen.y) / 2.0;
        vec.x = ((ps.next() % maxlen.x.max(1) as u32) as i32) as f32 - f32::from(maxlen.x) / 2.0;

        // Jump downward sometimes
        if !self.large_cave && ps.range(0, 12).unwrap_or(1) == 0 {
            vec.z = ((ps.next() % maxlen.z.max(1) as u32) as i32) as f32 - f32::from(maxlen.z) / 2.0;
            vec.y = ((ps.next() % (maxlen.y * 2).max(1) as u32) as i32) as f32 - f32::from(maxlen.y);
            vec.x = ((ps.next() % maxlen.x.max(1) as u32) as i32) as f32 - f32::from(maxlen.x) / 2.0;
        }

        // Do not make caves that are entirely above ground, to fix shadow bugs
        // caused by overgenerated large caves.
        // It is only necessary to check the startpoint and endpoint.
        let p1 = V3s16::new(self.orp.x as i16, self.orp.y as i16, self.orp.z as i16);
        let p1 = V3s16::new(p1.x + self.of.x, p1.y + self.of.y, p1.z + self.of.z);
        let p1 = V3s16::new(p1.x + self.rs / 2, p1.y + self.rs / 2, p1.z + self.rs / 2);
        let p2 = V3s16::new(p1.x + vec.x as i16, p1.y + vec.y as i16, p1.z + vec.z as i16);

        // If startpoint and endpoint are above ground, disable placement of nodes
        // in carve_route while still running all PseudoRandom calls to ensure caves
        // are consistent with existing worlds.
        let tunnel_above_ground = p1.y > self.get_surface_from_heightmap(p1)
            && p2.y > self.get_surface_from_heightmap(p2);

        vec = V3f::new(vec.x + self.main_direction.x, vec.y + self.main_direction.y, vec.z + self.main_direction.z);

        let mut rp = V3f::new(self.orp.x + vec.x, self.orp.y + vec.y, self.orp.z + vec.z);
        if rp.x < 0.0 {
            rp.x = 0.0;
        } else if rp.x >= f32::from(self.ar.x) {
            rp.x = f32::from(self.ar.x) - 1.0;
        }

        if rp.y < f32::from(self.route_y_min) {
            rp.y = f32::from(self.route_y_min);
        } else if rp.y >= f32::from(self.route_y_max) {
            rp.y = f32::from(self.route_y_max) - 1.0;
        }

        if rp.z < 0.0 {
            rp.z = 0.0;
        } else if rp.z >= f32::from(self.ar.z) {
            rp.z = f32::from(self.ar.z) - 1.0;
        }

        vec = V3f::new(rp.x - self.orp.x, rp.y - self.orp.y, rp.z - self.orp.z);

        let mut veclen = vec.get_length();
        // As odd as it sounds, veclen is *exactly* 0.0 sometimes, causing a FPE
        if veclen < 0.05 {
            veclen = 1.0;
        }

        // Every second section is rough
        let randomize_xz = ps2.range(1, 2).unwrap_or(1) == 1;

        // Carve routes
        let mut f = 0.0f32;
        while f < 1.0 {
            self.carve_route(vm, ps, vec, f, randomize_xz, tunnel_above_ground);
            f += 1.0 / veclen;
        }

        self.orp = rp;
    }

    fn carve_route(
        &mut self,
        vm: &mut VoxelManipulator,
        ps: &mut PseudoRandom,
        vec: V3f,
        f: f32,
        randomize_xz: bool,
        tunnel_above_ground: bool,
    ) {
        let airnode = MapNode::from_content(CONTENT_AIR);
        let waternode = MapNode::from_content(self.c_water_source);
        let lavanode = MapNode::from_content(self.c_lava_source);

        let mut startp = V3s16::new(self.orp.x as i16, self.orp.y as i16, self.orp.z as i16);
        startp = V3s16::new(startp.x + self.of.x, startp.y + self.of.y, startp.z + self.of.z);

        let mut fp = V3f::new(
            self.orp.x + vec.x * f,
            self.orp.y + vec.y * f,
            self.orp.z + vec.z * f,
        );
        fp.x += 0.1 * ps.range(-10, 10).unwrap_or(0) as f32;
        fp.z += 0.1 * ps.range(-10, 10).unwrap_or(0) as f32;
        let cp = V3s16::new(fp.x as i16, fp.y as i16, fp.z as i16);

        let mut d0 = -self.rs / 2;
        let mut d1 = d0 + self.rs;
        if randomize_xz {
            d0 += ps.range(-1, 1).unwrap_or(0) as i16;
            d1 += ps.range(-1, 1).unwrap_or(0) as i16;
        }

        for z0 in d0..=d1 {
            let si = self.rs / 2 - mymax(0, z0.abs() - self.rs / 7 - 1);
            let x_start = -si - ps.range(0, 1).unwrap_or(0) as i16;
            let x_end = si - 1 + ps.range(0, 1).unwrap_or(0) as i16;
            for x0 in x_start..=x_end {
                if tunnel_above_ground {
                    continue;
                }

                let maxabsxz = mymax(x0.abs(), z0.abs());
                let si2 = self.rs / 2 - mymax(0, maxabsxz - self.rs / 7 - 1);
                for y0 in -si2..=si2 {
                    if self.large_cave_is_flat {
                        // Make large caves not so tall
                        if self.rs > 7 && y0.abs() >= self.rs / 3 {
                            continue;
                        }
                    }

                    let mut p = V3s16::new(cp.x + x0, cp.y + y0, cp.z + z0);
                    p = V3s16::new(p.x + self.of.x, p.y + self.of.y, p.z + self.of.z);

                    if !vm.m_area.contains(p) {
                        continue;
                    }

                    let i = vm.m_area.index_p(p) as usize;
                    let c = vm.m_data[i].get_content();
                    if !self.ndef.get(c).is_ground_content {
                        continue;
                    }

                    if self.large_cave {
                        let full_ymin = i32::from(self.node_min.y - MAP_BLOCKSIZE as i16);
                        let full_ymax = i32::from(self.node_max.y + MAP_BLOCKSIZE as i16);

                        if full_ymin < self.water_level && full_ymax > self.water_level {
                            vm.m_data[i] = if p.y <= self.water_level as i16 {
                                waternode
                            } else {
                                airnode
                            };
                        } else if full_ymax < self.water_level {
                            vm.m_data[i] = if i32::from(p.y) < i32::from(startp.y) - 2 {
                                lavanode
                            } else {
                                airnode
                            };
                        } else {
                            vm.m_data[i] = airnode;
                        }
                    } else {
                        if c == CONTENT_AIR {
                            continue;
                        }

                        vm.m_data[i] = airnode;
                        vm.m_flags[i] |= VMANIP_FLAG_CAVE;
                    }
                }
            }
        }
    }

    #[inline]
    fn get_surface_from_heightmap(&self, p: V3s16) -> i16 {
        if let Some(hm) = self.heightmap {
            if p.z >= self.node_min.z
                && p.z <= self.node_max.z
                && p.x >= self.node_min.x
                && p.x <= self.node_max.x
            {
                let index = (p.z - self.node_min.z) * self.ystride as i16 + (p.x - self.node_min.x);
                return hm[index as usize];
            }
        }

        self.water_level as i16
    }
}
