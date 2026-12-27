//! MapgenBasic layer (upstream: src/mapgen/mapgen.cpp `class MapgenBasic`).
//!
//! Ported as a struct that MapgenV7 composes. Biome node placement
//! (`generateBiomes`), dust (`dustTopNodes`), and the cave/cavern
//! dispatchers are bit-exact ports; ores and decorations dispatchers are
//! omitted (mg_ore/mg_decoration are separate slices, not yet ported).
//!
//! Bit-exact quirks preserved:
//! - `generateBiomes` walks each column top-down with `nplaced` semantics:
//!   U16_MAX disables top/filler, water resets it to 0, and
//!   `base_filler = max(depth_top + depth_filler + noise_filler_depth, 0)`.
//! - Biome recalculation only when `y <= biome_y_next` using the transition
//!   cache (downwards scanning).
//! - Water biome fallback into biomemap when no stone surface exists.
//! - `dustTopNodes` starts at `full_node_max.Y` when the node there is air,
//!   drops from 16 nodes above the mapchunk top.

use super::biomegen::{BiomeGen, BiomeManager, BiomeT, BIOME_NONE};
use super::cavegen::{CavesNoiseIntersection, CavesRandomWalk, CavernsNoise};
use super::MMVManip;
use crate::irr_math::V3s16;
use crate::mapnode::{ContentT, MapNode, CONTENT_AIR, CONTENT_IGNORE};
use crate::nodedef::{NodeDefManager, NodeDrawType};
use crate::voxel::VoxelArea;
use luanti_util::noise::{Noise, NoiseParams, PseudoRandom};
use std::rc::Rc;

pub const U16_MAX: u16 = u16::MAX;

/// Upstream MapgenBasic state subset (no EmergeParams: the biome manager and
/// biome generator are provided by the caller).
pub struct MapgenBasic {
    pub biomegen: Rc<std::cell::RefCell<dyn BiomeGen>>,
    pub bmgr: Rc<BiomeManager>,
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
    pub noise_filler_depth: Noise,

    pub heightmap: Vec<i16>,
    pub biomemap: Vec<BiomeT>,
    pub gennotify: super::GenerateNotifier,

    // Looked up content (MapgenBasic constructor)
    pub c_stone: ContentT,
    pub c_water_source: ContentT,
    pub c_river_water_source: ContentT,
    pub c_lava_source: ContentT,
    pub c_cobble: ContentT,
}

impl MapgenBasic {
    /// Upstream MapgenBasic::MapgenBasic.
    pub fn new(
        ndef: &NodeDefManager,
        biomegen: Rc<std::cell::RefCell<dyn BiomeGen>>,
        bmgr: Rc<BiomeManager>,
        params: &crate::mapgen::mapgen_v7::MapgenV7SharedParams,
        noise_filler_depth: Noise,
    ) -> Self {
        let c_stone = ndef.get_id_or_ignore("mapgen_stone");
        let c_water_source = ndef.get_id_or_ignore("mapgen_water_source");
        let c_river_water_source = ndef.get_id_or_ignore("mapgen_river_water_source");
        let mut c_lava_source = ndef.get_id_or_ignore("mapgen_lava_source");
        let c_cobble = ndef.get_id_or_ignore("mapgen_cobble");

        // Fall back to more basic content if not defined.
        // Lava falls back to water as both are suitable as cave liquids.
        if c_lava_source == CONTENT_IGNORE {
            c_lava_source = c_water_source;
        }

        MapgenBasic {
            biomegen,
            bmgr,
            csize: params.csize,
            seed: params.seed,
            water_level: params.water_level,
            cave_width: params.cave_width,
            large_cave_depth: params.large_cave_depth,
            small_cave_num_min: params.small_cave_num_min,
            small_cave_num_max: params.small_cave_num_max,
            large_cave_num_min: params.large_cave_num_min,
            large_cave_num_max: params.large_cave_num_max,
            large_cave_flooded: params.large_cave_flooded,
            cavern_limit: params.cavern_limit,
            cavern_taper: params.cavern_taper,
            cavern_threshold: params.cavern_threshold,
            dungeon_ymin: params.dungeon_ymin,
            dungeon_ymax: params.dungeon_ymax,
            np_cave1: params.np_cave1,
            np_cave2: params.np_cave2,
            np_cavern: params.np_cavern,
            np_dungeons: params.np_dungeons,
            noise_filler_depth,
            heightmap: vec![0; (params.csize.x * params.csize.z) as usize],
            biomemap: vec![BIOME_NONE; (params.csize.x * params.csize.z) as usize],
            gennotify: super::GenerateNotifier::default(),
            c_stone,
            c_water_source,
            c_river_water_source,
            c_lava_source,
            c_cobble,
        }
    }

