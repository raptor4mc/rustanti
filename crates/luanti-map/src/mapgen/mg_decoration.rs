//! 1:1 port of `mg_decoration.cpp`/`mg_decoration.h` (upstream: luanti-master/src/mapgen).
//!
//! Snapshot notes:
//! - `DECO_PLACE_CENTER_*` handling lives in `schematic.rs`
//!   (`Schematic::place_on_vmanip`), matching upstream `mg_schematic.cpp`
//!   (`Schematic::placeOnVManip`); `DecoSchematic::generate` only applies the
//!   Y-shift (ceiling / `place_offset_y`) quirk and delegates.
//! - `DecoLSystem::generate` requires `treegen`, which is not part of this
//!   slice; it is ported as a stub returning 0.
//!
//! SPDX-License-Identifier: LGPL-2.1-or-later

use std::collections::HashSet;

use luanti_util::noise::{noise_fractal_2d, NoiseParams};
use crate::irr_math::{V2, V3s16};
pub type V2s16 = V2<i16>;
use luanti_util::PcgRandom;

use crate::mapblock::MAX_MAP_GENERATION_LIMIT;
use crate::mapgen::schematic::Schematic;
use crate::mapnode::{ContentT, MapNode, CONTENT_AIR, CONTENT_IGNORE};
use crate::voxel::{VoxelArea, VoxelManipulator};

pub type Biome = u16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecorationType {
    Simple,
    Schematic,
    LSystem,
}

pub const DECO_PLACE_CENTER_X: u32 = 0x01;
pub const DECO_PLACE_CENTER_Y: u32 = 0x02;
pub const DECO_PLACE_CENTER_Z: u32 = 0x04;
pub const DECO_USE_NOISE: u32 = 0x08;
pub const DECO_FORCE_PLACEMENT: u32 = 0x10;
pub const DECO_LIQUID_SURFACE: u32 = 0x20;
pub const DECO_ALL_FLOORS: u32 = 0x40;
pub const DECO_ALL_CEILINGS: u32 = 0x80;

/// Shared decoration definition fields (upstream: the `Decoration` base class).
#[derive(Debug, Clone)]
pub struct DecorationBase {
    pub flags: u32,
    pub mapseed: i32,
    pub c_place_on: Vec<ContentT>,
    pub sidelen: i16,
    pub y_min: i16,
    pub y_max: i16,
    pub fill_ratio: f32,
    pub np: NoiseParams,
    pub c_spawnby: Vec<ContentT>,
    pub nspawnby: i16,
    pub place_offset_y: i16,
    pub check_offset: i16,
    pub biomes: HashSet<Biome>,
}

impl Default for DecorationBase {
    fn default() -> Self {
        DecorationBase {
            flags: 0,
            mapseed: 0,
            c_place_on: Vec::new(),
            sidelen: 1,
            y_min: 0,
            y_max: 0,
            fill_ratio: 0.0,
            np: NoiseParams::default(),
            c_spawnby: Vec::new(),
            nspawnby: -1,
            place_offset_y: 0,
            check_offset: -1,
            biomes: HashSet::new(),
        }
    }
}

/// `Mapgen` stand-in: the subset of `Mapgen` services `placeDeco` needs.
pub trait MapgenContext {
    fn vm(&mut self) -> &mut VoxelManipulator;
    fn seed(&self) -> i32;
    fn biomemap(&self) -> Option<&[Biome]>;
    fn heightmap(&self) -> Option<&[i16]>;
    /// `Mapgen::findGroundLevel`
    fn find_ground_level(&self, p: V2s16, y_min: i16, y_max: i16) -> i16;
    /// `Mapgen::findLiquidSurface`
    fn find_liquid_surface(&self, p: V2s16, y_min: i16, y_max: i16) -> i16;
    /// `Mapgen::getSurfaces`
    fn get_surfaces(&self, p: V2s16, y_min: i16, y_max: i16, floors: &mut Vec<i16>, ceilings: &mut Vec<i16>);
    /// `GenNotifyManager::addDecorationEvent`
    fn add_decoration_event(&mut self, pos: V3s16, deco_index: usize);
}

