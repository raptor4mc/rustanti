//! Active Block Modifiers and Loading Block Modifiers
//! (upstream: `src/server/blockmodifier.{h,cpp}`).
//!
//! Port notes:
//! * Upstream `ABMHandler` holds a `ServerEnvironment *`; here the
//!   environment is passed to [`AbmHandler::apply`] instead.
//! * Upstream `LBMContentMapping` owns its `LoadingBlockModifierDef *`s;
//!   here all definitions live in `Rc` and are shared.
//! * Upstream `LBMManager::applyLBMs` iterates an `std::unordered_map`
//!   keyed by content type; for determinism the port uses a `BTreeMap`
//!   (the position set inside a batch keeps upstream insertion order).
//! * Old task notes referred to this module as "blockmodifier under src/"
//!   and used pre-5.0 Minetest names ("ActiveBlockMgr", "blockmake queue");
//!   in this tree (5.x Luanti) the real upstream homes are
//!   `src/server/blockmodifier.{h,cpp}` and `src/emerge.{h,cpp}` — mapped
//!   to `blockmodifier.rs` and `emerge.rs` here.
//!
//! Naming map (old note → upstream 5.x):
//! * "ActiveBlockMgr"          → `ActiveBlockModifier` (ABM)
//! * "ActiveV ABM"             → `ActiveABM` (per-content cached ABM entry)
//! * "queued LBM"              → `LBMManager` introduction-time stamping
//!   (the LBM "queue" is the `m_lbm_lookup` map keyed by introduction time;
//!   blocks are stamped with their deactivation time and drained on
//!   activation in `ServerEnvironment::activateBlock`)

// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2010-2017 celeron55, Perttu Ahola <celeron55@gmail.com>

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

use luanti_util::numeric::{myrand, myrand_range_i};

use crate::irr_math::V3s16;
use crate::map::Map;
use crate::mapblock::{GameDef, BS};

/// `Rc<RefCell<dyn GameDef>>` — the gamedef handle type carried by `Map`.
pub type GameDefRc = Rc<RefCell<dyn GameDef>>;
use crate::mapnode::{ContentT, CONTENT_IGNORE};
use crate::serverenvironment::ServerEnvironment;

const MAP_BLOCKSIZE: i16 = BS as i16;

/// `SORT_AND_UNIQUE` on a small vector.
fn sort_and_unique(v: &mut Vec<ContentT>) {
    v.sort_unstable();
    v.dedup();
}

/*
    ABMs
*/

/// `ActiveBlockModifier`
pub trait ActiveBlockModifier {
    /// Set of contents to trigger on
    fn get_trigger_contents(&self) -> &[String];
    /// Set of required neighbors (trigger doesn't happen if none are found).
    /// Empty = do not check neighbors.
    fn get_required_neighbors(&self) -> &[String] {
        &[]
    }
    /// Set of without neighbors (trigger doesn't happen if any are found).
    /// Empty = do not check neighbors.
    fn get_without_neighbors(&self) -> &[String] {
        &[]
    }
    /// Trigger interval in seconds
    fn get_trigger_interval(&self) -> f32;
    /// Random chance of (1 / return value), 0 is disallowed
    fn get_trigger_chance(&self) -> u32;
    /// Whether to modify chance to simulate time lost by an unattended block
    fn get_simple_catch_up(&self) -> bool {
        false
    }
    /// get min Y for apply abm
    fn get_min_y(&self) -> i16 {
        i16::MIN
    }
    /// get max Y for apply abm
    fn get_max_y(&self) -> i16 {
        i16::MAX
    }
    /// This is called usually at interval for 1/chance of the nodes
    fn trigger(&mut self, env: &mut ServerEnvironment, p: V3s16, n: crate::mapnode::MapNode);
    /// Same, with the object counts of the block and its neighborhood
    fn trigger_with_counts(
        &mut self,
        env: &mut ServerEnvironment,
        p: V3s16,
        n: crate::mapnode::MapNode,
        active_object_count: u32,
        active_object_count_wider: u32,
    ) {
        let _ = (env, p, n, active_object_count, active_object_count_wider);
    }
}

