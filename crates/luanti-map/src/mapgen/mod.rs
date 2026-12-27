//! Map generation shared base (upstream: src/mapgen/mapgen.{h,cpp} — the
//! Mapgen / MapgenBasic base layer used by MapgenV7).
//!
//! Ported here because MapgenV7 (mapgen_v7.rs) is the first mapgen slice in
//! this workspace; a later wave may move more of mapgen.cpp into this module.
//! Bit-exact quirks preserved:
//! - `get_block_seed2` uses unsigned u32 arithmetic (upstream avoids signed
//!   overflow UB by multiplying by unsigned constants).
//! - `node_min`/`node_max`/`full_node_*` derivation from block positions.
//! - `VoxelArea::add_y` index walking on the voxel manip extent.

use crate::irr_math::V3s16;
use crate::mapnode::{ContentT, MapNode, CONTENT_AIR, CONTENT_IGNORE};
use crate::nodedef::NodeDefManager;
use crate::pointabilities::PointabilityType;
use crate::voxel::{VoxelArea, VoxelManipulator};
use luanti_util::noise::FlagDesc;
use luanti_util::numeric::MAP_BLOCKSIZE;
use std::collections::{HashSet, VecDeque};

pub mod biomegen;
pub mod cavegen;
pub mod dungeongen;
pub mod mapgen_basic;
pub mod mapgen_v7;
pub mod mg_biome;
pub mod mg_decoration;
pub mod mg_ore;
pub mod schematic;

pub const MAX_MAP_GENERATION_LIMIT: i16 = 31007;

/// Upstream mapgen flags (mapgen.h).
pub const MG_CAVES: u32 = 0x02;
pub const MG_DUNGEONS: u32 = 0x04;
pub const MG_LIGHT: u32 = 0x10;
pub const MG_DECORATIONS: u32 = 0x20;
pub const MG_BIOMES: u32 = 0x40;
pub const MG_ORES: u32 = 0x80;

pub const FLAGDESC_MAPGEN: &[FlagDesc] = &[
    FlagDesc { name: "caves", flag: MG_CAVES },
    FlagDesc { name: "dungeons", flag: MG_DUNGEONS },
    FlagDesc { name: "light", flag: MG_LIGHT },
    FlagDesc { name: "decorations", flag: MG_DECORATIONS },
    FlagDesc { name: "biomes", flag: MG_BIOMES },
    FlagDesc { name: "ores", flag: MG_ORES },
];

/// Voxel manipulator flag marking carved cave nodes (upstream
/// `VMANIP_FLAG_CAVE`, stored in `m_flags`).
pub const VMANIP_FLAG_CAVE: u8 = 0x01;

/// Upstream MMVManip: a VoxelManipulator with mapgen flag bits. The mapgen
/// slice only uses the `m_flags` bit for caves, so this is a type alias.
pub type MMVManip = VoxelManipulator;

/// Upstream UniqueQueue (util/container.h): FIFO queue without duplicates.
pub struct UniqueQueue<T: Eq + std::hash::Hash + Copy> {
    queue: VecDeque<T>,
    set: HashSet<T>,
}

impl<T: Eq + std::hash::Hash + Copy> Default for UniqueQueue<T> {
    fn default() -> Self {
        UniqueQueue {
            queue: VecDeque::new(),
            set: HashSet::new(),
        }
    }
}

impl<T: Eq + std::hash::Hash + Copy> UniqueQueue<T> {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push_back(&mut self, item: T) {
        if self.set.insert(item) {
            self.queue.push_back(item);
        }
    }

    pub fn pop_front(&mut self) -> Option<T> {
        let item = self.queue.pop_front();
        if let Some(i) = item {
            self.set.remove(&i);
        }
        item
    }

    pub fn is_empty(&self) -> bool {
        self.queue.is_empty()
    }

    pub fn len(&self) -> usize {
        self.queue.len()
    }
}

