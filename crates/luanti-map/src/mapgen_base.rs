// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2010-2020 celeron55, Perttu Ahola <celeron55@gmail.com>
// Copyright (C) 2015-2020 paramat
// Copyright (C) 2013-2016 kwolekr, Ryan Kwolek <kwolekr@minetest.net>
//
// Port of the remaining parts of src/mapgen/mapgen.{h,cpp} that the
// `crate::mapgen` base slice does not carry: MapgenParams (full, with
// mgtype/spflags and u64 seed), the MapgenType registry, spflag machinery,
// blockseed derivation, the filtered GenerateNotifier, `get_mapgen_edges`
// and `MmVManip` (src/map.{h,cpp}). Lives beside `mapgen` because
// `mapgen.rs`/`mapgen/` is owned by the V7 wave.

use std::collections::{BTreeSet, HashMap, VecDeque};

use luanti_util::noise::FlagDesc;
use luanti_util::numeric::{myrand_bytes, myrand_range_i, rangelim, MAP_BLOCKSIZE};
use luanti_util::settings::Settings;
use luanti_util::string::{is_number, read_seed};

use luanti_util::vector::V3f as UtilV3f;

use crate::irr_math::{V2, V3s16, V3s32};

pub type V2s16 = V2<i16>;
use crate::light::LIGHT_SUN;
pub use crate::mapblock::get_node_block_pos;
use crate::mapblock::MAX_MAP_GENERATION_LIMIT;
use crate::mapnode::{CONTENT_AIR, CONTENT_IGNORE};
use crate::nodedef::NodeDefManager;
use crate::voxel::{VoxelArea, VoxelManipulator, VOXELFLAG_NO_DATA};

pub const MAPGEN_DEFAULT: MapgenType = MapgenType::V7;
pub const MAPGEN_DEFAULT_NAME: &str = "v7";

/////////////////// Mapgen flags
pub const MG_CAVES: u32 = 0x02;
pub const MG_DUNGEONS: u32 = 0x04;
pub const MG_LIGHT: u32 = 0x10;
pub const MG_DECORATIONS: u32 = 0x20;
pub const MG_BIOMES: u32 = 0x40;
pub const MG_ORES: u32 = 0x80;

pub type BiomeT = u16;

pub const FLAGDESC_MAPGEN: &[FlagDesc] = &[
    FlagDesc { name: "caves", flag: MG_CAVES },
    FlagDesc { name: "dungeons", flag: MG_DUNGEONS },
    FlagDesc { name: "light", flag: MG_LIGHT },
    FlagDesc { name: "decorations", flag: MG_DECORATIONS },
    FlagDesc { name: "biomes", flag: MG_BIOMES },
    FlagDesc { name: "ores", flag: MG_ORES },
];