/// `ABMWithState`
pub struct AbmWithState {
    pub abm: Rc<RefCell<dyn ActiveBlockModifier>>,
    pub timer: f32,
}

impl AbmWithState {
    pub fn new(abm: Rc<RefCell<dyn ActiveBlockModifier>>) -> Self {
        // Initialize timer to random value to spread processing
        let itv = abm.borrow().get_trigger_interval();
        let itv = itv.max(0.001); // No less than 1ms
        let minval = (itv * -0.51).max(-60.0) as i32; // Clamp to
        let maxval = (itv * 0.51).min(60.0) as i32; // +-60 seconds
        let timer = myrand_range_i(minval, maxval) as f32;
        AbmWithState { abm, timer }
    }
}

/// `ActiveABM` — an ABM pre-resolved to content ids for one trigger run.
#[derive(Clone)]
pub struct ActiveAbm {
    pub abm: Rc<RefCell<dyn ActiveBlockModifier>>,
    pub required_neighbors: Vec<ContentT>,
    pub without_neighbors: Vec<ContentT>,
    pub chance: i32,
    pub min_y: i16,
    pub max_y: i16,
}

/// `CONTENT_TYPE_CACHE_MAX` — maximum number of different node contents
/// cached per block for ABM skip decisions.
pub const CONTENT_TYPE_CACHE_MAX: usize = 64;

/// `ABMHandler`
pub struct AbmHandler {
    /// vector index = content_t
    m_aabms: Vec<Option<Vec<ActiveAbm>>>,
}

impl AbmHandler {
    pub fn new(
        abms: &mut [AbmWithState],
        dtime_s: f32,
        gd: &GameDefRc,
        use_timers: bool,
    ) -> Self {
        let mut handler = AbmHandler {
            m_aabms: Vec::new(),
        };
        if dtime_s < 0.001 {
            return handler;
        }
        let gd_ref = gd.borrow();
        let ndef = gd_ref.ndef();
        for abmws in abms.iter_mut() {
            let (trigger_interval, chance_in, simple_catch_up, min_y, max_y, req_n, without_n, trig) = {
                let abm = abmws.abm.borrow();
                (
                    abm.get_trigger_interval(),
                    abm.get_trigger_chance(),
                    abm.get_simple_catch_up(),
                    abm.get_min_y(),
                    abm.get_max_y(),
                    abm.get_required_neighbors().to_vec(),
                    abm.get_without_neighbors().to_vec(),
                    Rc::clone(&abmws.abm),
                )
            };
            let mut trigger_interval = trigger_interval;
            if trigger_interval < 0.001 {
                trigger_interval = 0.001;
            }
            let mut actual_interval = dtime_s;
            if use_timers {
                abmws.timer += dtime_s;
                if abmws.timer < trigger_interval {
                    continue;
                }
                abmws.timer -= trigger_interval;
                actual_interval = trigger_interval;
            }
            let mut chance = chance_in;
            if chance == 0 {
                chance = 1;
            }

            let mut aabm = ActiveAbm {
                abm: Rc::clone(&trig),
                required_neighbors: Vec::new(),
                without_neighbors: Vec::new(),
                chance: 0,
                min_y,
                max_y,
            };
            if simple_catch_up {
                let intervals = actual_interval / trigger_interval;
                if intervals == 0.0 {
                    continue;
                }
                aabm.chance = (chance as f32 / intervals) as i32;
                if aabm.chance == 0 {
                    aabm.chance = 1;
                }
            } else {
                aabm.chance = chance as i32;
            }

            // Trigger neighbors
            for s in &req_n {
                ndef.get_ids(s, &mut aabm.required_neighbors);
            }
            sort_and_unique(&mut aabm.required_neighbors);

            for s in &without_n {
                ndef.get_ids(s, &mut aabm.without_neighbors);
            }
            sort_and_unique(&mut aabm.without_neighbors);

            // Trigger contents
            let mut ids: Vec<ContentT> = Vec::new();
            let trig_contents_list = trig.borrow().get_trigger_contents().to_vec();
            for s in &trig_contents_list {
                ndef.get_ids(s, &mut ids);
            }
            sort_and_unique(&mut ids);
            for c in ids {
                let c = c as usize;
                if c >= handler.m_aabms.len() {
                    handler.m_aabms.resize(c + 256, None);
                }
                let slot = &mut handler.m_aabms[c];
                if slot.is_none() {
                    *slot = Some(Vec::new());
                }
                if let Some(v) = slot.as_mut() {
                    v.push(aabm.clone());
                }
            }
        }
        handler
    }