/// Generation notify event types relevant to the ported slice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GenNotifyType {
    Temple,
    CaveBegin,
    LargeCaveBegin,
    CaveEnd,
    LargeCaveEnd,
    Dungeon,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GenNotifyEvent {
    pub type_: GenNotifyType,
    pub pos: V3s16,
}

/// Upstream GenerateNotifier, reduced to event recording (the `notify_on`
/// filter set is always "all" in this slice; the Script API wiring is not
/// ported).
#[derive(Default)]
pub struct GenerateNotifier {
    pub notify_events: Vec<GenNotifyEvent>,
}

impl GenerateNotifier {
    pub fn add_event(&mut self, type_: GenNotifyType, pos: V3s16) -> bool {
        self.notify_events.push(GenNotifyEvent { type_, pos });
        true
    }

    pub fn clear_events(&mut self) {
        self.notify_events.clear();
    }
}

/// Upstream MapgenParams base, subset relevant to the ported slice.
#[derive(Debug, Clone)]
pub struct MapgenParams {
    pub seed: i32,
    pub water_level: i16,
    pub mapgen_limit: i16,
    pub flags: u32,
    pub chunksize: V3s16,
}

impl Default for MapgenParams {
    fn default() -> Self {
        MapgenParams {
            seed: 0,
            water_level: 1,
            mapgen_limit: MAX_MAP_GENERATION_LIMIT,
            flags: MG_LIGHT | MG_DECORATIONS | MG_BIOMES | MG_CAVES | MG_DUNGEONS,
            chunksize: V3s16::new(5, 5, 5),
        }
    }
}

impl MapgenParams {
    pub fn read_params(&mut self, settings: &luanti_util::settings::Settings) {
        if let Some(seed_str) = settings.get_no_ex("seed") {
            if !seed_str.is_empty() {
                // Upstream read_seed(): parse as u64, truncate to s32.
                if let Ok(v) = seed_str.trim().parse::<u64>() {
                    self.seed = v as i32;
                }
            }
        }

        if let Some(v) = settings.get_no_ex("water_level") {
            if let Ok(v) = v.trim().parse::<i16>() {
                self.water_level = v;
            }
        }
        if let Some(v) = settings.get_no_ex("mapgen_limit") {
            if let Ok(v) = v.trim().parse::<i16>() {
                self.mapgen_limit = v;
            }
        }
        if let Some(v) = settings.get_flag_str_no_ex("mg_flags", Some(FLAGDESC_MAPGEN)) {
            self.flags = v;
        }

        if let Some(chunksize_str) = settings.get_no_ex("chunksize") {
            if let Ok(v) = chunksize_str.trim().parse::<i16>() {
                if (1..=999).contains(&v) {
                    self.chunksize = V3s16::new(v, v, v);
                }
            }
        }
    }

    pub fn write_params(&self, settings: &mut luanti_util::settings::Settings) {
        settings.set("seed", &self.seed.to_string());
        settings.set_s16("water_level", self.water_level);
        settings.set_s16("mapgen_limit", self.mapgen_limit);
        settings.set_flag_str("mg_flags", self.flags, Some(FLAGDESC_MAPGEN), u32::MAX);
        settings.set_s16("chunksize", self.chunksize.x);
    }
}

/// Upstream Mapgen base state, as used by MapgenV7. `vm` is passed per-call
/// instead of stored as a pointer (borrow rules); noise strides and the
/// heightmap live here exactly like upstream MapgenBasic.
pub struct MapgenBase {
    pub seed: i32,
    pub water_level: i16,
    pub flags: u32,
    pub spflags: u32,
    pub csize: V3s16,
    pub ystride: i32,
    pub zstride: i32,
    pub zstride_1d: i32,
    pub zstride_1u1d: i32,
    pub heightmap: Vec<i16>,
    pub blockseed: u32,
    pub generating: bool,
    pub node_min: V3s16,
    pub node_max: V3s16,
    pub full_node_min: V3s16,
    pub full_node_max: V3s16,
    pub gennotify: GenerateNotifier,
}