    /// Upstream MapgenBasic::generateBiomes.
    pub fn generate_biomes(&mut self, vm: &mut MMVManip, _ndef: &NodeDefManager, node_min: V3s16, node_max: V3s16) {
        let em = vm.m_area.get_extent();
        let mut index = 0usize;

        self.noise_filler_depth.noise_map_2d_mut(node_min.x as f32, node_min.z as f32, None);

        for z in node_min.z..=node_max.z {
            for x in node_min.x..=node_max.x {
                let mut biome: Option<Rc<super::biomegen::Biome>> = None;
                let mut water_biome_index: BiomeT = 0;
                let mut depth_top: u16 = 0;
                let mut base_filler: u16 = 0;
                let mut depth_water_top: u16 = 0;
                let mut depth_riverbed: u16 = 0;
                let mut vi = vm.m_area.index(x, node_max.y, z) as u32;

                let mut biome_y_next = self.biomegen.borrow().get_next_transition_y(node_max.y);

                // Check node at base of mapchunk above, either a node of a previously
                // generated mapchunk or if not, a node of overgenerated base terrain.
                let c_above = vm.m_data[(vi + em.x as u32) as usize].get_content();
                let mut air_above = c_above == CONTENT_AIR;
                let mut river_water_above = c_above == self.c_river_water_source;
                let mut water_above = c_above == self.c_water_source || river_water_above;

                self.biomemap[index] = BIOME_NONE;

                // If there is air or water above enable top/filler placement, otherwise force
                // nplaced to stone level by setting a number exceeding any possible filler depth.
                let mut nplaced: u16 = if air_above || water_above { 0 } else { U16_MAX };

                let mut y = node_max.y;
                while y >= node_min.y {
                    let c = vm.m_data[vi as usize].get_content();
                    let biome_outdated = biome.is_none() || y <= biome_y_next;
                    // Biome is (re)calculated:
                    // 1. At the surface of stone below air or water.
                    // 2. At the surface of water below air.
                    // 3. When stone or water is detected but biome has not yet been calculated.
                    // 4. When stone or water is detected just below a biome's lower limit.
                    let is_stone_surface = (c == self.c_stone)
                        && (air_above || water_above || biome_outdated); // 1, 3, 4

                    let is_water_surface = (c == self.c_water_source || c == self.c_river_water_source)
                        && (air_above || biome_outdated); // 2, 3, 4

                    if is_stone_surface || is_water_surface {
                        if biome_outdated {
                            // (Re)calculate biome
                            biome = self
                                .biomegen
                                .borrow()
                                .get_biome_at_index(index, V3s16::new(x, y, z));
                            biome_y_next = self.biomegen.borrow().get_next_transition_y(y);
                        }
                        let biome = biome.as_ref().unwrap_or_else(|| panic!("unexpected None in mapgen state"));

                        // Add biome to biomemap at first stone surface detected
                        if self.biomemap[index] == BIOME_NONE && is_stone_surface {
                            self.biomemap[index] = biome.index;
                        }

                        // Store biome of first water surface detected, as a fallback
                        // entry for the biomemap.
                        if water_biome_index == 0 && is_water_surface {
                            water_biome_index = biome.index;
                        }

                        depth_top = biome.depth_top as u16;
                        base_filler = ((depth_top as f32
                            + biome.depth_filler as f32
                            + self.noise_filler_depth.result[index])
                            .max(0.0)) as u16;
                        depth_water_top = biome.depth_water_top as u16;
                        depth_riverbed = biome.depth_riverbed as u16;
                    }

                    let biome = biome.clone();
                    if c == self.c_stone {
                        let c_below = vm.m_data[(vi - em.x as u32) as usize].get_content();

                        // If the node below isn't solid, make this node stone, so that
                        // any top/filler nodes above are structurally supported.
                        // This is done by aborting the cycle of top/filler placement
                        // immediately by forcing nplaced to stone level.
                        if c_below == CONTENT_AIR
                            || c_below == self.c_water_source
                            || c_below == self.c_river_water_source
                        {
                            nplaced = U16_MAX;
                        }

                        let b = biome.as_ref().unwrap_or_else(|| panic!("unexpected None in mapgen state"));
                        if river_water_above {
                            if nplaced < depth_riverbed {
                                vm.m_data[vi as usize] = MapNode::from_content(b.c_riverbed);
                                nplaced += 1;
                            } else {
                                nplaced = U16_MAX; // Disable top/filler placement
                                river_water_above = false;
                            }
                        } else if nplaced < depth_top {
                            vm.m_data[vi as usize] = MapNode::from_content(b.c_top);
                            nplaced += 1;
                        } else if nplaced < base_filler {
                            vm.m_data[vi as usize] = MapNode::from_content(b.c_filler);
                            nplaced += 1;
                        } else {
                            vm.m_data[vi as usize] = MapNode::from_content(b.c_stone);
                            nplaced = U16_MAX; // Disable top/filler placement
                        }

                        air_above = false;
                        water_above = false;
                    } else if c == self.c_water_source {
                        let b = biome.as_ref().unwrap_or_else(|| panic!("unexpected None in mapgen state"));
                        vm.m_data[vi as usize] = MapNode::from_content(
                            if y > self.water_level - depth_water_top as i16 {
                                b.c_water_top
                            } else {
                                b.c_water
                            },
                        );
                        nplaced = 0; // Enable top/filler placement for next surface
                        air_above = false;
                        water_above = true;
                    } else if c == self.c_river_water_source {
                        let b = biome.as_ref().unwrap_or_else(|| panic!("unexpected None in mapgen state"));
                        vm.m_data[vi as usize] = MapNode::from_content(b.c_river_water);
                        nplaced = 0; // Enable riverbed placement for next surface
                        air_above = false;
                        water_above = true;
                        river_water_above = true;
                    } else if c == CONTENT_AIR {
                        nplaced = 0; // Enable top/filler placement for next surface
                        air_above = true;
                        water_above = false;
                    } else {
                        // Possible various nodes overgenerated from neighboring mapchunks
                        nplaced = U16_MAX; // Disable top/filler placement
                        air_above = false;
                        water_above = false;
                    }

                    VoxelArea::add_y(em, &mut vi, -1);
                    y -= 1;
                }
                // If no stone surface detected in mapchunk column and a water surface
                // biome fallback exists, add it to the biomemap. This avoids water
                // surface decorations failing in deep water.
                if self.biomemap[index] == BIOME_NONE && water_biome_index != 0 {
                    self.biomemap[index] = water_biome_index;
                }
                index += 1;
            }
        }
    }