    /// Find out how many objects the given block and its neighbors contain.
    /// Returns the number of objects in the block, and also in `wider` the
    /// number of objects in the block and all its neighbors. The latter may
    /// be an estimate if any neighbors are unloaded.
    pub fn count_objects(map: &mut Map, blockpos: V3s16) -> (u32, u32) {
        let mut wider = 0u32;
        let mut wider_unknown_count = 0u32;
        let mut block_size = 0u32;
        for x in -1..=1i16 {
            for y in -1..=1i16 {
                for z in -1..=1i16 {
                    let p = V3s16::new(blockpos.x + x, blockpos.y + y, blockpos.z + z);
                    match map.get_block_no_create_no_ex(p) {
                        None => {
                            wider_unknown_count += 1;
                        }
                        Some(block2) => {
                            let size = block2.m_static_objects.size() as u32;
                            if p == blockpos {
                                block_size = block2.m_static_objects.get_active_size() as u32;
                            }
                            wider += size;
                        }
                    }
                }
            }
        }
        // Extrapolate
        let active_object_count = block_size;
        let wider_known_count = 3 * 3 * 3 - wider_unknown_count;
        if wider_known_count > 0 {
            wider += wider_unknown_count * wider / wider_known_count;
        }
        (active_object_count, wider)
    }