impl MapgenBase {
    pub fn new(seed: i32, water_level: i16, flags: u32, spflags: u32, csize: V3s16) -> Self {
        MapgenBase {
            seed,
            water_level,
            flags,
            spflags,
            csize,
            ystride: csize.x as i32,
            zstride: (csize.x * csize.y) as i32,
            zstride_1d: (csize.x * (csize.y + 1)) as i32,
            zstride_1u1d: (csize.x * (csize.y + 2)) as i32,
            heightmap: vec![0; (csize.x * csize.z) as usize],
            blockseed: 0,
            generating: false,
            node_min: V3s16::new(0, 0, 0),
            node_max: V3s16::new(0, 0, 0),
            full_node_min: V3s16::new(0, 0, 0),
            full_node_max: V3s16::new(0, 0, 0),
            gennotify: GenerateNotifier::default(),
        }
    }

    /// Upstream Mapgen::getBlockSeed.
    pub fn get_block_seed(p: V3s16, seed: i32) -> u32 {
        (seed as u32)
            .wrapping_add((p.z as i32 as u32).wrapping_mul(38134234))
            .wrapping_add((p.y as i32 as u32).wrapping_mul(42123))
            .wrapping_add((p.x as i32 as u32).wrapping_mul(23))
    }

    /// Upstream Mapgen::getBlockSeed2 (unsigned arithmetic, no UB).
    pub fn get_block_seed2(p: V3s16, seed: i32) -> u32 {
        let mut n = 1619u32.wrapping_mul(p.x as i32 as u32)
            .wrapping_add(31337u32.wrapping_mul(p.y as i32 as u32))
            .wrapping_add(52591u32.wrapping_mul(p.z as i32 as u32))
            .wrapping_add(1013u32.wrapping_mul(seed as u32));
        n = (n >> 13) ^ n;
        n.wrapping_mul(
            n.wrapping_mul(n)
                .wrapping_mul(60493)
                .wrapping_add(19990303),
        )
        .wrapping_add(1376312589)
    }

    /// Upstream Mapgen::findGroundLevel. Returns -MAX_MAP_GENERATION_LIMIT if
    /// not found.
    pub fn find_ground_level(vm: &MMVManip, ndef: &NodeDefManager, p2d: V3s16, ymin: i16, ymax: i16) -> i16 {
        let em = vm.m_area.get_extent();
        let mut i = vm.m_area.index(p2d.x, ymax, p2d.z) as u32;
        let mut y = ymax;
        while y >= ymin {
            let n = vm.m_data[i as usize];
            if ndef.get(n.get_content()).walkable {
                break;
            }
            VoxelArea::add_y(em, &mut i, -1);
            y -= 1;
        }
        if y >= ymin { y } else { -MAX_MAP_GENERATION_LIMIT }
    }

    /// Upstream Mapgen::updateHeightmap.
    pub fn update_heightmap(&mut self, vm: &MMVManip, ndef: &NodeDefManager, nmin: V3s16, nmax: V3s16) {
        let mut index = 0usize;
        for z in nmin.z..=nmax.z {
            for x in nmin.x..=nmax.x {
                self.heightmap[index] = Self::find_ground_level(vm, ndef, V3s16::new(x, 0, z), nmin.y, nmax.y);
                index += 1;
            }
        }
    }

    /// Upstream Mapgen::isLiquidHorizontallyFlowable.
    fn is_liquid_horizontally_flowable(vm: &MMVManip, ndef: &NodeDefManager, vi: u32, em: crate::irr_math::V3s32) -> bool {
        let check = |vi: u32| -> bool {
            let c = vm.m_data[vi as usize].get_content();
            if c != CONTENT_IGNORE {
                let cf = ndef.get(c);
                cf.floodable && !cf.is_liquid()
            } else {
                false
            }
        };
        let mut v = vi;
        VoxelArea::add_x(em, &mut v, -1);
        if check(v) { return true; }
        v = vi;
        VoxelArea::add_x(em, &mut v, 1);
        if check(v) { return true; }
        v = vi;
        VoxelArea::add_z(em, &mut v, -1);
        if check(v) { return true; }
        v = vi;
        VoxelArea::add_z(em, &mut v, 1);
        if check(v) { return true; }
        false
    }