    /// Upstream MapgenBasic::dustTopNodes.
    pub fn dust_top_nodes(&self, vm: &mut MMVManip, ndef: &NodeDefManager, node_min: V3s16, node_max: V3s16, full_node_max: V3s16) {
        if node_max.y < self.water_level {
            return;
        }

        let em = vm.m_area.get_extent();
        let mut index = 0usize;

        for z in node_min.z..=node_max.z {
            for x in node_min.x..=node_max.x {
                let biome = self.bmgr.get_raw(self.biomemap[index]).unwrap_or_else(|| panic!("unexpected None in mapgen state"));

                if biome.c_dust == CONTENT_IGNORE {
                    index += 1;
                    continue;
                }

                // Check if mapchunk above has generated, if so, drop dust from 16 nodes
                // above current mapchunk top, above decorations that will extend above
                // the current mapchunk. If the mapchunk above has not generated, it
                // will provide this required dust when it does.
                let mut vi = vm.m_area.index(x, full_node_max.y, z) as u32;
                let c_full_max = vm.m_data[vi as usize].get_content();
                let y_start;

                if c_full_max == CONTENT_AIR {
                    y_start = full_node_max.y - 1;
                } else if c_full_max == CONTENT_IGNORE {
                    vi = vm.m_area.index(x, node_max.y + 1, z) as u32;
                    let c_max = vm.m_data[vi as usize].get_content();

                    if c_max == CONTENT_AIR {
                        y_start = node_max.y;
                    } else {
                        index += 1;
                        continue;
                    }
                } else {
                    index += 1;
                    continue;
                }

                vi = vm.m_area.index(x, y_start, z) as u32;
                let mut y = y_start;
                while y >= node_min.y - 1 {
                    if vm.m_data[vi as usize].get_content() != CONTENT_AIR {
                        break;
                    }
                    VoxelArea::add_y(em, &mut vi, -1);
                    y -= 1;
                }

                let c = vm.m_data[vi as usize].get_content();
                let dtype = ndef.get(c).drawtype;
                // Only place on cubic, walkable, non-dust nodes.
                // Dust check needed due to avoid double layer of dust caused by
                // dropping dust from 16 nodes above mapchunk top.
                let dtype_ok = matches!(
                    dtype,
                    NodeDrawType::Normal
                        | NodeDrawType::AllFaces
                        | NodeDrawType::AllFacesOptional
                        | NodeDrawType::Glasslike
                        | NodeDrawType::GlasslikeFramed
                        | NodeDrawType::GlasslikeFramedOptional
                );
                if dtype_ok && ndef.get(c).walkable && c != biome.c_dust {
                    VoxelArea::add_y(em, &mut vi, 1);
                    vm.m_data[vi as usize] = MapNode::from_content(biome.c_dust);
                }
                index += 1;
            }
        }
    }

