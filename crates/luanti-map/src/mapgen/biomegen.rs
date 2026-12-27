//! Biome generation base (upstream: src/mapgen/biomegen.{h,cpp}; in the
//! 5.x tree these classes live in src/mapgen/mg_biome.{h,cpp} before the
//! biomegen split — this port follows the newer split layout).
//!
//! Bit-exact quirks preserved:
//! - Biome selection distance is `heat² + humidity²` divided by weight only
//!   when `weight > 0` (weight=0 guard: distance stays unnormalized).
//! - Strict `<` comparisons: on an exact distance tie the *first added*
//!   biome (lowest index, ascending scan) wins.
//! - The vertical-blend band rule uses a PcgRandom seeded with
//!   `s64(pos.Y + (heat + humidity) * 0.9f)` and the test
//!   `rng.range(0, vertical_blend) >= pos.Y - max_pos.Y`.
//! - BiomeGen default `getNextTransitionY` returns `y - 1` (S16_MIN for
//!   S16_MIN); BiomeGenOriginal caches biome min/max transition Y values.

use crate::irr_math::V3s16;
use crate::mapnode::{ContentT, CONTENT_IGNORE};
use crate::nodedef::NodeDefManager;
use luanti_util::noise::PcgRandom;
use std::rc::Rc;

pub type BiomeT = u16;
pub const BIOME_NONE: BiomeT = 0;

pub use super::MAX_MAP_GENERATION_LIMIT;

/// Upstream biomegen.cpp: `static const v3s16 MAX_MAP_GENERATION_LIMIT_V3`.
pub const MAX_MAP_GENERATION_LIMIT_V3: V3s16 =
    V3s16::new(MAX_MAP_GENERATION_LIMIT, MAX_MAP_GENERATION_LIMIT, MAX_MAP_GENERATION_LIMIT);

/// Upstream BiomeType (only BIOMETYPE_NORMAL exists).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BiomeType {
    Normal,
}

/// Node-name backlog entries pending resolution (upstream NodeResolver
/// subset used by Biome::resolveNodeNames: `m_nodenames` +
/// `m_nnlistsizes`).
#[derive(Debug, Clone, Default)]
pub struct NodeResolveBacklog {
    pub names: Vec<String>,
    /// Sizes of the trailing list entries; each size consumes that many
    /// trailing names as a list (c_cave_liquid), the rest map one-to-one.
    pub list_sizes: Vec<usize>,
}

/// Upstream class Biome.
#[derive(Debug, Clone, Default)]
pub struct Biome {
    pub index: BiomeT,
    pub name: String,

    pub c_top: ContentT,
    pub c_filler: ContentT,
    pub c_stone: ContentT,
    pub c_water_top: ContentT,
    pub c_water: ContentT,
    pub c_river_water: ContentT,
    pub c_riverbed: ContentT,
    pub c_dust: ContentT,
    pub c_cave_liquid: Vec<ContentT>,
    pub c_dungeon: ContentT,
    pub c_dungeon_alt: ContentT,
    pub c_dungeon_stair: ContentT,

    pub depth_top: i16,
    pub depth_filler: i16,
    pub depth_water_top: i16,
    pub depth_riverbed: i16,

    pub min_pos: V3s16,
    pub max_pos: V3s16,
    pub heat_point: f32,
    pub humidity_point: f32,
    pub vertical_blend: i16,
    pub weight: f32,

    /// Node-name backlog pending resolution (empty once resolved).
    pub backlog: NodeResolveBacklog,
}

impl Biome {
    /// Upstream Biome field defaults (mg_biome.h member initializers).
    pub fn new() -> Self {
        Biome {
            index: 0,
            name: String::new(),
            c_top: CONTENT_IGNORE,
            c_filler: CONTENT_IGNORE,
            c_stone: CONTENT_IGNORE,
            c_water_top: CONTENT_IGNORE,
            c_water: CONTENT_IGNORE,
            c_river_water: CONTENT_IGNORE,
            c_riverbed: CONTENT_IGNORE,
            c_dust: CONTENT_IGNORE,
            c_cave_liquid: Vec::new(),
            c_dungeon: CONTENT_IGNORE,
            c_dungeon_alt: CONTENT_IGNORE,
            c_dungeon_stair: CONTENT_IGNORE,
            depth_top: 0,
            depth_filler: -MAX_MAP_GENERATION_LIMIT,
            depth_water_top: 0,
            depth_riverbed: 0,
            min_pos: V3s16::new(
                -MAX_MAP_GENERATION_LIMIT,
                -MAX_MAP_GENERATION_LIMIT,
                -MAX_MAP_GENERATION_LIMIT,
            ),
            max_pos: MAX_MAP_GENERATION_LIMIT_V3,
            heat_point: 0.0,
            humidity_point: 0.0,
            vertical_blend: 0,
            weight: 1.0,
            backlog: NodeResolveBacklog::default(),
        }
    }