fn check_range(pr: &mut PcgRandom, min: i32, max: i32) -> i32 {
    match pr.range(min, max) {
        Ok(v) => v,
        Err(e) => panic!("PrngException: {}", e.0),
    }
}

fn contains(list: &[ContentT], c: ContentT) -> bool {
    list.contains(&c)
}

/// Upstream `Decoration` base class: trait object with shared params.
pub trait Decoration {
    fn base(&self) -> &DecorationBase;
    fn base_mut(&mut self) -> &mut DecorationBase;

    /// Upstream `Decoration::generate` pure virtual.
    fn generate(
        &mut self,
        vm: &mut VoxelManipulator,
        pr: &mut PcgRandom,
        p: V3s16,
        ceiling: bool,
    ) -> usize;

    /// Upstream `Decoration::canPlaceDecoration`.
    fn can_place_decoration(&self, vm: &VoxelManipulator, p: V3s16) -> bool {
        let b = self.base();
        // Note that `p` refers to the node the decoration will be placed ontop of,
        // not to the decoration itself.

        // Check if the decoration can be placed on this node
        let vi = vm.m_area.index(p.x, p.y, p.z);
        if !contains(&b.c_place_on, vm.m_data[vi as usize].param0) {
            return false;
        }

        // Don't continue if there are no spawnby constraints
        if b.nspawnby == -1 {
            return true;
        }

        let mut nneighs = 0;
        const DIRS: [V3s16; 8] = [
            V3s16::new(0, 1, 1),
            V3s16::new(0, 1, -1),
            V3s16::new(1, 1, 0),
            V3s16::new(-1, 1, 0),
            V3s16::new(1, 1, 1),
            V3s16::new(-1, 1, 1),
            V3s16::new(-1, 1, -1),
            V3s16::new(1, 1, -1),
        ];

        // Check these 16 neighboring nodes for enough spawnby nodes
        for dir in &DIRS {
            let index = vm.m_area.index(p.x + dir.x, p.y + dir.y, p.z + dir.z);
            if index < 0 || index as usize >= vm.m_data.len() {
                continue;
            }

            if contains(&b.c_spawnby, vm.m_data[index as usize].param0) {
                nneighs += 1;
            }
        }

        if b.check_offset != 0 {
            let dir_offset = V3s16::new(0, b.check_offset, 0);

            for dir in &DIRS {
                let index = vm.m_area.index(p.x + dir.x + dir_offset.x, p.y + dir.y + dir_offset.y, p.z + dir.z + dir_offset.z);
                if index < 0 || index as usize >= vm.m_data.len() {
                    continue;
                }

                if contains(&b.c_spawnby, vm.m_data[index as usize].param0) {
                    nneighs += 1;
                }
            }
        }

        nneighs >= b.nspawnby as i32
    }