    /// Upstream Mapgen::updateLiquid.
    pub fn update_liquid(
        vm: &MMVManip,
        ndef: &NodeDefManager,
        trans_liquid: &mut UniqueQueue<V3s16>,
        nmin: V3s16,
        nmax: V3s16,
    ) {
        let em = vm.m_area.get_extent();

        let mut isignored = true;
        let mut isliquid = false;
        let mut was_n: ContentT = CONTENT_IGNORE;

        for z in (nmin.z + 1)..=(nmax.z - 1) {
            for x in (nmin.x + 1)..=(nmax.x - 1) {
                let mut wasignored = true;
                let mut wasliquid = false;
                let mut waschecked = false;
                let mut waspushed = false;

                let mut vi = vm.m_area.index(x, nmax.y, z) as u32;
                let mut y = nmax.y;
                while y >= nmin.y {
                    let is_n = vm.m_data[vi as usize].get_content();
                    if is_n != was_n {
                        isignored = is_n == CONTENT_IGNORE;
                        isliquid = ndef.get(is_n).is_liquid();
                    }

                    if isignored || wasignored || isliquid == wasliquid {
                        // Neither topmost node of liquid column nor topmost node below column
                        waschecked = false;
                        waspushed = false;
                    } else if isliquid {
                        // This is the topmost node in the column
                        let mut ispushed = false;
                        if Self::is_liquid_horizontally_flowable(vm, ndef, vi, em) {
                            trans_liquid.push_back(V3s16::new(x, y, z));
                            ispushed = true;
                        }
                        waschecked = true;
                        waspushed = ispushed;
                    } else {
                        // This is the topmost node below a liquid column
                        let mut vi_above = vi;
                        VoxelArea::add_y(em, &mut vi_above, 1);
                        if !waspushed
                            && (ndef.get(vm.m_data[vi as usize].get_content()).floodable
                                || (!waschecked
                                    && Self::is_liquid_horizontally_flowable(vm, ndef, vi_above, em)))
                        {
                            // Push back the lowest node in the column which is one
                            // node above this one
                            trans_liquid.push_back(V3s16::new(x, y + 1, z));
                        }
                    }

                    was_n = is_n;
                    wasliquid = isliquid;
                    wasignored = isignored;
                    VoxelArea::add_y(em, &mut vi, -1);
                    y -= 1;
                }
            }
        }
    }

    /// Upstream Mapgen::setLighting.
    pub fn set_lighting(vm: &mut MMVManip, light: u8, nmin: V3s16, nmax: V3s16) {
        for z in nmin.z..=nmax.z {
            for y in nmin.y..=nmax.y {
                let mut i = vm.m_area.index(nmin.x, y, z) as usize;
                for _x in nmin.x..=nmax.x {
                    vm.m_data[i].param1 = light;
                    i += 1;
                }
            }
        }
    }

    /// Upstream Mapgen::lightSpread.
    fn light_spread(
        vm: &mut MMVManip,
        ndef: &NodeDefManager,
        a: &VoxelArea,
        queue: &mut VecDeque<(V3s16, u8)>,
        p: V3s16,
        light: u8,
    ) {
        if light <= 1 || !a.contains(p) {
            return;
        }

        let vi = vm.m_area.index_p(p) as usize;
        let n = &mut vm.m_data[vi];

        // Decay light in each of the banks separately
        let mut light_day = light & 0x0F;
        if light_day > 0 {
            light_day -= 0x01;
        }
        let mut light_night = light & 0xF0;
        if light_night > 0 {
            light_night -= 0x10;
        }

        // Bail out only if we have no more light from either bank to propagate,
        // or we hit a solid block that light cannot pass through.
        let nf = ndef.get_lighting_flags(n.get_content());
        if (light_day <= (n.param1 & 0x0F) && light_night <= (n.param1 & 0xF0))
            || !nf.light_propagates
        {
            return;
        }

        let new_light = std::cmp::max(light_day, n.param1 & 0x0F)
            | std::cmp::max(light_night, n.param1 & 0xF0);
        n.param1 = new_light;

        queue.push_back((p, new_light));
    }