    /// `ABMHandler::apply`
    pub fn apply(
        &self,
        env: &mut ServerEnvironment,
        blockpos: V3s16,
        blocks_scanned: &mut i32,
        abms_run: &mut i32,
        blocks_cached: &mut i32,
    ) {
        if self.m_aabms.is_empty() {
            return;
        }

        let contents: Vec<ContentT> = env
            .get_map()
            .get_block_no_create_no_ex(blockpos)
            .map(|b| b.contents.clone())
            .unwrap_or_default();
        // Check the content type cache first to see whether there are any
        // ABMs to be run at all for this block.
        if !contents.is_empty() {
            debug_assert!(!env
                .get_map()
                .get_block_no_create_no_ex(blockpos)
                .map(|b| b.do_not_cache_contents)
                .unwrap_or(false)); // invariant
            *blocks_cached += 1;
            let run_abms = contents.iter().any(|&c| {
                let ci = c as usize;
                ci < self.m_aabms.len() && self.m_aabms[ci].is_some()
            });
            if !run_abms {
                return;
            }
        }
        *blocks_scanned += 1;

        let (mut active_object_count, mut active_object_count_wider) =
            AbmHandler::count_objects(env.get_map(), blockpos);
        env.m_added_objects = 0;

        let (mut want_contents_cached, do_not_cache) = env
            .get_map()
            .get_block_no_create_no_ex(blockpos)
            .map(|b| (b.contents.is_empty(), b.do_not_cache_contents))
            .unwrap_or((false, true));
        want_contents_cached &= !do_not_cache;

        for z in 0..MAP_BLOCKSIZE {
            for y in 0..MAP_BLOCKSIZE {
                for x in 0..MAP_BLOCKSIZE {
                    let p0 = V3s16::new(x, y, z);
                    let n = node_no_check(env, blockpos, p0);
                    let c = n.get_content();

                    // Cache content types as we go
                    if want_contents_cached {
                        let already = block_contents_contains(env, blockpos, c);
                        if !already {
                            let size = block_contents_size(env, blockpos);
                            if size >= CONTENT_TYPE_CACHE_MAX {
                                // Too many different nodes... don't try to cache
                                want_contents_cached = false;
                                block_set_do_not_cache_contents(env, blockpos);
                                block_clear_contents(env, blockpos);
                            } else {
                                block_push_content(env, blockpos, c);
                            }
                        }
                    }

                    let ci = c as usize;
                    if ci >= self.m_aabms.len() || self.m_aabms[ci].is_none() {
                        continue;
                    }

                    let p = V3s16::new(
                        p0.x + blockpos.x * MAP_BLOCKSIZE,
                        p0.y + blockpos.y * MAP_BLOCKSIZE,
                        p0.z + blockpos.z * MAP_BLOCKSIZE,
                    );
                    for aabm in self.m_aabms[ci].as_deref().into_iter().flatten() {
                        if p.y < aabm.min_y || p.y > aabm.max_y {
                            continue;
                        }

                        if myrand() % aabm.chance as u32 != 0 {
                            continue;
                        }

                        // Check neighbors
                        let check_required_neighbors = !aabm.required_neighbors.is_empty();
                        let check_without_neighbors = !aabm.without_neighbors.is_empty();
                        let mut neighbor_ok = true;
                        let mut have_required = false;
                        if check_required_neighbors || check_without_neighbors {
                            neighbor_ok = false;
                            'neighbors: for p1x in (p0.x - 1)..=(p0.x + 1) {
                                for p1y in (p0.y - 1)..=(p0.y + 1) {
                                    for p1z in (p0.z - 1)..=(p0.z + 1) {
                                        let p1 = V3s16::new(p1x, p1y, p1z);
                                        if p1 == p0 {
                                            continue;
                                        }
                                        let c2: ContentT;
                                        if p1.x >= 0
                                            && p1.x < MAP_BLOCKSIZE
                                            && p1.y >= 0
                                            && p1.y < MAP_BLOCKSIZE
                                            && p1.z >= 0
                                            && p1.z < MAP_BLOCKSIZE
                                        {
                                            // if the neighbor is found on the
                                            // same map block get it straight
                                            // from there
                                            c2 = node_no_check(env, blockpos, p1).get_content();
                                        } else {
                                            // otherwise consult the map
                                            let wp = V3s16::new(
                                                p1.x + blockpos.x * MAP_BLOCKSIZE,
                                                p1.y + blockpos.y * MAP_BLOCKSIZE,
                                                p1.z + blockpos.z * MAP_BLOCKSIZE,
                                            );
                                            c2 = env.get_map().get_node(wp).0.get_content();
                                        }
                                        if check_required_neighbors
                                            && !have_required
                                            && aabm.required_neighbors.contains(&c2)
                                        {
                                            if !check_without_neighbors {
                                                neighbor_ok = true;
                                                break 'neighbors;
                                            }
                                            have_required = true;
                                        }
                                        if check_without_neighbors
                                            && aabm.without_neighbors.contains(&c2)
                                        {
                                            // No required neighbor check passed /
                                            // without-neighbor found
                                            break 'neighbors;
                                        }
                                    }
                                }
                            }
                            if check_required_neighbors && have_required {
                                neighbor_ok = true;
                            }
                        }
                        if !neighbor_ok {
                            continue;
                        }

                        *abms_run += 1;
                        // Call all the trigger variations
                        aabm.abm.borrow_mut().trigger(env, p, n);
                        aabm.abm.borrow_mut().trigger_with_counts(
                            env,
                            p,
                            n,
                            active_object_count,
                            active_object_count_wider,
                        );

                        if block_is_orphan(env, blockpos) {
                            return;
                        }

                        // Count surrounding objects again if the abms added any
                        if env.m_added_objects > 0 {
                            let (c1, w1) = AbmHandler::count_objects(env.get_map(), blockpos);
                            active_object_count = c1;
                            active_object_count_wider = w1;
                            env.m_added_objects = 0;
                        }

                        // Update and check node after possible modification
                        let n2 = node_no_check(env, blockpos, p0);
                        if n2.get_content() != c {
                            break;
                        }
                    }
                }
            }
        }
    }
}