    /// Upstream `Decoration::placeDeco`.
    fn place_deco(
        &mut self,
        mg: &mut dyn MapgenContext,
        blockseed: u32,
        nmin: V3s16,
        nmax: V3s16,
    ) {
        // Skip if y ranges do not overlap
        let (y_min, y_max, mut sidelen) = {
            let b = self.base();
            (b.y_min, b.y_max, b.sidelen)
        };
        if nmax.y < y_min || y_max < nmin.y {
            return;
        }

        let mut ps = PcgRandom::new(blockseed as u64 + 53);
        let carea_size = nmax.x - nmin.x + 1;
        if nmax.z - nmin.z + 1 != carea_size {
            // TODO: this is a stupid restriction, which we should lift
            panic!("Decoration::placeDeco requires a square area (XZ)");
        }

        // Divide area into parts
        // If chunksize is changed it may no longer be divisible by sidelen
        if carea_size % sidelen != 0 {
            sidelen = carea_size;
            self.base_mut().sidelen = sidelen;
        }

        let area = sidelen as i32 * sidelen as i32;
        let flags = self.base().flags;

        for z0 in (0..carea_size).step_by(sidelen as usize) {
            for x0 in (0..carea_size).step_by(sidelen as usize) {
                let p2d_min = V2s16::new(nmin.x + x0, nmin.z + z0);
                let p2d_max = V2s16::new(
                    nmin.x + x0 + sidelen - 1,
                    nmin.z + z0 + sidelen - 1,
                );

                let mut cover = false;
                // Amount of decorations
                let nval = if (flags & DECO_USE_NOISE) != 0 {
                    noise_fractal_2d(
                        &self.base().np,
                        (p2d_min.x + sidelen / 2) as f32,
                        (p2d_min.y + sidelen / 2) as f32,
                        self.base().mapseed,
                    )
                } else {
                    self.base().fill_ratio
                };
                let mut deco_count: u32 = 0;

                if nval >= 10.0 {
                    // Complete coverage. Disable random placement to avoid
                    // redundant multiple placements at one position.
                    cover = true;
                    deco_count = area as u32;
                } else {
                    let deco_count_f = area as f32 * nval;
                    if deco_count_f >= 1.0 {
                        deco_count = deco_count_f as u32;
                    } else if deco_count_f > 0.0 {
                        // For very low density calculate a chance for 1 decoration
                        if ps.next() as f32
                            <= deco_count_f * (PcgRandom::RANDOM_RANGE as f32)
                        {
                            deco_count = 1;
                        }
                    }
                }

                let mut x = p2d_min.x - 1;
                let mut z = p2d_min.y;

                for index in 0..deco_count as usize {
                    if !cover {
                        x = check_range(&mut ps, p2d_min.x as i32, p2d_max.x as i32) as i16;
                        z = check_range(&mut ps, p2d_min.y as i32, p2d_max.y as i32) as i16;
                    } else {
                        x += 1;
                        if x == p2d_max.x + 1 {
                            z += 1;
                            x = p2d_min.x;
                        }
                    }
                    let mapindex = (carea_size * (z - nmin.z) + (x - nmin.x)) as usize;

                    if (flags & DECO_ALL_FLOORS) != 0 || (flags & DECO_ALL_CEILINGS) != 0 {
                        // All-surfaces decorations
                        // Check biome of column
                        if let Some(biomemap) = mg.biomemap() {
                            if !self.base().biomes.is_empty()
                                && !self.base().biomes.contains(&biomemap[mapindex])
                            {
                                continue;
                            }
                        }

                        // Get all floors and ceilings in node column
                        let size = ((nmax.y - nmin.y + 1) / 2) as usize;
                        let mut floors = Vec::with_capacity(size);
                        let mut ceilings = Vec::with_capacity(size);

                        mg.get_surfaces(
                            V2s16::new(x, z),
                            nmin.y,
                            nmax.y,
                            &mut floors,
                            &mut ceilings,
                        );

                        if (flags & DECO_ALL_FLOORS) != 0 {
                            // Floor decorations
                            for &y in &floors {
                                if y < y_min || y > y_max {
                                    continue;
                                }

                                let pos = V3s16::new(x, y, z);
                                if self.generate(mg.vm(), &mut ps, pos, false) != 0 {
                                    mg.add_decoration_event(pos, index);
                                }
                            }
                        }

                        if (flags & DECO_ALL_CEILINGS) != 0 {
                            // Ceiling decorations
                            for &y in &ceilings {
                                if y < y_min || y > y_max {
                                    continue;
                                }

                                let pos = V3s16::new(x, y, z);
                                if self.generate(mg.vm(), &mut ps, pos, true) != 0 {
                                    mg.add_decoration_event(pos, index);
                                }
                            }
                        }
                    } else {
                        // Heightmap decorations
                        let y: i16;
                        if (flags & DECO_LIQUID_SURFACE) != 0 {
                            y = mg.find_liquid_surface(V2s16::new(x, z), nmin.y, nmax.y);
                        } else if let Some(heightmap) = mg.heightmap() {
                            y = heightmap[mapindex];
                        } else {
                            y = mg.find_ground_level(V2s16::new(x, z), nmin.y, nmax.y);
                        }

                        if y < y_min || y > y_max || y < nmin.y || y > nmax.y {
                            continue;
                        }

                        if let Some(biomemap) = mg.biomemap() {
                            if !self.base().biomes.is_empty()
                                && !self.base().biomes.contains(&biomemap[mapindex])
                            {
                                continue;
                            }
                        }

                        let pos = V3s16::new(x, y, z);
                        if self.generate(mg.vm(), &mut ps, pos, false) != 0 {
                            mg.add_decoration_event(pos, index);
                        }
                    }
                }
            }
        }
    }
}