    /// Upstream Mapgen::propagateSunlight.
    pub fn propagate_sunlight(vm: &mut MMVManip, ndef: &NodeDefManager, nmin: V3s16, nmax: V3s16, water_level: i16, propagate_shadow: bool) {
        let em = vm.m_area.get_extent();
        let block_is_underground = water_level >= nmax.y;

        for z in nmin.z..=nmax.z {
            for x in nmin.x..=nmax.x {
                // see if we can get a light value from the overtop
                let mut i = vm.m_area.index(x, nmax.y + 1, z) as u32;
                let above_c = vm.m_data[i as usize].get_content();
                if above_c == CONTENT_IGNORE {
                    if block_is_underground {
                        continue;
                    }
                } else if (vm.m_data[i as usize].param1 & 0x0F) != LIGHT_SUN && propagate_shadow {
                    continue;
                }
                VoxelArea::add_y(em, &mut i, -1);

                let mut y = nmax.y;
                while y >= nmin.y {
                    let n = &mut vm.m_data[i as usize];
                    if !ndef.get_lighting_flags(n.get_content()).sunlight_propagates {
                        break;
                    }
                    n.param1 = LIGHT_SUN;
                    VoxelArea::add_y(em, &mut i, -1);
                    y -= 1;
                }
            }
        }
    }

    /// Upstream Mapgen::spreadLight.
    pub fn spread_light(vm: &mut MMVManip, ndef: &NodeDefManager, nmin: V3s16, nmax: V3s16) {
        let mut queue: VecDeque<(V3s16, u8)> = VecDeque::new();
        let a = VoxelArea::new(nmin, nmax);
        let g_6dirs: [V3s16; 6] = [
            V3s16::new(0, 0, 1),
            V3s16::new(0, 1, 0),
            V3s16::new(1, 0, 0),
            V3s16::new(0, 0, -1),
            V3s16::new(0, -1, 0),
            V3s16::new(-1, 0, 0),
        ];

        for z in nmin.z..=nmax.z {
            for y in nmin.y..=nmax.y {
                let mut i = vm.m_area.index(nmin.x, y, z) as usize;
                for x in nmin.x..=nmax.x {
                    let c = vm.m_data[i].get_content();
                    if c != CONTENT_IGNORE {
                        let cf = ndef.get_lighting_flags(c);
                        if cf.light_propagates {
                            let light_produced = cf.light_source;
                            if light_produced != 0 {
                                vm.m_data[i].param1 = light_produced | (light_produced << 4);
                            }

                            let light = vm.m_data[i].param1;
                            if light != 0 {
                                let p = V3s16::new(x, y, z);
                                // spread to all 6 neighbor nodes
                                for dir in g_6dirs {
                                    Self::light_spread(vm, ndef, &a, &mut queue, p + dir, light);
                                }
                            }
                        }
                    }
                    i += 1;
                }
            }
        }

        while let Some((p, light)) = queue.pop_front() {
            for dir in g_6dirs {
                Self::light_spread(vm, ndef, &a, &mut queue, p + dir, light);
            }
        }
    }

    /// Upstream Mapgen::calcLighting.
    pub fn calc_lighting(
        vm: &mut MMVManip,
        ndef: &NodeDefManager,
        water_level: i16,
        nmin: V3s16,
        nmax: V3s16,
        full_nmin: V3s16,
        full_nmax: V3s16,
        propagate_shadow: bool,
    ) {
        Self::propagate_sunlight(vm, ndef, nmin, nmax, water_level, propagate_shadow);
        Self::spread_light(vm, ndef, full_nmin, full_nmax);
    }
}