fn trig_contents(abm: &Rc<RefCell<dyn ActiveBlockModifier>>) -> Vec<String> {
    abm.borrow().get_trigger_contents().to_vec()
}

// Small borrow-safe helpers around the environment's map.
fn node_no_check(env: &mut ServerEnvironment, blockpos: V3s16, rel: V3s16) -> crate::mapnode::MapNode {
    env.get_map()
        .get_block_no_create_no_ex(blockpos)
        .map(|b| b.get_node_no_check(rel))
        .unwrap_or_else(|| crate::mapnode::MapNode::from_content(CONTENT_IGNORE))
}

fn block_contents_contains(env: &mut ServerEnvironment, blockpos: V3s16, c: ContentT) -> bool {
    env.get_map()
        .get_block_no_create_no_ex(blockpos)
        .map(|b| b.contents.contains(&c))
        .unwrap_or(false)
}

fn block_contents_size(env: &mut ServerEnvironment, blockpos: V3s16) -> usize {
    env.get_map()
        .get_block_no_create_no_ex(blockpos)
        .map(|b| b.contents.len())
        .unwrap_or(0)
}

fn block_push_content(env: &mut ServerEnvironment, blockpos: V3s16, c: ContentT) {
    if let Some(b) = env.get_map().get_block_no_create_no_ex(blockpos) {
        b.contents.push(c);
    }
}

fn block_set_do_not_cache_contents(env: &mut ServerEnvironment, blockpos: V3s16) {
    if let Some(b) = env.get_map().get_block_no_create_no_ex(blockpos) {
        b.do_not_cache_contents = true;
    }
}

fn block_clear_contents(env: &mut ServerEnvironment, blockpos: V3s16) {
    if let Some(b) = env.get_map().get_block_no_create_no_ex(blockpos) {
        b.contents.clear();
    }
}

fn block_is_orphan(env: &mut ServerEnvironment, blockpos: V3s16) -> bool {
    env.get_map()
        .get_block_no_create_no_ex(blockpos)
        .map(|b| b.is_orphan())
        .unwrap_or(true)
}

/*
    LBMs
*/

/// Characters allowed in an LBM name (upstream `LBM_NAME_ALLOWED_CHARS`).
pub const LBM_NAME_ALLOWED_CHARS: &str = "abcdefghijklmnopqrstuvwxyz0123456789_:";

/// `LoadingBlockModifierDef`
pub trait LoadingBlockModifierDef {
    /// Set of contents to trigger on
    fn trigger_contents(&self) -> &[String];
    fn name(&self) -> &str;
    fn run_at_every_load(&self) -> bool;

    /// Called to invoke LBM.
    /// `positions` is a set of node positions (block-relative!).
    /// `dtime_s` is game time since last deactivation.
    fn trigger(
        &mut self,
        env: &mut ServerEnvironment,
        blockpos: V3s16,
        positions: &[V3s16],
        dtime_s: f32,
    ) {
        let _ = (env, blockpos, positions, dtime_s);
    }
}

/// Upstream `ModError` (from script/mods.h); LBM name validation throws it.
#[derive(Debug)]
pub struct ModError(pub String);

impl std::fmt::Display for ModError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl std::error::Error for ModError {}

/// Upstream `SerializationError` for introduction-time parsing.
#[derive(Debug)]
pub struct SerializationError(pub String);

impl std::fmt::Display for SerializationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl std::error::Error for SerializationError {}

/// `LBMContentMapping` — LBMs indexed by the contents they trigger on.
#[derive(Default)]
pub struct LbmContentMapping {
    lbm_list: Vec<Rc<RefCell<dyn LoadingBlockModifierDef>>>,
    map: HashMap<ContentT, Vec<Rc<RefCell<dyn LoadingBlockModifierDef>>>>,
}