pub const FLAGDESC_GENNOTIFY: &[FlagDesc] = &[
    FlagDesc { name: "dungeon", flag: 1 << GenNotifyType::Dungeon as u32 },
    FlagDesc { name: "temple", flag: 1 << GenNotifyType::Temple as u32 },
    FlagDesc { name: "cave_begin", flag: 1 << GenNotifyType::CaveBegin as u32 },
    FlagDesc { name: "cave_end", flag: 1 << GenNotifyType::CaveEnd as u32 },
    FlagDesc { name: "large_cave_begin", flag: 1 << GenNotifyType::LargeCaveBegin as u32 },
    FlagDesc { name: "large_cave_end", flag: 1 << GenNotifyType::LargeCaveEnd as u32 },
    FlagDesc { name: "decoration", flag: 1 << GenNotifyType::Decoration as u32 },
    FlagDesc { name: "custom", flag: 1 << GenNotifyType::Custom as u32 },
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum MapgenType {
    V7 = 0,
    Valleys,
    Carpathian,
    V5,
    Flat,
    Fractal,
    Singlenode,
    V6,
    Invalid,
}

/// `g_reg_mapgens`: order defines mainmenu appearance and must match
/// `MapgenType`.
pub const G_REG_MAPGENS: &[(&str, bool)] = &[
    ("v7", true),
    ("valleys", true),
    ("carpathian", true),
    ("v5", true),
    ("flat", true),
    ("fractal", true),
    ("singlenode", true),
    ("v6", true),
];

impl MapgenType {
    pub fn from_index(i: usize) -> MapgenType {
        match i {
            0 => MapgenType::V7,
            1 => MapgenType::Valleys,
            2 => MapgenType::Carpathian,
            3 => MapgenType::V5,
            4 => MapgenType::Flat,
            5 => MapgenType::Fractal,
            6 => MapgenType::Singlenode,
            7 => MapgenType::V6,
            _ => MapgenType::Invalid,
        }
    }

    /// `Mapgen::getMapgenType`
    pub fn from_name(mgname: &str) -> MapgenType {
        for (i, (name, _)) in G_REG_MAPGENS.iter().enumerate() {
            if mgname == *name {
                return MapgenType::from_index(i);
            }
        }
        MapgenType::Invalid
    }

    /// `Mapgen::getMapgenName`
    pub fn name(self) -> &'static str {
        match self {
            MapgenType::Invalid => "invalid",
            other => G_REG_MAPGENS[other as usize].0,
        }
    }

    pub fn is_user_visible(self) -> bool {
        match self {
            MapgenType::Invalid => false,
            other => G_REG_MAPGENS[other as usize].1,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum GenNotifyType {
    Dungeon = 0,
    Temple,
    CaveBegin,
    CaveEnd,
    LargeCaveBegin,
    LargeCaveEnd,
    Decoration,
    /// user-defined data
    Custom,
}

pub type GenNotifyEventMap = HashMap<String, Vec<V3s16>>;

#[derive(Debug, Clone, Copy)]
pub struct GenNotifyEvent {
    pub gen_notify_type: GenNotifyType,
    pub pos: V3s16,
    /// for GENNOTIFY_DECORATION
    pub id: u32,
}

/// `GenerateNotifier`
#[derive(Default)]
pub struct GenerateNotifier {
    notify_on: u32,
    notify_on_deco_ids: Option<BTreeSet<u32>>,
    notify_on_custom: Option<BTreeSet<String>>,
    notify_events: Vec<GenNotifyEvent>,
    notify_custom: HashMap<String, String>,
}

impl GenerateNotifier {
    /// Use only for temporary notifiers with no map generation!
    pub fn new() -> Self {
        Self::default()
    }

    /// normal constructor
    pub fn with_config(
        notify_on: u32,
        notify_on_deco_ids: &BTreeSet<u32>,
        notify_on_custom: &BTreeSet<String>,
    ) -> Self {
        GenerateNotifier {
            notify_on,
            notify_on_deco_ids: Some(notify_on_deco_ids.clone()),
            notify_on_custom: Some(notify_on_custom.clone()),
            notify_events: Vec::new(),
            notify_custom: HashMap::new(),
        }
    }

    #[inline]
    fn should_notify_on(&self, gen_notify_type: GenNotifyType) -> bool {
        self.notify_on & (1 << gen_notify_type as u32) != 0
    }

    pub fn add_event(&mut self, gen_notify_type: GenNotifyType, pos: V3s16) -> bool {
        debug_assert!(
            gen_notify_type != GenNotifyType::Decoration
                && gen_notify_type != GenNotifyType::Custom
        );
        if !self.should_notify_on(gen_notify_type) {
            return false;
        }
        self.notify_events.push(GenNotifyEvent {
            gen_notify_type,
            pos,
            id: 0,
        });
        true
    }

    pub fn add_decoration_event(&mut self, pos: V3s16, id: u32) -> bool {
        if !self.should_notify_on(GenNotifyType::Decoration) {
            return false;
        }
        // check if data relating to this decoration was requested
        let deco_ids = match &self.notify_on_deco_ids {
            Some(set) => set,
            None => return false,
        };
        if !deco_ids.contains(&id) {
            return false;
        }
        self.notify_events.push(GenNotifyEvent {
            gen_notify_type: GenNotifyType::Decoration,
            pos,
            id,
        });
        true
    }

    pub fn set_custom(&mut self, key: &str, value: &str) -> bool {
        if !self.should_notify_on(GenNotifyType::Custom) {
            return false;
        }
        // check if this key was requested to be saved
        let custom = match &self.notify_on_custom {
            Some(set) => set,
            None => return false,
        };
        if !custom.contains(key) {
            return false;
        }
        self.notify_custom.insert(key.to_string(), value.to_string());
        true
    }

    pub fn get_events(&self, event_map: &mut GenNotifyEventMap) {
        for gn in &self.notify_events {
            debug_assert!(gn.gen_notify_type != GenNotifyType::Custom);

            let name = if gn.gen_notify_type == GenNotifyType::Decoration {
                format!("decoration#{}", gn.id)
            } else {
                FLAGDESC_GENNOTIFY[gn.gen_notify_type as usize].name.to_string()
            };
            event_map.entry(name).or_default().push(gn.pos);
        }
    }

    pub fn get_custom_data(&self) -> &HashMap<String, String> {
        &self.notify_custom
    }

    pub fn clear_events(&mut self) {
        self.notify_events.clear();
        self.notify_custom.clear();
    }
}

/// `MapgenParams`
#[derive(Debug, Clone)]
pub struct MapgenParams {
    pub mgtype: MapgenType,
    pub chunksize: V3s16,
    pub seed: u64,
    pub water_level: i16,
    pub mapgen_limit: i16,
    /// Flags set in read_params
    pub flags: u32,
    pub spflags: u32,
}

impl Default for MapgenParams {
    fn default() -> Self {
        MapgenParams {
            mgtype: MAPGEN_DEFAULT,
            chunksize: V3s16::new(5, 5, 5),
            seed: 0,
            water_level: 1,
            mapgen_limit: MAX_MAP_GENERATION_LIMIT as i16,
            flags: 0,
            spflags: 0,
        }
    }
}

/// Mostly arbitrary limit
pub const MAX_CHUNK_VOLUME: u32 = 2000;

impl MapgenParams {
    /// `MapgenParams::readParams`
    pub fn read_params(&mut self, settings: &Settings) {
        if let Some(seed_str) = settings.get_no_ex("seed") {
            if !seed_str.is_empty() {
                self.seed = read_seed(&seed_str);
            } else {
                let mut bytes = [0u8; 8];
                myrand_bytes(&mut bytes);
                self.seed = u64::from_le_bytes(bytes);
            }
        }

        if let Some(mg_name) = settings.get_no_ex("mg_name") {
            let t = MapgenType::from_name(&mg_name);
            self.mgtype = if t == MapgenType::Invalid {
                MAPGEN_DEFAULT
            } else {
                t
            };
        }

        if let Some(v) = settings.get_s16_no_ex("water_level") {
            self.water_level = v;
        }
        if let Some(v) = settings.get_s16_no_ex("mapgen_limit") {
            self.mapgen_limit = v;
        }
        if let Some(v) = settings.get_flag_str_no_ex("mg_flags", Some(FLAGDESC_MAPGEN)) {
            self.flags = v;
        }

        let chunksize_str = settings.get_no_ex("chunksize").unwrap_or_default();
        if is_number(&chunksize_str) {
            let cs = luanti_util::string::stoi64(&chunksize_str).clamp(1, 999) as i16;
            self.chunksize = V3s16::new(cs, cs, cs);
        } else if let Some(Some(tmp)) = settings.get_v3f_no_ex("chunksize") {
            self.chunksize = V3s16::new(
                rangelim(tmp.x, 1.0, 999.0) as i16,
                rangelim(tmp.y, 1.0, 999.0) as i16,
                rangelim(tmp.z, 1.0, 999.0) as i16,
            );
        } else if !chunksize_str.is_empty() {
            eprintln!("MapgenParams: invalid chunksize \"{}\"", chunksize_str);
        }
        // Finally check the volume limit
        let volume =
            (self.chunksize.x as u32) * (self.chunksize.y as u32) * (self.chunksize.z as u32);
        if volume > MAX_CHUNK_VOLUME {
            eprintln!(
                "MapgenParams: chunksize ({}, {}, {}) is too big (volume > {}), \
                 falling back to the default.",
                self.chunksize.x, self.chunksize.y, self.chunksize.z, MAX_CHUNK_VOLUME
            );
            self.chunksize = V3s16::new(5, 5, 5);
        }
    }

    /// `MapgenParams::writeParams`
    pub fn write_params(&self, settings: &mut Settings) {
        settings.set("mg_name", self.mgtype.name());
        settings.set_u64("seed", self.seed);
        settings.set_s16("water_level", self.water_level);
        settings.set_s16("mapgen_limit", self.mapgen_limit);
        settings.set_flag_str("mg_flags", self.flags, Some(FLAGDESC_MAPGEN), self.flags);

        // Write as number if cubic, for backwards-compatibility
        if self.chunksize.x == self.chunksize.y && self.chunksize.y == self.chunksize.z {
            settings.set_s16("chunksize", self.chunksize.x);
        } else {
            settings.set_v3f(
                "chunksize",
                UtilV3f::new(
                    self.chunksize.x as f32,
                    self.chunksize.y as f32,
                    self.chunksize.z as f32,
                ),
            );
        }
    }

    /// `MapgenParams::getSpawnRangeMax`
    pub fn get_spawn_range_max(&self) -> i32 {
        let (emin, emax) = get_mapgen_edges(self.mapgen_limit, self.chunksize);
        let min_xz = emin.x.max(emin.z);
        let max_xz = emax.x.min(emax.z);
        (-i32::from(min_xz)).min(i32::from(max_xz))
    }
}

/// `get_mapgen_edges`: Calculate exact edges of the outermost mapchunks that
/// are within the set mapgen_limit. Returns the minimum and maximum edges in
/// nodes in that order.
pub fn get_mapgen_edges(mapgen_limit: i16, chunksize: V3s16) -> (V3s16, V3s16) {
    // Effective mapgen limit, in blocks
    // Uses same calculation as ServerMap::blockpos_over_mapgen_limit(v3s16 p)
    let mapgen_limit_b =
        (rangelim(i32::from(mapgen_limit), 0, i32::from(MAX_MAP_GENERATION_LIMIT))
            / i32::from(MAP_BLOCKSIZE)) as i16;
    // Effective mapgen limits, in nodes
    let mapgen_limit_min = -mapgen_limit_b * MAP_BLOCKSIZE;
    let mapgen_limit_max = (mapgen_limit_b + 1) * MAP_BLOCKSIZE - 1;

    let calculate = |cs: i16| -> (i16, i16) {
        // Central chunk offset, in blocks
        let ccoff_b = -cs / 2;
        // Chunksize, in nodes
        let csize_n = cs * MAP_BLOCKSIZE;
        // Minp/maxp of central chunk, in nodes
        let ccmin = ccoff_b * MAP_BLOCKSIZE;
        let ccmax = ccmin + csize_n - 1;
        // Fullminp/fullmaxp of central chunk, in nodes
        let ccfmin = ccmin - MAP_BLOCKSIZE;
        let ccfmax = ccmax + MAP_BLOCKSIZE;
        // Number of complete chunks from central chunk fullminp/fullmaxp
        // to effective mapgen limits.
        let numcmin = (((ccfmin - mapgen_limit_min) as i32) / i32::from(csize_n)).max(0) as i16;
        let numcmax = (((mapgen_limit_max - ccfmax) as i32) / i32::from(csize_n)).max(0) as i16;
        (ccmin - numcmin * csize_n, ccmax + numcmax * csize_n)
    };

    // Mapgen edges, in nodes
    let (emin_x, emax_x) = calculate(chunksize.x);
    let (emin_y, emax_y) = calculate(chunksize.y);
    let (emin_z, emax_z) = calculate(chunksize.z);
    (
        V3s16::new(emin_x, emin_y, emin_z),
        V3s16::new(emax_x, emax_y, emax_z),
    )
}

/// `EmergeManager::getContainingChunk` (src/emerge.cpp): returns the block
/// position of the mapchunk containing the given block position.
pub fn get_containing_chunk(blockpos: V3s16, chunksize: V3s16) -> V3s16 {
    let chunk_offset = V3s16::new(-chunksize.x / 2, -chunksize.y / 2, -chunksize.z / 2);
    let shifted = V3s16::new(
        blockpos.x - chunk_offset.x,
        blockpos.y - chunk_offset.y,
        blockpos.z - chunk_offset.z,
    );
    let cx = luanti_util::numeric::get_container_pos_s16(shifted.x, chunksize.x);
    let cy = luanti_util::numeric::get_container_pos_s16(shifted.y, chunksize.y);
    let cz = luanti_util::numeric::get_container_pos_s16(shifted.z, chunksize.z);
    V3s16::new(
        cx * chunksize.x + chunk_offset.x,
        cy * chunksize.y + chunk_offset.y,
        cz * chunksize.z + chunk_offset.z,
    )
}

/*
    Generic interface for map generators. All mapgens must implement this.

    Upstream stores the active VoxelManipulator inside the Mapgen object; here
    the vmanip is passed to the methods that need it.
*/
#[derive(Default)]
pub struct Mapgen {
    /// Seed used for noises (truncated from the map seed)
    pub seed: i32,
    pub water_level: i32,
    pub mapgen_limit: i32,
    pub flags: u32,
    pub generating: bool,
    pub id: i32,

    pub ndef: Option<&'static NodeDefManager>,

    /// Chunk-specific seed used to place ores and decorations
    pub blockseed: u32,
    pub heightmap: Option<Vec<i16>>,
    /// Chunk size in nodes
    pub csize: V3s16,

    pub gennotify: GenerateNotifier,
}

impl Mapgen {
    /// `Mapgen::Mapgen(int mapgenid, MapgenParams *params)`
    pub fn from_params(
        mapgenid: i32,
        params: &MapgenParams,
        ndef: Option<&'static NodeDefManager>,
    ) -> Self {
        Mapgen {
            id: mapgenid,
            water_level: i32::from(params.water_level),
            mapgen_limit: i32::from(params.mapgen_limit),
            flags: params.flags,
            csize: V3s16::new(
                ((params.chunksize.x as i32) * i32::from(MAP_BLOCKSIZE)) as i16,
                ((params.chunksize.y as i32) * i32::from(MAP_BLOCKSIZE)) as i16,
                ((params.chunksize.z as i32) * i32::from(MAP_BLOCKSIZE)) as i16,
            ),
            /*
                We are losing half our entropy by doing this, but it is necessary to
                preserve reverse compatibility. If the top half of our current 64 bit
                seeds ever starts getting used, existing worlds will break due to a
                different hash outcome and no way to differentiate between versions.

                It's probably okay if this never gets fixed. 4.2 billion possibilities
                ought to be enough for anyone.
            */
            seed: params.seed as i32,
            ndef,
            gennotify: GenerateNotifier::new(),
            ..Default::default()
        }
    }

    pub fn ndef(&self) -> &NodeDefManager {
        match self.ndef {
            Some(n) => n,
            None => panic!("Mapgen: ndef not set"),
        }
    }

    /// `Mapgen::getBlockSeed`
    pub fn get_block_seed(p: V3s16, seed: i32) -> u32 {
        (seed as u32)
            .wrapping_add((i32::from(p.z)).wrapping_mul(38134234) as u32)
            .wrapping_add((i32::from(p.y)).wrapping_mul(42123) as u32)
            .wrapping_add((i32::from(p.x)).wrapping_mul(23) as u32)
    }

    /// `Mapgen::getBlockSeed2`
    pub fn get_block_seed_2(p: V3s16, seed: i32) -> u32 {
        // Multiply by unsigned number to avoid signed overflow (UB)
        let mut n = 1619u32
            .wrapping_mul(i32::from(p.x) as u32)
            .wrapping_add(31337u32.wrapping_mul(i32::from(p.y) as u32))
            .wrapping_add(52591u32.wrapping_mul(i32::from(p.z) as u32))
            .wrapping_add(1013u32.wrapping_mul(seed as u32));
        n = (n >> 13) ^ n;
        n.wrapping_mul(
            n.wrapping_mul(n)
                .wrapping_mul(60493)
                .wrapping_add(19990303),
        )
        .wrapping_add(1376312589)
    }

    /// Returns -MAX_MAP_GENERATION_LIMIT if not found
    pub fn find_ground_level(&self, vm: &VoxelManipulator, p2d: V2s16, ymin: i16, ymax: i16) -> i16 {
        let em = vm.m_area.get_extent();
        let mut i = vm.m_area.index(p2d.x, ymax, p2d.y) as u32;
        let ndef = self.ndef();
        let mut y = ymax;
        while y >= ymin {
            let n = &vm.m_data[i as usize];
            if ndef.get(n.get_content()).walkable {
                break;
            }
            VoxelArea::add_y(em, &mut i, -1);
            y -= 1;
        }
        if y >= ymin {
            y
        } else {
            -(MAX_MAP_GENERATION_LIMIT as i16)
        }
    }

    /// Returns -MAX_MAP_GENERATION_LIMIT if not found or if ground is found first
    pub fn find_liquid_surface(&self, vm: &VoxelManipulator, p2d: V2s16, ymin: i16, ymax: i16) -> i16 {
        let em = vm.m_area.get_extent();
        let mut i = vm.m_area.index(p2d.x, ymax, p2d.y) as u32;
        let ndef = self.ndef();
        let mut y = ymax;
        while y >= ymin {
            let c = vm.m_data[i as usize].get_content();
            if ndef.get(c).walkable {
                return -(MAX_MAP_GENERATION_LIMIT as i16);
            }
            if ndef.get(c).is_liquid() {
                break;
            }
            VoxelArea::add_y(em, &mut i, -1);
            y -= 1;
        }
        if y >= ymin {
            y
        } else {
            -(MAX_MAP_GENERATION_LIMIT as i16)
        }
    }

    pub fn update_heightmap(&mut self, vm: &VoxelManipulator, nmin: V3s16, nmax: V3s16) {
        if self.heightmap.is_none() {
            return;
        }

        let mut index = 0;
        for z in nmin.z..=nmax.z {
            for x in nmin.x..=nmax.x {
                let y = self.find_ground_level(vm, V2s16::new(x, z), nmin.y, nmax.y);
                self.heightmap.as_mut().unwrap_or_else(|| panic!("no heightmap"))[index] = y;
                index += 1;
            }
        }
    }

    pub fn get_surfaces(
        &self,
        vm: &VoxelManipulator,
        p2d: V2s16,
        ymin: i16,
        ymax: i16,
        floors: &mut Vec<i16>,
        ceilings: &mut Vec<i16>,
    ) {
        let em = vm.m_area.get_extent();
        let ndef = self.ndef();

        let mut vi = vm.m_area.index(p2d.x, ymax, p2d.y) as u32;
        let mn_max = vm.m_data[vi as usize];
        let mut walkable_above = ndef.get(mn_max.get_content()).walkable;
        VoxelArea::add_y(em, &mut vi, -1);

        let mut y = ymax - 1;
        while y >= ymin {
            let mn = vm.m_data[vi as usize];
            let is_walkable = ndef.get(mn.get_content()).walkable;

            if is_walkable && !walkable_above {
                floors.push(y);
            } else if !is_walkable && walkable_above {
                ceilings.push(y + 1);
            }

            VoxelArea::add_y(em, &mut vi, -1);
            walkable_above = is_walkable;
            y -= 1;
        }
    }

    /// `isLiquidHorizontallyFlowable`: checks whether there are floodable nodes
    /// without liquid beneath the node at index vi.
    #[inline]
    fn is_liquid_horizontally_flowable(&self, vm: &VoxelManipulator, vi: u32, em: V3s32) -> bool {
        let ndef = self.ndef();
        for (add, delta) in [
            (VoxelArea::add_x as fn(V3s32, &mut u32, i16), -1i16),
            (VoxelArea::add_x as fn(V3s32, &mut u32, i16), 1),
            (VoxelArea::add_z as fn(V3s32, &mut u32, i16), -1),
            (VoxelArea::add_z as fn(V3s32, &mut u32, i16), 1),
        ] {
            let mut i = vi;
            add(em, &mut i, delta);
            if vm.m_data[i as usize].get_content() != CONTENT_IGNORE {
                let c = ndef.get(vm.m_data[i as usize].get_content());
                if c.floodable && !c.is_liquid() {
                    return true;
                }
            }
        }
        false
    }

    /// `Mapgen::updateLiquid`
    pub fn update_liquid(
        &self,
        trans_liquid: &mut Vec<V3s16>,
        vm: &VoxelManipulator,
        nmin: V3s16,
        nmax: V3s16,
    ) {
        let em = vm.m_area.get_extent();
        let ndef = self.ndef();

        let mut isignored = false;
        let mut isliquid = false;
        let mut wasignored;
        let mut wasliquid;
        let mut waschecked;
        let mut waspushed;
        let mut was_n = CONTENT_IGNORE;

        for z in (nmin.z + 1)..=(nmax.z - 1) {
            for x in (nmin.x + 1)..=(nmax.x - 1) {
                wasignored = true;
                wasliquid = false;
                waschecked = false;
                waspushed = false;

                let mut vi = vm.m_area.index(x, nmax.y, z) as u32;
                let mut y = nmax.y;
                while y >= nmin.y {
                    let is_n = vm.m_data[vi as usize].get_content();
                    if is_n != was_n {
                        isignored = is_n == CONTENT_IGNORE;
                        isliquid = ndef.get(is_n).is_liquid();
                    }
                    // else: content unchanged, keep the previous cached values

                    if isignored || wasignored || isliquid == wasliquid {
                        // Neither topmost node of liquid column nor topmost node below column
                        waschecked = false;
                        waspushed = false;
                    } else if isliquid {
                        // This is the topmost node in the column
                        let mut ispushed = false;
                        if self.is_liquid_horizontally_flowable(vm, vi, em) {
                            trans_liquid.push(V3s16::new(x, y, z));
                            ispushed = true;
                        }
                        // Remember waschecked and waspushed to avoid repeated
                        // checks/pushes in case the column consists of only this node
                        waschecked = true;
                        waspushed = ispushed;
                    } else {
                        // This is the topmost node below a liquid column
                        let mut vi_above = vi;
                        VoxelArea::add_y(em, &mut vi_above, 1);
                        if !waspushed
                            && (ndef.get(vm.m_data[vi as usize].get_content()).floodable
                                || (!waschecked
                                    && self.is_liquid_horizontally_flowable(vm, vi_above, em)))
                        {
                            // Push back the lowest node in the column which is one
                            // node above this one
                            trans_liquid.push(V3s16::new(x, y + 1, z));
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

    /// Set light in entire area to fixed value. `light` contains both banks.
    pub fn set_lighting(&mut self, vm: &mut VoxelManipulator, light: u8, nmin: V3s16, nmax: V3s16) {
        let a = VoxelArea::new(nmin, nmax);
        for z in a.min_edge.z..=a.max_edge.z {
            for y in a.min_edge.y..=a.max_edge.y {
                let mut i = a.index(a.min_edge.x, y, z);
                for _x in a.min_edge.x..=a.max_edge.x {
                    vm.m_data[i as usize].param1 = light;
                    i += 1;
                }
            }
        }
    }

    /// Run all lighting calculations.
    pub fn calc_lighting(
        &mut self,
        vm: &mut VoxelManipulator,
        nmin: V3s16,
        nmax: V3s16,
        full_nmin: V3s16,
        full_nmax: V3s16,
        propagate_shadow: bool,
    ) {
        self.propagate_sunlight(vm, nmin, nmax, propagate_shadow);
        self.spread_light(vm, full_nmin, full_nmax);
    }

    /// Spread sunlight from the area above downwards.
    /// Note that affected nodes have their night bank cleared so you want to
    /// run a light spread afterwards.
    pub fn propagate_sunlight(
        &self,
        vm: &mut VoxelManipulator,
        nmin: V3s16,
        nmax: V3s16,
        propagate_shadow: bool,
    ) {
        let a = VoxelArea::new(nmin, nmax);
        let block_is_underground = i32::from(self.water_level as i16) >= i32::from(nmax.y);
        let em = vm.m_area.get_extent();
        let ndef = self.ndef();

        // NOTE: Direct access to the low 4 bits of param1 is okay here because,
        // by definition, sunlight will never be in the night lightbank.

        for z in a.min_edge.z..=a.max_edge.z {
            for x in a.min_edge.x..=a.max_edge.x {
                // see if we can get a light value from the overtop
                let mut i = vm.m_area.index(x, a.max_edge.y + 1, z) as u32;
                if vm.m_data[i as usize].get_content() == CONTENT_IGNORE {
                    if block_is_underground {
                        continue;
                    }
                } else if (vm.m_data[i as usize].param1 & 0x0F) != LIGHT_SUN && propagate_shadow {
                    continue;
                }
                VoxelArea::add_y(em, &mut i, -1);

                let mut y = a.max_edge.y;
                while y >= a.min_edge.y {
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

    /// Spread light in the given area. Artificial light is taken from nodedef,
    /// sunlight must already be set.
    pub fn spread_light(&mut self, vm: &mut VoxelManipulator, nmin: V3s16, nmax: V3s16) {
        let mut queue: VecDeque<(V3s16, u8)> = VecDeque::new();
        let a = VoxelArea::new(nmin, nmax);
        let ndef = self.ndef();

        for z in a.min_edge.z..=a.max_edge.z {
            for y in a.min_edge.y..=a.max_edge.y {
                let mut i = a.index(a.min_edge.x, y, z);
                for x in a.min_edge.x..=a.max_edge.x {
                    let n = &mut vm.m_data[i as usize];
                    if n.get_content() == CONTENT_IGNORE {
                        i += 1;
                        continue;
                    }

                    let cf = ndef.get_lighting_flags(n.get_content());
                    if !cf.light_propagates {
                        i += 1;
                        continue;
                    }

                    let light_produced = cf.light_source;
                    if light_produced != 0 {
                        n.param1 = light_produced | (light_produced << 4);
                    }

                    let light = vm.m_data[i as usize].param1;
                    if light != 0 {
                        let p = V3s16::new(x, y, z);
                        // spread to all 6 neighbor nodes
                        for dir in &crate::directiontables::G_6DIRS {
                            self.light_spread(vm, &a, &mut queue, p + *dir, light);
                        }
                    }
                    i += 1;
                }
            }
        }

        while let Some((pos, light)) = queue.pop_front() {
            // spread to all 6 neighbor nodes
            for dir in &crate::directiontables::G_6DIRS {
                self.light_spread(vm, &a, &mut queue, pos + *dir, light);
            }
        }
    }

    /// Spread light to the node at the given position, add to queue if changed.
    /// The given light value is diminished once.
    fn light_spread(
        &self,
        vm: &mut VoxelManipulator,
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

        let ndef = self.ndef();
        // Bail out only if we have no more light from either bank to propagate, or
        // we hit a solid block that light cannot pass through.
        if (light_day <= (n.param1 & 0x0F) && light_night <= (n.param1 & 0xF0))
            || !ndef.get_lighting_flags(n.get_content()).light_propagates
        {
            return;
        }

        // MYMAX still needed here because we only exit early if both banks have
        // nothing to propagate anymore.
        let new_light = light_day.max(n.param1 & 0x0F) | light_night.max(n.param1 & 0xF0);

        n.param1 = new_light;

        // add to queue
        queue.push_back((p, new_light));
    }

    /// `Mapgen::setDefaultSettings`
    pub fn set_default_settings(settings: &mut Settings) {
        settings.set_default_flags(
            "mg_flags",
            FLAGDESC_MAPGEN,
            MG_CAVES | MG_DUNGEONS | MG_LIGHT | MG_DECORATIONS | MG_BIOMES | MG_ORES,
        );
    }
}

/// `MMVManip` (src/map.h): a VoxelManipulator associated with a Map, able to
/// emerge blocks from the map and blit its contents back.
pub struct MmVManip {
    pub vm: VoxelManipulator,
    map: Option<std::rc::Rc<std::cell::RefCell<crate::map::Map>>>,
    pub m_is_dirty: bool,
}

impl Default for MmVManip {
    fn default() -> Self {
        MmVManip::new()
    }
}

impl MmVManip {
    /// Upstream protected ctor: a vmanip not associated with a map ("orphan").
    pub fn new() -> Self {
        MmVManip {
            vm: VoxelManipulator::new(),
            map: None,
            m_is_dirty: false,
        }
    }

    pub fn with_map(map: std::rc::Rc<std::cell::RefCell<crate::map::Map>>) -> Self {
        MmVManip {
            vm: VoxelManipulator::new(),
            map: Some(map),
            m_is_dirty: false,
        }
    }

    /// Reassociates a copied VManip to a map
    pub fn reparent(&mut self, map: std::rc::Rc<std::cell::RefCell<crate::map::Map>>) {
        self.map = Some(map);
    }

    /// Is it impossible to call initial_emerge / blit_back_all?
    pub fn is_orphan(&self) -> bool {
        self.map.is_none()
    }

    fn blockpos_over_max_limit(blockpos: V3s16) -> bool {
        let limit = i32::from(MAX_MAP_GENERATION_LIMIT) / i32::from(MAP_BLOCKSIZE);
        i32::from(blockpos.x.abs()) > limit
            || i32::from(blockpos.y.abs()) > limit
            || i32::from(blockpos.z.abs()) > limit
    }

    /// `MMVManip::initialEmerge`: loads the specified area from the map and
    /// *adds* it to the area already contained in the VManip.
    pub fn initial_emerge(
        &mut self,
        blockpos_min: V3s16,
        blockpos_max: V3s16,
        load_if_inexistent: bool,
    ) {
        let map = match &self.map {
            Some(m) => std::rc::Rc::clone(m),
            None => panic!("MMVManip::initialEmerge: no map"),
        };

        let bs = i16::try_from(MAP_BLOCKSIZE).unwrap_or_else(|_| panic!("MAP_BLOCKSIZE"));
        let block_area_nodes = VoxelArea::new(
            V3s16::new(
                blockpos_min.x * bs,
                blockpos_min.y * bs,
                blockpos_min.z * bs,
            ),
            V3s16::new(
                (blockpos_max.x + 1) * bs - 1,
                (blockpos_max.y + 1) * bs - 1,
                (blockpos_max.z + 1) * bs - 1,
            ),
        );

        let all_new = self.vm.m_area.has_empty_extent();
        let had_blocks = if !self.vm.m_area.intersect(block_area_nodes).has_empty_extent() {
            self.get_covered_blocks().unwrap_or_default()
        } else {
            HashMap::new()
        };

        self.vm.add_area(block_area_nodes);

        let mut map_ref = map.borrow_mut();
        for z in blockpos_min.z..=blockpos_max.z {
            for y in blockpos_min.y..=blockpos_max.y {
                for x in blockpos_min.x..=blockpos_max.x {
                    let p = V3s16::new(x, y, z);
                    // if this block was already in the vmanip and it has data, skip
                    if let Some(true) = had_blocks.get(&p) {
                        continue;
                    }

                    match map_ref.get_block_no_create_no_ex(p) {
                        Some(block) => {
                            block.copy_to(&mut self.vm);
                        }
                        None => {
                            if load_if_inexistent && !Self::blockpos_over_max_limit(p) {
                                if let Some(block) = map_ref.emerge_block(p, true) {
                                    block.copy_to(&mut self.vm);
                                }
                            } else {
                                // Mark area inexistent
                                let a = VoxelArea::new(
                                    V3s16::new(p.x * bs, p.y * bs, p.z * bs),
                                    V3s16::new(
                                        (p.x + 1) * bs - 1,
                                        (p.y + 1) * bs - 1,
                                        (p.z + 1) * bs - 1,
                                    ),
                                );
                                self.vm.set_flags(a, VOXELFLAG_NO_DATA);
                            }
                        }
                    }
                }
            }
        }

        if all_new {
            self.m_is_dirty = false;
        }
    }

    /// Uses the flags array to determine which blocks the VManip covers, and
    /// for which of them we have any data. Requires the VManip area to be
    /// block-aligned. Returns map of blockpos -> any data?
    pub fn get_covered_blocks(&self) -> Result<HashMap<V3s16, bool>, String> {
        let mut ret = HashMap::new();
        if self.vm.m_area.has_empty_extent() {
            return Ok(ret);
        }

        let bpmin = get_node_block_pos(self.vm.m_area.min_edge);
        let bpmax = get_node_block_pos(self.vm.m_area.max_edge);
        let bs = i16::try_from(MAP_BLOCKSIZE).unwrap_or_else(|_| panic!("MAP_BLOCKSIZE"));

        if V3s16::new(bpmin.x * bs, bpmin.y * bs, bpmin.z * bs) != self.vm.m_area.min_edge {
            return Err("MMVManip not block-aligned".to_string());
        }
        if V3s16::new(
            (bpmax.x + 1) * bs - 1,
            (bpmax.y + 1) * bs - 1,
            (bpmax.z + 1) * bs - 1,
        ) != self.vm.m_area.max_edge
        {
            return Err("MMVManip not block-aligned".to_string());
        }

        for z in bpmin.z..=bpmax.z {
            for y in bpmin.y..=bpmax.y {
                for x in bpmin.x..=bpmax.x {
                    let bp = V3s16::new(x, y, z);
                    let pmin = V3s16::new(x * bs, y * bs, z * bs);
                    let pmax = V3s16::new(pmin.x + bs - 1, pmin.y + bs - 1, pmin.z + bs - 1);
                    let mut any_data = false;
                    'outer: for zz in pmin.z..=pmax.z {
                        for yy in pmin.y..=pmax.y {
                            for xx in pmin.x..=pmax.x {
                                let idx = self.vm.m_area.index(xx, yy, zz) as usize;
                                if self.vm.m_flags[idx] & VOXELFLAG_NO_DATA == 0 {
                                    any_data = true;
                                    break 'outer;
                                }
                            }
                        }
                    }
                    ret.insert(bp, any_data);
                }
            }
        }
        Ok(ret)
    }

    /// Writes data in VManip back to the map. Blocks without any data in the
    /// VManip are skipped. Returns the positions of blocks written
    /// (upstream's `modified_blocks` output).
    pub fn blit_back_all(&self, overwrite_generated: bool) -> Vec<V3s16> {
        let mut modified_blocks = Vec::new();
        if self.vm.m_area.has_empty_extent() {
            return modified_blocks;
        }
        let map = match &self.map {
            Some(m) => std::rc::Rc::clone(m),
            None => panic!("MMVManip::blitBackAll: no map"),
        };

        let loaded_blocks = match self.get_covered_blocks() {
            Ok(b) => b,
            Err(_) => return modified_blocks,
        };
        let mut map_ref = map.borrow_mut();
        for (p, has_data) in loaded_blocks {
            if !has_data {
                continue;
            }
            let block = match map_ref.get_block_no_create_no_ex(p) {
                Some(b) => Some(b),
                None => {
                    if !Self::blockpos_over_max_limit(p) {
                        map_ref.emerge_block(p, true)
                    } else {
                        None
                    }
                }
            };
            let Some(block) = block else {
                eprintln!("blitBackAll: Couldn't load block to write data to map");
                continue;
            };
            if !overwrite_generated && block.is_generated() {
                continue;
            }

            block.copy_from(&self.vm);
            block.raise_modified(
                crate::mapblock::MOD_STATE_WRITE_NEEDED,
                crate::mapblock::MOD_REASON_VMANIP,
            );
            modified_blocks.push(p);
        }
        modified_blocks
    }

    /// Creates a copy of this VManip including contents; the copy will not be
    /// associated with a map.
    pub fn clone_manip(&self) -> MmVManip {
        MmVManip {
            vm: VoxelManipulator {
                m_area: self.vm.m_area,
                m_data: self.vm.m_data.clone(),
                m_flags: self.vm.m_flags.clone(),
            },
            map: None,
            m_is_dirty: self.m_is_dirty,
        }
    }
}

/// `myrand_range` via the global PRNG, as used by mapgen V6 tree placement.
pub fn myrand_range(min: i32, max: i32) -> i32 {
    myrand_range_i(min, max)
}

pub use luanti_util::numeric::myrand;

/// Convenience: `Map::dispatchEvent` for MEET_OTHER with modified blocks.
pub fn dispatch_meet_other(map: &mut crate::map::Map, modified_blocks: &BTreeSet<V3s16>) {
    let mut event = crate::map::MapEditEvent::default();
    event.set_modified_blocks(modified_blocks);
    map.dispatch_event(&event);
}