/// Upstream LIGHT_SUN (light.h).
pub const LIGHT_SUN: u8 = 15;

/// Upstream BlockMakeData, reduced to what makeChunk consumes in this slice.
pub struct BlockMakeData<'a> {
    pub vmanip: &'a mut MMVManip,
    pub nodedef: &'a NodeDefManager,
    pub blockpos_min: V3s16,
    pub blockpos_max: V3s16,
    pub transforming_liquid: UniqueQueue<V3s16>,
}

impl<'a> BlockMakeData<'a> {
    pub fn new(vmanip: &'a mut MMVManip, nodedef: &'a NodeDefManager, blockpos_min: V3s16, blockpos_max: V3s16) -> Self {
        BlockMakeData {
            vmanip,
            nodedef,
            blockpos_min,
            blockpos_max,
            transforming_liquid: UniqueQueue::new(),
        }
    }
}

/// Upstream makeChunk pre/post: derive node_min/node_max/full_node_* from
/// block positions (mapgen_v7.cpp makeChunk).
pub fn chunk_bounds(blockpos_min: V3s16, blockpos_max: V3s16) -> (V3s16, V3s16, V3s16, V3s16) {
    let bs = MAP_BLOCKSIZE;
    let node_min = V3s16::new(
        blockpos_min.x * bs,
        blockpos_min.y * bs,
        blockpos_min.z * bs,
    );
    let node_max = V3s16::new(
        (blockpos_max.x + 1) * bs - 1,
        (blockpos_max.y + 1) * bs - 1,
        (blockpos_max.z + 1) * bs - 1,
    );
    let full_node_min = V3s16::new(
        (blockpos_min.x - 1) * bs,
        (blockpos_min.y - 1) * bs,
        (blockpos_min.z - 1) * bs,
    );
    let full_node_max = V3s16::new(
        (blockpos_max.x + 2) * bs - 1,
        (blockpos_max.y + 2) * bs - 1,
        (blockpos_max.z + 2) * bs - 1,
    );
    (node_min, node_max, full_node_min, full_node_max)
}

/// A trivially registered node used in tests and default mapgen setups:
/// registers `name` with plain solid-node features (upstream
/// ContentFeatures defaults for a stone-like node).
pub fn register_solid_node(ndef: &mut NodeDefManager, name: &str) -> ContentT {
    let mut f = crate::nodedef::ContentFeatures::new();
    f.name = name.to_string();
    f.drawtype = crate::nodedef::NodeDrawType::Normal;
    f.walkable = true;
    f.is_ground_content = true;
    f.sunlight_propagates = false;
    ndef.set(name, f)
}

pub fn register_liquid_node(ndef: &mut NodeDefManager, name: &str) -> ContentT {
    let mut f = crate::nodedef::ContentFeatures::new();
    f.name = name.to_string();
    f.drawtype = crate::nodedef::NodeDrawType::Liquid;
    f.liquid_type = crate::nodedef::LIQUID_SOURCE;
    f.liquid_viscosity = 1;
    f.is_ground_content = false;
    f.walkable = false;
    ndef.set(name, f)
}

pub fn register_air_node(ndef: &mut NodeDefManager, name: &str) -> ContentT {
    let mut f = crate::nodedef::ContentFeatures::new();
    f.name = name.to_string();
    f.drawtype = crate::nodedef::NodeDrawType::Airlike;
    f.walkable = false;
    f.sunlight_propagates = true;
    f.light_propagates = true;
    f.pointable = crate::pointabilities::PointabilityType::Pointable;
    ndef.set(name, f)
}