impl LbmContentMapping {
    /// `addLBM` — add the lbm_def to the mapping. Unknown names get added to
    /// the global NameIdMapping via `allocateUnknownNodeId`.
    pub fn add_lbm(&mut self, lbm_def: Rc<RefCell<dyn LoadingBlockModifierDef>>, gd: &GameDefRc) {
        debug_assert!(!self.lbm_list.iter().any(|d| Rc::ptr_eq(d, &lbm_def)),
            "Same LBM registered twice");
        self.lbm_list.push(Rc::clone(&lbm_def));

        let (name, trigger_contents) = {
            let d = lbm_def.borrow();
            (d.name().to_string(), d.trigger_contents().to_vec())
        };
        let mut c_ids: Vec<ContentT> = Vec::new();
        {
            let mut gd_mut = gd.borrow_mut();
            for node in &trigger_contents {
                let found = gd_mut.ndef_mut().get_ids(node, &mut c_ids);
                if !found {
                    let c_id = gd_mut.allocate_unknown_node_id(node);
                    if c_id == CONTENT_IGNORE {
                        // Seems it can't be allocated.
                        // (upstream: warningstream)
                        continue;
                    }
                    c_ids.push(c_id);
                }
            }
        }
        let _ = name;
        sort_and_unique(&mut c_ids);
        for c_id in c_ids {
            self.map.entry(c_id).or_default().push(Rc::clone(&lbm_def));
        }
    }

    /// `lookup`
    pub fn lookup(&self, c: ContentT) -> Option<&[Rc<RefCell<dyn LoadingBlockModifierDef>>]> {
        self.map.get(&c).map(|v| v.as_slice())
    }

    /// `getList`
    pub fn get_list(&self) -> &[Rc<RefCell<dyn LoadingBlockModifierDef>>] {
        &self.lbm_list
    }

    /// `empty`
    pub fn is_empty(&self) -> bool {
        self.lbm_list.is_empty()
    }
}

/// `LBMManager`
#[derive(Default)]
pub struct LbmManager {
    /// Once we set this to true, we can only query, not modify
    m_query_mode: bool,
    /// For m_query_mode == false: the key of the map is the LBM def's name.
    m_lbm_defs: HashMap<String, Rc<RefCell<dyn LoadingBlockModifierDef>>>,
    /// For m_query_mode == true: the key is the LBM def's first introduction
    /// time. Note: a sorted map is required (upstream std::map comment:
    /// "order is relevant here").
    m_lbm_lookup: std::collections::BTreeMap<u32, LbmContentMapping>,
}

impl LbmManager {
    /// `addLBMDef` — don't call this after `load_introduction_times` ran.
    /// Upstream strips a leading ':' from the def's name in place; the port
    /// validates/strips only the registration key (the def itself is read
    /// through the trait accessors).
    pub fn add_lbm_def(
        &mut self,
        lbm_def: Rc<RefCell<dyn LoadingBlockModifierDef>>,
    ) -> Result<(), ModError> {
        // Precondition, in query mode the map isn't used anymore
        assert!(
            !self.m_query_mode,
            "attempted to modify LBMManager in query mode"
        );

        let raw_name = lbm_def.borrow().name().to_string();
        let name = raw_name.strip_prefix(':').unwrap_or(&raw_name).to_string();

        if name.is_empty()
            || !name.chars().all(|c| LBM_NAME_ALLOWED_CHARS.contains(c))
        {
            return Err(ModError(format!(
                "Error adding LBM \"{}\": Does not follow naming conventions: Only characters [a-z0-9_:] are allowed.",
                name
            )));
        }

        self.m_lbm_defs.insert(name, lbm_def);
        Ok(())
    }