    /// Upstream MapgenBasic::generateCavesNoiseIntersection.
    pub fn generate_caves_noise_intersection(&self, ndef: &NodeDefManager, vm: &mut MMVManip, node_min: V3s16, node_max: V3s16, max_stone_y: i16) -> Result<(), luanti_util::noise::InvalidNoiseParamsException> {
        // cave_width >= 10 is used to disable generation and avoid the intensive
        // 3D noise calculations. Tunnels already have zero width when cave_width > 1.
        if node_min.y > max_stone_y || self.cave_width >= 10.0 {
            return Ok(());
        }

        let biomegen_ref = self.biomegen.borrow();
        let mut caves_noise = CavesNoiseIntersection::new(
            ndef,
            &self.bmgr,
            &*biomegen_ref,
            self.csize,
            &self.np_cave1,
            &self.np_cave2,
            self.seed,
            self.cave_width,
        )?;

        caves_noise.generate_caves(vm, node_min, node_max, &self.biomemap);
        Ok(())
    }

    /// Upstream MapgenBasic::generateCavesRandomWalk.
    pub fn generate_caves_random_walk(&mut self, ndef: &NodeDefManager, vm: &mut MMVManip, node_min: V3s16, node_max: V3s16, max_stone_y: i16, large_cave_ymax: i16, blockseed: u32) {
        if node_min.y > max_stone_y {
            return;
        }

        let mut ps = PseudoRandom::new((blockseed as i32).wrapping_add(21343));
        // Small randomwalk caves
        let num_small_caves = ps
            .range(self.small_cave_num_min as i32, self.small_cave_num_max as i32)
            .unwrap_or(0) as u32;

        for _ in 0..num_small_caves {
            let biomegen_ref = self.biomegen.borrow();
            let mut cave = CavesRandomWalk::new(
                ndef,
                Some(&mut self.gennotify),
                self.seed,
                self.water_level,
                self.c_water_source,
                self.c_lava_source,
                self.large_cave_flooded,
                Some(&*biomegen_ref),
            );
            let hm = self.heightmap.clone();
            cave.make_cave(vm, node_min, node_max, &mut ps, false, max_stone_y, Some(&hm));
        }

        if node_max.y > large_cave_ymax {
            return;
        }

        // Large randomwalk caves below 'large_cave_ymax'.
        // 'large_cave_ymax' can differ from the 'large_cave_depth' mapgen parameter,
        // it is set to world base to disable large caves in or near caverns.
        let num_large_caves = ps
            .range(self.large_cave_num_min as i32, self.large_cave_num_max as i32)
            .unwrap_or(0) as u32;

        for _ in 0..num_large_caves {
            let biomegen_ref = self.biomegen.borrow();
            let mut cave = CavesRandomWalk::new(
                ndef,
                Some(&mut self.gennotify),
                self.seed,
                self.water_level,
                self.c_water_source,
                self.c_lava_source,
                self.large_cave_flooded,
                Some(&*biomegen_ref),
            );
            let hm = self.heightmap.clone();
            cave.make_cave(vm, node_min, node_max, &mut ps, true, max_stone_y, Some(&hm));
        }
    }

    /// Upstream MapgenBasic::generateCavernsNoise.
    pub fn generate_caverns_noise(&mut self, ndef: &NodeDefManager, vm: &mut MMVManip, node_min: V3s16, node_max: V3s16, max_stone_y: i16) -> Result<bool, luanti_util::noise::InvalidNoiseParamsException> {
        if node_min.y > max_stone_y || node_min.y > self.cavern_limit {
            return Ok(false);
        }

        let mut caverns_noise = CavernsNoise::new(
            self.csize,
            &self.np_cavern,
            self.seed,
            self.cavern_limit,
            self.cavern_taper,
            self.cavern_threshold,
        )?;

        Ok(caverns_noise.generate_caverns(ndef, vm, node_min, node_max))
    }
}