/// Builds a NodeDefManager with the mapgen alias nodes registered in the
/// upstream order for tests (mapgen_stone gets content id 0 — the upstream
/// NodeDefManager assigns the first registered id as 0; the mapgen code
/// always looks nodes up by name, so this is invisible there, but tests
/// compare against `v7.c_stone`).
pub fn make_test_nodedef() -> NodeDefManager {
    let mut ndef = NodeDefManager::new();
    register_solid_node(&mut ndef, "mapgen_stone");
    register_liquid_node(&mut ndef, "mapgen_water_source");
    register_liquid_node(&mut ndef, "mapgen_river_water_source");
    register_liquid_node(&mut ndef, "mapgen_lava_source");
    register_solid_node(&mut ndef, "mapgen_cobble");
    register_air_node(&mut ndef, "air");
    ndef
}

/// Wraps `vm` in a filled area covering `min..max` with CONTENT_IGNORE nodes,
/// like an emerge-prepared MMVManip (VoxelManipulator::add_area allocates
/// nodes as CONTENT_IGNORE-filled; add_area + explicit fill mirrors
/// MMVManip::initialise).
pub fn init_vmanip(vm: &mut MMVManip, min: V3s16, max: V3s16) {
    vm.add_area(VoxelArea::new(min, max));
    // add_area leaves new nodes as CONTENT_IGNORE with NO_DATA flag cleared
    // for the stored area; ensure all cells hold CONTENT_IGNORE nodes like
    // upstream MMVManip::initialise (which copies ignore nodes).
    let vol = vm.m_area.get_volume() as usize;
    // MMVManip::add_area fills with MapNode::default(); upstream MMVManip
    // emerging leaves nodes as CONTENT_IGNORE, so force the fill here.
    vm.m_data.clear();
    vm.m_data.resize(vol, MapNode::from_content(CONTENT_IGNORE));
    vm.m_flags.clear();
    vm.m_flags.resize(vol, 0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_block_seed2_matches_upstream_formula() {
        // Hand-computed from the upstream formula for a small input.
        let p = V3s16::new(1, 2, 3);
        let seed = 42i32;
        let mut n = 1619u32.wrapping_mul(1)
            .wrapping_add(31337u32.wrapping_mul(2))
            .wrapping_add(52591u32.wrapping_mul(3))
            .wrapping_add(1013u32.wrapping_mul(42));
        n = (n >> 13) ^ n;
        let expect = n
            .wrapping_mul(n.wrapping_mul(n).wrapping_mul(60493).wrapping_add(19990303))
            .wrapping_add(1376312589);
        assert_eq!(MapgenBase::get_block_seed2(p, seed), expect);
    }

    #[test]
    fn test_unique_queue() {
        let mut q: UniqueQueue<i32> = UniqueQueue::new();
        q.push_back(1);
        q.push_back(2);
        q.push_back(1);
        assert_eq!(q.len(), 2);
        assert_eq!(q.pop_front(), Some(1));
        assert_eq!(q.pop_front(), Some(2));
        assert!(q.is_empty());
    }

    #[test]
    fn test_chunk_bounds() {
        let (nmin, nmax, fmin, fmax) =
            chunk_bounds(V3s16::new(-5, -2, 0), V3s16::new(-5, -2, 0));
        assert_eq!(nmin, V3s16::new(-80, -32, 0));
        assert_eq!(nmax, V3s16::new(-65, -17, 15));
        assert_eq!(fmin, V3s16::new(-96, -48, -16));
        assert_eq!(fmax, V3s16::new(-49, -1, 31));
    }

    #[test]
    fn test_params_roundtrip() {
        let mut p = MapgenParams::default();
        p.seed = 12345;
        p.water_level = -3;
        p.flags = MG_BIOMES | MG_CAVES;
        let mut s = luanti_util::settings::Settings::new("");
        p.write_params(&mut s);
        let mut q = MapgenParams::default();
        q.read_params(&s);
        assert_eq!(q.seed, 12345);
        assert_eq!(q.water_level, -3);
        assert_eq!(q.flags, MG_BIOMES | MG_CAVES);
    }
}