    /// `loadIntroductionTimes` — @param now current game time
    pub fn load_introduction_times(
        &mut self,
        times: &str,
        gd: &GameDefRc,
        now: u32,
    ) {
        self.m_query_mode = true;

        let introduction_times = match Self::parse_introduction_times_string(times) {
            Ok(t) => t,
            Err(e) => panic!("{}", e),
        };

        // Put stuff from introduction_times into m_lbm_lookup
        for (name, time) in introduction_times {
            let Some(lbm_def) = self.m_lbm_defs.remove(&name) else {
                // upstream: infostream "LBM ... is not registered. Discarding it."
                continue;
            };
            if lbm_def.borrow().run_at_every_load() {
                self.m_lbm_defs.insert(name, lbm_def); // handled below
                continue;
            }
            if time > now {
                // upstream: warning "introduced in the future. Pretending it's new."
                self.m_lbm_defs.insert(name, lbm_def);
                continue;
            }
            self.m_lbm_lookup
                .entry(time)
                .or_default()
                .add_lbm(lbm_def, gd);
        }

        // Now also add the elements from m_lbm_defs to m_lbm_lookup that
        // weren't added in the previous step. They are introduced first time
        // to this world, or are run at every load (introduction time
        // hardcoded to u32::MAX).
        let defs: Vec<Rc<RefCell<dyn LoadingBlockModifierDef>>> =
            self.m_lbm_defs.drain().map(|(_, v)| v).collect();
        for lbm_def in defs {
            if lbm_def.borrow().run_at_every_load() {
                self.m_lbm_lookup
                    .entry(u32::MAX)
                    .or_default()
                    .add_lbm(lbm_def, gd);
            } else {
                self.m_lbm_lookup
                    .entry(now)
                    .or_default()
                    .add_lbm(lbm_def, gd);
            }
        }

        // If these are empty delete them again to avoid pointless iteration.
        let now_empty = self
            .m_lbm_lookup
            .get(&now)
            .map(|m| m.is_empty())
            .unwrap_or(false);
        let max_empty = self
            .m_lbm_lookup
            .get(&u32::MAX)
            .map(|m| m.is_empty())
            .unwrap_or(false);
        if now_empty {
            self.m_lbm_lookup.remove(&now);
        }
        if max_empty {
            self.m_lbm_lookup.remove(&u32::MAX);
        }
    }

    /// `createIntroductionTimesString`
    pub fn create_introduction_times_string(&self) -> String {
        // Precondition, we must be in query mode
        assert!(
            self.m_query_mode,
            "attempted to query on non fully set up LBMManager"
        );
        let mut oss = String::new();
        for (time, mapping) in &self.m_lbm_lookup {
            for lbm_def in mapping.get_list() {
                // Don't add if the LBM runs at every load, then introduction
                // time is hardcoded and doesn't need to be stored.
                if lbm_def.borrow().run_at_every_load() {
                    continue;
                }
                oss.push_str(&format!("{}~{};", lbm_def.borrow().name(), time));
            }
        }
        oss
    }

    /// `applyLBMs` — run all LBMs that were introduced after `stamp` on the
    /// given block. "Queued" LBM stamping: blocks carry their deactivation
    /// timestamp; the LBMs introduced after it are drained here when the
    /// block is activated again.
    /// True once `load_introduction_times` has switched the manager into
    /// query mode.
    pub fn is_query_mode(&self) -> bool {
        self.m_query_mode
    }