/// Upstream `DecoSimple`.
#[derive(Debug, Clone)]
pub struct DecoSimple {
    pub b: DecorationBase,
    pub c_decos: Vec<ContentT>,
    pub deco_height: i16,
    pub deco_height_max: i16,
    pub deco_param2: u8,
    pub deco_param2_max: u8,
}

impl Default for DecoSimple {
    fn default() -> Self {
        DecoSimple {
            b: DecorationBase::default(),
            c_decos: Vec::new(),
            deco_height: 1,
            deco_height_max: 0,
            deco_param2: 0,
            deco_param2_max: 0,
        }
    }
}

impl Decoration for DecoSimple {
    fn base(&self) -> &DecorationBase {
        &self.b
    }
    fn base_mut(&mut self) -> &mut DecorationBase {
        &mut self.b
    }

    fn generate(
        &mut self,
        vm: &mut VoxelManipulator,
        pr: &mut PcgRandom,
        p: V3s16,
        ceiling: bool,
    ) -> usize {
        // Don't bother if there aren't any decorations to place
        if self.c_decos.is_empty() {
            return 0;
        }

        if !self.can_place_decoration(vm, p) {
            return 0;
        }

        let b = self.b.clone();

        // Check for placement outside the voxelmanip volume
        if ceiling {
            // Ceiling decorations
            // 'place offset y' is inverted
            if (p.y as i32 - b.place_offset_y as i32
                - self.deco_height.max(self.deco_height_max) as i32)
                < vm.m_area.min_edge.y as i32
            {
                return 0;
            }

            if (p.y as i32 - 1 - b.place_offset_y as i32) > vm.m_area.max_edge.y as i32 {
                return 0;
            }
        } else {
            // Heightmap and floor decorations
            if (p.y as i32 + b.place_offset_y as i32
                + self.deco_height.max(self.deco_height_max) as i32)
                > vm.m_area.max_edge.y as i32
            {
                return 0;
            }

            if (p.y as i32 + 1 + b.place_offset_y as i32) < vm.m_area.min_edge.y as i32 {
                return 0;
            }
        }

        let c_place = self.c_decos[check_range(pr, 0, self.c_decos.len() as i32 - 1) as usize];
        let height = if self.deco_height_max > 0 {
            check_range(pr, self.deco_height as i32, self.deco_height_max as i32)
        } else {
            self.deco_height as i32
        };
        let param2 = if self.deco_param2_max > 0 {
            check_range(pr, self.deco_param2 as i32, self.deco_param2_max as i32) as u8
        } else {
            self.deco_param2
        };
        let force_placement = (b.flags & DECO_FORCE_PLACEMENT) != 0;

        let em = vm.m_area.get_extent();
        let mut vi = vm.m_area.index(p.x, p.y, p.z) as u32;

        if ceiling {
            // Ceiling decorations
            // 'place offset y' is inverted
            VoxelArea::add_y(em, &mut vi, -b.place_offset_y);

            for _ in 0..height {
                VoxelArea::add_y(em, &mut vi, -1);
                let c = vm.m_data[vi as usize].param0;
                if c != CONTENT_AIR && c != CONTENT_IGNORE && !force_placement {
                    break;
                }

                vm.m_data[vi as usize] = MapNode::new(c_place, 0, param2);
            }
        } else {
            // Heightmap and floor decorations
            VoxelArea::add_y(em, &mut vi, b.place_offset_y);

            for _ in 0..height {
                VoxelArea::add_y(em, &mut vi, 1);
                let c = vm.m_data[vi as usize].param0;
                if c != CONTENT_AIR && c != CONTENT_IGNORE && !force_placement {
                    break;
                }

                vm.m_data[vi as usize] = MapNode::new(c_place, 0, param2);
            }
        }

        1
    }
}

/// Upstream `DecoSchematic`.
pub struct DecoSchematic {
    pub b: DecorationBase,
    pub rotation: crate::mapnode::Rotation,
    pub schematic: Option<Schematic>,
}

impl Default for DecoSchematic {
    fn default() -> Self {
        DecoSchematic {
            b: DecorationBase::default(),
            rotation: crate::mapnode::Rotation::Rotate0,
            schematic: None,
        }
    }
}