    /// Upstream Biome::resolveNodeNames, resolving against a NodeDefManager.
    /// Unresolvable names fall back to their defaults (`false` strict flag
    /// upstream: fallback value used, no error).
    pub fn resolve_node_names(&mut self, ndef: &NodeDefManager) {
        // Resolution follows the upstream resolveNodeNames call order:
        //   top, filler, stone, water_top, water, river_water, riverbed,
        //   dust | getIdsFromNrBacklog(c_cave_liquid) | dungeon,
        //   dungeon_alt, dungeon_stair
        let resolve = |name: &str| -> ContentT {
            // Upstream getIdFromNrBacklog with name "ignore" resolves to
            // CONTENT_IGNORE (the "ignore" alias is never registered).
            ndef.get_id(name).unwrap_or(CONTENT_IGNORE)
        };

        let mut it = self.backlog.names.iter();
        let mut next = || it.next().map(|n| resolve(n)).unwrap_or(CONTENT_IGNORE);
        self.c_top = next();
        self.c_filler = next();
        self.c_stone = next();
        self.c_water_top = next();
        self.c_water = next();
        self.c_river_water = next();
        self.c_riverbed = next();
        self.c_dust = next();
        if let Some(sz) = self.backlog.list_sizes.first().copied() {
            self.c_cave_liquid = (0..sz).map(|_| next()).collect();
        }
        self.c_dungeon = next();
        self.c_dungeon_alt = next();
        self.c_dungeon_stair = next();

        self.backlog.names.clear();
        self.backlog.list_sizes.clear();
    }

    /// Upstream Biome::clone — same field set.
    pub fn clone_biome(&self) -> Biome {
        self.clone()
    }
}

/// Upstream class BiomeManager (ObjDefManager subset: ordered objects with
/// index-based lookup). The default biome (index 0, "default") is always
/// present.
pub struct BiomeManager {
    pub objects: Vec<Rc<Biome>>,
}

impl BiomeManager {
    /// Upstream BiomeManager::BiomeManager(Server*): creates the default
    /// biome with the mapgen alias node names, resolving against `ndef`.
    pub fn new(ndef: &NodeDefManager) -> Self {
        let mut b = Biome::new();
        b.name = "default".to_string();
        b.backlog.names = [
            "mapgen_stone",
            "mapgen_stone",
            "mapgen_stone",
            "mapgen_water_source",
            "mapgen_water_source",
            "mapgen_river_water_source",
            "mapgen_stone",
            "ignore",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        b.backlog.list_sizes.push(1);
        b.backlog.names.push("ignore".to_string());
        b.backlog.names.push("ignore".to_string());
        b.backlog.names.push("ignore".to_string());
        b.resolve_node_names(ndef);

        BiomeManager {
            objects: vec![Rc::new(b)],
        }
    }

    /// Upstream ObjDefManager::add — returns the assigned index.
    pub fn add(&mut self, biome: Biome) -> BiomeT {
        let mut b = biome;
        b.index = self.objects.len() as BiomeT;
        self.objects.push(Rc::new(b));
        (self.objects.len() - 1) as BiomeT
    }

    pub fn get_num_objects(&self) -> usize {
        self.objects.len()
    }

    /// Upstream ObjDefManager::getRaw.
    pub fn get_raw(&self, index: BiomeT) -> Option<Rc<Biome>> {
        self.objects.get(index as usize).cloned()
    }

    /// Upstream BiomeManager::clear — keeps the default biome (index 0).
    pub fn clear(&mut self) {
        self.objects.truncate(1);
    }
}

/// Upstream BiomeGen (mg_biome.h). The only implementation in the tree is
/// BiomeGenOriginal (mg_biome.rs).
pub trait BiomeGen {
    /// Calculates the biome at the exact position provided.
    fn calc_biome_at_point(&self, pos: V3s16) -> Option<Rc<Biome>>;

    /// Computes any intermediate results needed for biome generation.
    fn calc_biome_noise(&mut self, pmin: V3s16);

    /// Gets all biomes in current chunk using each corresponding element of
    /// heightmap as the y position, storing results by biome index.
    fn get_biomes(&mut self, heightmap: &[i16], pmin: V3s16);

    /// Gets a single biome at the specified position, which must be contained
    /// in the region formed by m_pmin and (m_pmin + m_csize - 1).
    fn get_biome_at_point(&self, pos: V3s16) -> Option<Rc<Biome>>;

    /// Same as above, but uses a raw numeric index correlating to the (x,z)
    /// position.
    fn get_biome_at_index(&self, index: usize, pos: V3s16) -> Option<Rc<Biome>>;

    /// Returns the next lower y position at which the biome could change.
    /// Default: y - 1 (S16_MIN at S16_MIN).
    fn get_next_transition_y(&self, y: i16) -> i16 {
        if y == i16::MIN { y } else { y - 1 }
    }

    /// Result of calcBiomes bulk computation (biomemap).
    fn biomemap(&self) -> &[BiomeT];
}

/// Shared handle used by mapgen and cavegen to reach a BiomeManager.
pub type SharedBiomeManager = Rc<std::cell::RefCell<BiomeManager>>;