    pub fn apply_lbms(
        &mut self,
        env: &mut ServerEnvironment,
        blockpos: V3s16,
        stamp: u32,
        dtime_s: f32,
    ) {
        // Precondition, we need m_lbm_lookup to be initialized
        assert!(
            self.m_query_mode,
            "attempted to query on non fully set up LBMManager"
        );

        // Collect a list of all LBMs and associated positions.
        let mut to_run: BTreeMap<ContentT, LbmToRun> = BTreeMap::new();

        // Note: the iteration count of this outer loop is typically very low.
        let lookup_times: Vec<u32> = self
            .m_lbm_lookup
            .range(stamp..)
            .map(|(k, _)| *k)
            .collect();
        for time in lookup_times {
            let mapping = &self.m_lbm_lookup[&time];
            for posz in 0..MAP_BLOCKSIZE {
                for posy in 0..MAP_BLOCKSIZE {
                    for posx in 0..MAP_BLOCKSIZE {
                        let pos = V3s16::new(posx, posy, posz);
                        let c = node_no_check(env, blockpos, pos).get_content();
                        let lbm_list = mapping.lookup(c);
                        let Some(lbm_list) = lbm_list else {
                            continue;
                        };
                        let batch = to_run.entry(c).or_default();
                        batch.insert_pos(pos);
                        batch.insert_lbms(lbm_list);
                    }
                }
            }
        }

        // Actually run them
        let mut first = true;
        for (c, batch) in to_run.iter_mut() {
            for lbm_def in &batch.l {
                if !first {
                    // The fun part: since any LBM call can change the nodes
                    // inside of the block, we have to recheck the positions
                    // to see if the wanted node is still there.
                    // Note that we don't rescan the whole block, we don't
                    // want to include new changes.
                    batch.p.retain(|p| {
                        node_no_check(env, blockpos, *p).get_content() == *c
                    });
                } else {
                    debug_assert!(!batch.p.is_empty());
                }
                first = false;

                if batch.p.is_empty() {
                    break;
                }
                lbm_def
                    .borrow_mut()
                    .trigger(env, blockpos, &batch.p, dtime_s);
                if block_is_orphan(env, blockpos) {
                    return;
                }
            }
        }
    }

    /// `parseIntroductionTimesString`
    pub fn parse_introduction_times_string(
        times: &str,
    ) -> Result<HashMap<String, u32>, SerializationError> {
        let mut ret = HashMap::new();
        let mut idx = 0usize;
        while let Some(idx_new) = times[idx..].find(';') {
            let idx_new = idx + idx_new;
            let entry = &times[idx..idx_new];
            idx = idx_new + 1;

            let components: Vec<&str> = entry.split('~').collect();
            if components.len() != 2 {
                return Err(SerializationError(format!(
                    "Introduction times entry \"{}\" requires exactly one '~'!",
                    entry
                )));
            }
            if components[0].is_empty() {
                return Err(SerializationError("LBM name is empty".to_string()));
            }
            let name = components[0].strip_prefix(':').unwrap_or(components[0]); // old versions didn't strip this
            let time: u32 = components[1]
                .parse()
                .map_err(|_| SerializationError(format!("Invalid introduction time \"{}\"", components[1])))?;
            ret.insert(name.to_string(), time);
        }
        Ok(ret)
    }
}

#[derive(Default)]
struct LbmToRun {
    /// node positions (insertion order preserved; upstream unordered_set)
    p: Vec<V3s16>,
    /// ordered list of LBMs
    l: Vec<Rc<RefCell<dyn LoadingBlockModifierDef>>>,
}

impl LbmToRun {
    fn insert_pos(&mut self, pos: V3s16) {
        if !self.p.contains(&pos) {
            self.p.push(pos);
        }
    }

    fn insert_lbms(&mut self, container: &[Rc<RefCell<dyn LoadingBlockModifierDef>>]) {
        for it in container {
            if !self.l.iter().any(|d| Rc::ptr_eq(d, it)) {
                self.l.push(Rc::clone(it));
            }
        }
    }
}

/// `ModEffector` facade — the single entry point the environment uses to run
/// all block-modification subsystems for one activation (LBMs now, ABMs on
/// step). Mirrors the upstream split where `ServerEnvironment` calls into
/// `LBMManager` and `ABMHandler` directly; kept as a facade so the
/// environment only needs one collaborator object.
pub struct ModEffector {
    pub lbm_mgr: LbmManager,
}

impl Default for ModEffector {
    fn default() -> Self {
        ModEffector {
            lbm_mgr: LbmManager::default(),
        }
    }
}