impl Decoration for DecoSchematic {
    fn base(&self) -> &DecorationBase {
        &self.b
    }
    fn base_mut(&mut self) -> &mut DecorationBase {
        &mut self.b
    }

    fn generate(
        &mut self,
        vm: &mut VoxelManipulator,
        pr: &mut PcgRandom,
        mut p: V3s16,
        ceiling: bool,
    ) -> usize {
        // Schematic could have been unloaded but not the decoration
        // In this case generate() does nothing (but doesn't *fail*)
        let schematic = match self.schematic {
            Some(ref s) => s,
            None => return 0,
        };

        if !self.can_place_decoration(vm, p) {
            return 0;
        }

        let b = self.b.clone();
        let flags = b.flags;

        if (flags & DECO_PLACE_CENTER_Y) == 0 {
            // Only apply 'place offset y' if not 'deco place center y'
            // (center-Y adjustment is done in Schematic::place_on_vmanip,
            // upstream mg_schematic.cpp)
            if ceiling {
                // Shift down so that schematic top layer is level with ceiling
                // 'place offset y' is inverted
                p.y -= b.place_offset_y + schematic.size.y - 1;
            } else {
                p.y += b.place_offset_y;
            }
        }

        // Effective (rotated) schematic size, needed for the bounds check and
        // for the center-X/Z adjustments performed on the schematic side.
        let mut rot = self.rotation;
        if rot == crate::mapnode::Rotation::RotateRand {
            rot = match check_range(pr, 0, 3) {
                1 => crate::mapnode::Rotation::Rotate90,
                2 => crate::mapnode::Rotation::Rotate180,
                3 => crate::mapnode::Rotation::Rotate270,
                _ => crate::mapnode::Rotation::Rotate0,
            };
        }
        let s = schematic.effective_size(rot);

        // Check schematic top and base are in voxelmanip
        if p.y as i32 + s.y as i32 - 1 > vm.m_area.max_edge.y as i32 {
            return 0;
        }

        if p.y < vm.m_area.min_edge.y {
            return 0;
        }

        let force_placement = (flags & DECO_FORCE_PLACEMENT) != 0;

        schematic.place_on_vmanip(vm, p, flags, rot, force_placement);

        1
    }
}

/// Upstream `DecoLSystem`.
///
/// OMISSION: `treegen::make_ltree` is not part of this slice, so `generate`
/// is a stub that places nothing (returns 0) instead of generating a tree.
#[derive(Debug, Clone)]
pub struct DecoLSystem {
    pub b: DecorationBase,
}

impl Default for DecoLSystem {
    fn default() -> Self {
        DecoLSystem { b: DecorationBase::default() }
    }
}

impl Decoration for DecoLSystem {
    fn base(&self) -> &DecorationBase {
        &self.b
    }
    fn base_mut(&mut self) -> &mut DecorationBase {
        &mut self.b
    }

    fn generate(
        &mut self,
        _vm: &mut VoxelManipulator,
        _pr: &mut PcgRandom,
        _p: V3s16,
        _ceiling: bool,
    ) -> usize {
        0 // treegen not ported in this snapshot
    }
}

/// Upstream `DecorationManager` — snapshot port is a `Vec` of boxed trait objects.
#[derive(Default)]
pub struct DecorationManager {
    pub decos: Vec<Box<dyn Decoration>>,
}

impl DecorationManager {
    /// Upstream `DecorationManager::create` (per-type constructor).
    pub fn create(deco_type: DecorationType) -> Box<dyn Decoration> {
        match deco_type {
            DecorationType::Simple => Box::new(DecoSimple::default()),
            DecorationType::Schematic => Box::new(DecoSchematic::default()),
            DecorationType::LSystem => Box::new(DecoLSystem::default()),
        }
    }

    /// Upstream `DecorationManager::placeAllDecos`.
    pub fn place_all_decos(
        &mut self,
        mg: &mut dyn MapgenContext,
        mut blockseed: u32,
        nmin: V3s16,
        nmax: V3s16,
    ) {
        for deco in self.decos.iter_mut() {
            deco.place_deco(mg, blockseed, nmin, nmax);
            blockseed = blockseed.wrapping_add(1);
        }
    }
}
