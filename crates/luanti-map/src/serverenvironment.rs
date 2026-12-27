//! ServerEnvironment (upstream: `src/serverenvironment.{h,cpp}`).
//!
//! Omissions (upstream features not present in this crate yet, each handled
//! by a later wave):
//! * players / PlayerSAO / player & auth databases (remoteplayer wave) —
//!   `step()` uses a caller-maintained list of active player block positions
//! * `collisionMoveSimple` (physical entity collisions), raycast selection,
//!   metrics backend, `Settings` (a minimal `env_meta.txt` reader/writer is
//!   implemented instead), PostgreSQL/LevelDB backends.
//!
//! ABMs and LBMs (upstream `src/server/blockmodifier.{h,cpp}`) are ported in
//! [`crate::blockmodifier`] and wired into `step()` (ABMs) and
//! `activate_block()` (LBMs) above.

// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2010-2017 celeron55, Perttu Ahola <celeron55@gmail.com>

use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;

use crate::activeobject::{ActiveObjectMessage, ActiveObjectType};
use crate::activeobjectmgr::ActiveObjectMgr;
use crate::blockmodifier::{
    AbmHandler, AbmWithState, ActiveBlockModifier, LbmManager, ModEffector,
};
use crate::irr_math::{V3f, V3s16};
use crate::luaentity_sao::LuaEntitySao;
use crate::map::Map;
use crate::mapblock::{
    get_node_block_pos, BLOCK_TIMESTAMP_UNDEFINED, MOD_REASON_ADD_ACTIVE_OBJECT_RAW,
    MOD_REASON_BLOCK_EXPIRED, MOD_REASON_CLEAR_ALL_OBJECTS, MOD_REASON_REMOVE_OBJECTS_REMOVE,
    MOD_REASON_STATIC_DATA_ADDED, MOD_REASON_STATIC_DATA_CHANGED, MOD_REASON_STATIC_DATA_REMOVED,
    MOD_REASON_UNKNOWN, MOD_STATE_WRITE_AT_UNLOAD, MOD_STATE_WRITE_NEEDED,
};
use crate::nodetimer::NodeTimer;
use crate::serveractiveobject::{
    GuidGenerator, MyGuid, SaoEnvApi, ServerActiveObject, ServerEnvironmentScript,
};
use crate::mapblock::BS;
use crate::staticobject::StaticObject;

/// A number that is much smaller than the timeout for particle spawners
/// should/could ever be (upstream `PARTICLE_SPAWNER_NO_EXPIRY`).
const PARTICLE_SPAWNER_NO_EXPIRY: f32 = -1024.0;

/// upstream `ACTIVE_OBJECT_RESAVE_DISTANCE_SQ = sqr(3)`
const ACTIVE_OBJECT_RESAVE_DISTANCE_SQ: i32 = 3 * 3;

/// upstream `BLOCK_RESAVE_TIMESTAMP_DIFF` (in units of game time)
const BLOCK_RESAVE_TIMESTAMP_DIFF: u32 = 60;

/// `ClearObjectsMode` — operation mode for `ServerEnvironment::clearObjects`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClearObjectsMode {
    /// Load and go through every mapblock, clearing objects
    Full,
    /// Clear objects immediately in loaded mapblocks; clear objects in
    /// unloaded mapblocks only when the mapblocks are next activated.
    Quick,
}

/// `ActiveBlockList` — list of active blocks, used by ServerEnvironment
#[derive(Debug, Default)]
pub struct ActiveBlockList {
    /// list of all active blocks
    pub m_list: std::collections::BTreeSet<V3s16>,
    /// list of blocks for ABM processing (subset of `m_list` that does not
    /// contain view cone affected blocks; identical here, no view cone)
    pub m_abm_list: std::collections::BTreeSet<V3s16>,
    /// list of blocks that are always active, not modified by this class
    pub m_forceloaded_list: std::collections::BTreeSet<V3s16>,
}

fn fill_radius_block(p0: V3s16, r: i16, list: &mut std::collections::BTreeSet<V3s16>) {
    for x in (p0.x - r)..=(p0.x + r) {
        for y in (p0.y - r)..=(p0.y + r) {
            for z in (p0.z - r)..=(p0.z + r) {
                let p = V3s16::new(x, y, z);
                // limit to a sphere
                let dx = (p.x - p0.x) as f64;
                let dy = (p.y - p0.y) as f64;
                let dz = (p.z - p0.z) as f64;
                if (dx * dx + dy * dy + dz * dz).sqrt() <= r as f64 {
                    list.insert(p);
                }
            }
        }
    }
}

impl ActiveBlockList {
    /// `update` — without the view-cone extras (players wave).
    pub fn update(
        &mut self,
        active_players: &[V3s16],
        active_block_range: i16,
        _active_object_range: i16,
        blocks_removed: &mut std::collections::BTreeSet<V3s16>,
        blocks_added: &mut std::collections::BTreeSet<V3s16>,
        extra_blocks_added: &mut std::collections::BTreeSet<V3s16>,
    ) {
        // Create the new list
        let mut newlist = self.m_forceloaded_list.clone();
        for pos in active_players {
            fill_radius_block(*pos, active_block_range, &mut newlist);
        }

        self.m_abm_list = newlist.clone();

        // 1. Find out which blocks on the new list are not on the old list
        for p in &newlist {
            if !self.m_list.contains(p) {
                blocks_added.insert(*p);
            }
        }

        // 2./3. extra list is empty without view cone handling
        extra_blocks_added.clear();

        // 5. Find out which blocks on the old list are not on the new list
        for p in &self.m_list {
            if !newlist.contains(p) {
                blocks_removed.insert(*p);
            }
        }

        // Update m_list
        self.m_list = newlist;
    }

    /// `contains`
    pub fn contains(&self, p: V3s16) -> bool {
        self.m_list.contains(&p)
    }

    /// `size`
    pub fn size(&self) -> usize {
        self.m_list.len()
    }

    /// `clear`
    pub fn clear(&mut self) {
        self.m_list.clear();
        self.m_abm_list.clear();
    }

    /// `add` — @return true if block was newly added
    pub fn add(&mut self, p: V3s16) -> bool {
        if self.m_list.insert(p) {
            self.m_abm_list.insert(p);
            true
        } else {
            false
        }
    }

    /// `remove`
    pub fn remove(&mut self, p: V3s16) {
        self.m_list.remove(&p);
        self.m_abm_list.remove(&p);
    }
}

/// `ServerEnvironment`
pub struct ServerEnvironment {
    // The map
    m_map: Map,
    // Script hooks (host-trait injection; upstream `ServerScripting*`)
    m_script: Box<dyn ServerEnvironmentScript>,
    // Active Object Manager
    m_ao_manager: ActiveObjectMgr<dyn ServerActiveObject>,
    m_guid_generator: GuidGenerator,
    // Outgoing network message buffer for active objects
    m_active_object_messages: VecDeque<ActiveObjectMessage>,
    // Some timers
    m_send_recommended_timer: f32,
    m_object_management_timer: f32,
    // List of active blocks
    m_active_blocks: ActiveBlockList,
    m_fast_active_block_divider: i32,
    m_nodetimer_timer: f32,
    m_active_blocks_mgmt_timer: f32,
    // Whether the variables below have been read from file yet
    m_meta_loaded: bool,
    // Are we shutting down?
    m_shutting_down: bool,
    // Time from the beginning of the game in seconds. Incremented in step().
    m_game_time: u32,
    // A helper variable for incrementing the latter
    m_game_time_fraction_counter: f32,
    // Time of last clearObjects call (game time).
    m_last_clear_objects_time: u32,
    // An interval for generally sending object positions and stuff
    m_recommended_send_interval: f32,
    // Estimate for general maximum lag as determined by server.
    m_max_lag_estimate: f32,

    // Settings caches (upstream g_settings); constructor takes the values
    m_cache_active_block_mgmt_interval: f32,
    m_cache_abm_interval: f32,
    m_cache_nodetimer_interval: f32,
    // Environment base class state (upstream src/environment.h)
    m_time_of_day: u32,
    m_time_of_day_speed: f32,
    m_day_count: u32,

    // Particles
    m_particle_management_timer: f32,
    m_particle_spawners: HashMap<u32, f32>,
    m_particle_spawners_id_last_used: u32,
    m_particle_spawner_attachments: HashMap<u32, u16>,

    // Active player block positions (players wave replaces this)
    m_active_player_positions: Vec<V3s16>,

    /// upstream `m_added_objects` — counter of objects added by ABM triggers
    /// during one ABM pass; reset per block by `ABMHandler::apply`.
    pub m_added_objects: u32,
    /// upstream `m_abms` — registered ABMs with their randomized timers.
    m_abms: Vec<AbmWithState>,
    /// ABM interval accumulator (upstream `m_abm_timer`).
    m_abm_timer: f32,
    /// `ModEffector` facade around the LBM manager.
    m_mod_effector: ModEffector,
}

impl ServerEnvironment {
    /// `ServerEnvironment::ServerEnvironment` — settings are injected
    /// (upstream reads `g_settings`).
    pub fn new(
        map: Map,
        script: Box<dyn ServerEnvironmentScript>,
        active_block_mgmt_interval: f32,
        abm_interval: f32,
        nodetimer_interval: f32,
    ) -> Self {
        ServerEnvironment {
            m_map: map,
            m_script: script,
            m_ao_manager: ActiveObjectMgr::default(),
            m_guid_generator: GuidGenerator::default(),
            m_active_object_messages: VecDeque::new(),
            m_send_recommended_timer: 0.0,
            m_object_management_timer: 0.0,
            m_active_blocks: ActiveBlockList::default(),
            m_fast_active_block_divider: 1,
            m_nodetimer_timer: 0.0,
            m_active_blocks_mgmt_timer: 0.0,
            m_meta_loaded: false,
            m_shutting_down: false,
            m_game_time: 0,
            m_game_time_fraction_counter: 0.0,
            m_last_clear_objects_time: 0,
            m_recommended_send_interval: 0.1,
            m_max_lag_estimate: 0.1,
            m_cache_active_block_mgmt_interval: active_block_mgmt_interval,
            m_cache_abm_interval: abm_interval.clamp(0.1, 30.0),
            m_cache_nodetimer_interval: nodetimer_interval.clamp(0.1, 1.0),
            m_time_of_day: 0,
            m_time_of_day_speed: 0.0,
            m_day_count: 0,
            m_particle_management_timer: 0.0,
            m_particle_spawners: HashMap::new(),
            m_particle_spawners_id_last_used: 0,
            m_particle_spawner_attachments: HashMap::new(),
            m_active_player_positions: Vec::new(),
            m_added_objects: 0,
            m_abms: Vec::new(),
            m_abm_timer: 0.0,
            m_mod_effector: ModEffector::default(),
        }
    }

    /// `getMap`
    pub fn get_map(&mut self) -> &mut Map {
        &mut self.m_map
    }

    /// `getServerMap` (same object here)
    pub fn get_server_map(&mut self) -> &mut Map {
        &mut self.m_map
    }

    /// `getSendRecommendedInterval`
    pub fn get_send_recommended_interval(&self) -> f32 {
        self.m_recommended_send_interval
    }

    /// `getGUIDGenerator`
    pub fn get_guid_generator(&mut self) -> &mut GuidGenerator {
        &mut self.m_guid_generator
    }

    /// `getGameTime`
    pub fn get_game_time(&self) -> u32 {
        self.m_game_time
    }

    /// `getActiveBlocks`
    pub fn get_active_blocks(&self) -> &std::collections::BTreeSet<V3s16> {
        &self.m_active_blocks.m_list
    }

    /// `getForceloadedBlocks`
    pub fn get_forceloaded_blocks(&mut self) -> &mut std::collections::BTreeSet<V3s16> {
        &mut self.m_active_blocks.m_forceloaded_list
    }

    /// `getMaxLagEstimate` / `reportMaxLagEstimate`
    pub fn get_max_lag_estimate(&self) -> f32 {
        self.m_max_lag_estimate
    }
    pub fn report_max_lag_estimate(&mut self, f: f32) {
        self.m_max_lag_estimate = f;
    }

    /// Environment base: time of day (upstream `Environment::getTimeOfDay` etc.)
    pub fn get_time_of_day(&self) -> u32 {
        self.m_time_of_day
    }
    pub fn set_time_of_day(&mut self, tod: u32) {
        self.m_time_of_day = tod % 24000;
    }
    pub fn get_day_count(&self) -> u32 {
        self.m_day_count
    }

    /// Caller-maintained player positions (players wave).
    pub fn set_active_player_positions(&mut self, positions: Vec<V3s16>) {
        self.m_active_player_positions = positions;
    }

    /// `getBlockStatus`
    pub fn get_block_status(&mut self, blockpos: V3s16) -> BlockStatus {
        if self.m_active_blocks.contains(blockpos) {
            return BlockStatus::Active;
        }
        if self.m_map.get_block_no_create_no_ex(blockpos).is_some() {
            return BlockStatus::Loaded;
        }
        // Upstream also reports `BS_EMERGING` for blocks queued in the
        // EmergeManager; there is no emerge queue in this crate.
        BlockStatus::Unknown
    }

    /// `addParticleSpawner(exptime)`
    pub fn add_particle_spawner(&mut self, exptime: f32) -> u32 {
        // Timers with lifetime 0 do not expire
        let time = if exptime > 0.0 { exptime } else { PARTICLE_SPAWNER_NO_EXPIRY };

        let mut free_id = self.m_particle_spawners_id_last_used;
        loop {
            free_id = free_id.wrapping_add(1);
            if free_id == self.m_particle_spawners_id_last_used {
                return 0; // full
            }
            if free_id != 0 && !self.m_particle_spawners.contains_key(&free_id) {
                break;
            }
        }

        self.m_particle_spawners_id_last_used = free_id;
        self.m_particle_spawners.insert(free_id, time);
        free_id
    }

    /// `addParticleSpawner(exptime, attached_id)`
    pub fn add_particle_spawner_attached(&mut self, exptime: f32, attached_id: u16) -> u32 {
        let id = self.add_particle_spawner(exptime);
        self.m_particle_spawner_attachments.insert(id, attached_id);
        if let Some(obj) = self.get_active_object_rc(attached_id) {
            obj.borrow_mut().attach_particle_spawner(id);
        }
        id
    }

    /// `deleteParticleSpawner`
    pub fn delete_particle_spawner(&mut self, id: u32, remove_from_object: bool) {
        self.m_particle_spawners.remove(&id);
        if let Some(obj_id) = self.m_particle_spawner_attachments.remove(&id) {
            if let Some(sao) = self.get_active_object_rc(obj_id) {
                if remove_from_object {
                    sao.borrow_mut().detach_particle_spawner(id);
                }
            }
        }
    }

    /*
        External ActiveObject interface
    */

    /// `getActiveObject`
    /// Test-only helpers mirroring upstream unittest access.
    #[doc(hidden)]
    pub fn insert_sao_for_unittest(&mut self, id: u16, obj: Rc<RefCell<dyn ServerActiveObject>>) {
        self.m_ao_manager.insert_object_for_unittest(id, obj);
    }

    #[doc(hidden)]
    pub fn set_times_for_unittest(&mut self, game_time: u32, last_clear_objects_time: u32) {
        self.m_game_time = game_time;
        self.m_last_clear_objects_time = last_clear_objects_time;
    }

    #[doc(hidden)]
    pub fn set_meta_loaded_for_unittest(&mut self) {
        self.m_meta_loaded = true;
    }

    pub fn get_active_object_rc(
        &mut self,
        id: u16,
    ) -> Option<Rc<RefCell<dyn ServerActiveObject>>> {
        self.m_ao_manager.get_active_object_rc(id)
    }

    /// `getActiveObject` (read-only access)
    pub fn with_active_object(
        &mut self,
        id: u16,
        f: &mut dyn FnMut(&mut dyn ServerActiveObject),
    ) -> bool {
        match self.m_ao_manager.get_active_object_rc(id) {
            Some(rc) => {
                let mut obj = rc.borrow_mut();
                f(&mut *obj);
                true
            }
            None => false,
        }
    }

    /// `addActiveObject` — If id of object is 0, assigns a free id to it.
    /// Returns the id of the object. Returns 0 if not added and thus deleted.
    pub fn add_active_object(&mut self, object: Rc<RefCell<dyn ServerActiveObject>>) -> u16 {
        // Pre-condition: object must not be None (type system guarantees)
        if self.m_shutting_down {
            eprintln!(
                "ServerEnvironment: refusing to add active object during shutdown: {}",
                object.borrow().get_description()
            );
            return 0;
        }
        self.add_active_object_raw(object, None, 0)
    }

    /// `invalidateActiveObjectObserverCaches`
    pub fn invalidate_active_object_observer_caches(&mut self) {
        self.m_ao_manager.invalidate_active_object_observer_caches();
    }

    /// `updateObjectPos`
    pub fn update_object_pos(&mut self, id: u16, pos: V3f) {
        self.m_ao_manager.update_object_pos(id, pos)
    }

    /// `getObjectsInsideRadius`
    pub fn get_objects_inside_radius(
        &mut self,
        pos: V3f,
        radius: f32,
    ) -> Vec<Rc<RefCell<dyn ServerActiveObject>>> {
        let mut result = Vec::new();
        self.m_ao_manager
            .get_objects_inside_radius(pos, radius, &mut result, &mut |_| true);
        result
    }

    /// `getObjectsInArea`
    pub fn get_objects_in_area(
        &mut self,
        box_: &crate::irr_math::Aabb3f,
    ) -> Vec<Rc<RefCell<dyn ServerActiveObject>>> {
        let mut result = Vec::new();
        self.m_ao_manager
            .get_objects_in_area(box_, &mut result, &mut |_| true);
        result
    }

    /// `getAddedActiveObjectsAroundPos` — without the PlayerSAO wrapper
    pub fn get_added_active_objects(
        &mut self,
        player_pos: V3f,
        player_name: &str,
        radius: f32,
        player_radius: f32,
        current_objects: &HashSet<u16>,
    ) -> Vec<u16> {
        let mut added_objects = Vec::new();
        let player_radius_f = player_radius.max(0.0);
        /*
            Go through the object list,
            - discard removed/deactivated objects,
            - discard objects that are too far away,
            - discard objects that are found in current_objects,
            - discard objects that are not observed by the player.
            - add remaining objects to added_objects
        */
        for id in self.m_ao_manager.ids() {
            let Some(rc) = self.m_ao_manager.get_active_object_rc(id) else {
                continue;
            };
            let mut obj = rc.borrow_mut();

            if obj.common().is_gone() {
                continue;
            }

            let distance_f = obj.get_base_position().get_distance_from(&player_pos);
            if obj.get_type() == ActiveObjectType::Player {
                // Discard if too far
                if distance_f > player_radius_f && player_radius_f != 0.0 {
                    continue;
                }
            } else if distance_f > radius {
                continue;
            }

            if !obj.is_effectively_observed_by(player_name, self) {
                continue;
            }

            // Discard if already on current_objects
            if current_objects.contains(&id) {
                continue;
            }
            // Add to added_objects
            added_objects.push(id);
        }
        added_objects
    }

    /// `getActiveObjectMessage` — Get the next message emitted by some
    /// active object. Returns None if no messages are available.
    pub fn get_active_object_message(&mut self) -> Option<ActiveObjectMessage> {
        self.m_active_object_messages.pop_front()
    }

    /// `forceActivateBlock`
    pub fn force_activate_block(&mut self, blockpos: V3s16) -> bool {
        if self.m_active_blocks.add(blockpos) {
            self.activate_block(blockpos);
            true
        } else {
            false
        }
    }

    /*
        {Active,Loading}BlockModifiers
    */

    /// `ServerEnvironment::addActiveBlockModifier`
    pub fn add_active_block_modifier(
        &mut self,
        abm: Rc<RefCell<dyn ActiveBlockModifier>>,
    ) {
        self.m_abms.push(AbmWithState::new(abm));
    }

    /// `LBMManager` access (via the `ModEffector` facade).
    pub fn lbm_manager(&mut self) -> &mut LbmManager {
        &mut self.m_mod_effector.lbm_mgr
    }

    /*
        Other stuff
    */

    /// `clearObjects`
    pub fn clear_objects(&mut self, mode: ClearObjectsMode) {
        eprintln!("ServerEnvironment::clearObjects(): Removing all active objects");
        let mut marked: Vec<u16> = Vec::new();
        let ids = self.m_ao_manager.ids();
        for id in ids {
            let Some(rc) = self.m_ao_manager.get_active_object_rc(id) else {
                continue;
            };
            let obj_type = rc.borrow().get_type();
            if obj_type == ActiveObjectType::Player {
                continue;
            }
            // Delete static object if block is loaded
            self.delete_static_from_block(id, MOD_REASON_CLEAR_ALL_OBJECTS, true);
            rc.borrow_mut().mark_for_removal(self);
            marked.push(id);
            // Let the next server step delete it when it's safe to do so.
            // (we might be here from inside a Lua callback)
        }

        // Get list of loaded blocks
        let loaded_blocks = self.list_all_loaded_blocks();
        eprintln!(
            "ServerEnvironment::clearObjects(): Done listing all loaded blocks: {}",
            loaded_blocks.len()
        );

        // Get list of loadable blocks
        let loadable_blocks = if mode == ClearObjectsMode::Full {
            self.list_all_loadable_blocks()
        } else {
            loaded_blocks.clone()
        };

        // Grab a reference on each loaded block to avoid unloading it
        for p in &loaded_blocks {
            if let Some(block) = self.m_map.get_block_no_create_no_ex(*p) {
                block.ref_grab();
            }
        }

        // Remove objects in all loadable blocks
        let mut _num_blocks_checked = 0usize;
        let mut num_blocks_cleared = 0usize;
        let mut num_objs_cleared = 0u32;
        for p in &loadable_blocks {
            let Some(block) = self.m_map.emerge_block(*p, false) else {
                eprintln!(
                    "ServerEnvironment::clearObjects(): Failed to emerge block ({},{},{})",
                    p.x, p.y, p.z
                );
                continue;
            };

            let num_cleared = block.clear_objects();
            if num_cleared > 0 {
                num_objs_cleared += num_cleared;
                num_blocks_cleared += 1;
            }
            _num_blocks_checked += 1;
        }
        self.m_map.unload_unreferenced_blocks(None);

        // Drop references that were added above
        for p in &loaded_blocks {
            if let Some(block) = self.m_map.get_block_no_create_no_ex(*p) {
                block.ref_drop();
            }
        }

        self.m_last_clear_objects_time = self.m_game_time;

        eprintln!(
            "Finished clearing {} objects in {} blocks",
            num_objs_cleared, num_blocks_cleared
        );
    }

    /// `deactivateBlocksAndObjects` — to be called before destructor
    pub fn deactivate_blocks_and_objects(&mut self) {
        // Prevent any funny business from happening in case further
        // callbacks try to add new objects.
        self.m_shutting_down = true;

        // Clear active block list.
        // This makes the next code delete all active objects.
        self.m_active_blocks.clear();

        self.deactivate_far_objects(true);
    }

    /// `setStaticForActiveObjectsInBlock`
    pub fn set_static_for_active_objects_in_block(&mut self, blockpos: V3s16, static_exists: bool, static_block: V3s16) {
        let ids: Vec<u16> = {
            let Some(block) = self.m_map.get_block_no_create_no_ex(blockpos) else {
                return;
            };
            block.m_static_objects.get_all_actives().keys().copied().collect()
        };

        for id in ids {
            let Some(sao) = self.m_ao_manager.get_active_object_rc(id) else {
                // If this ever happens, there must be some kind of nasty bug.
                eprintln!(
                    "ServerEnvironment::setStaticForObjectsInBlock(): Object from MapBlock::m_static_objects::m_active not found in m_active_objects"
                );
                continue;
            };
            sao.borrow_mut().common_mut().m_static_exists = static_exists;
            sao.borrow_mut().common_mut().m_static_block = static_block;
        }
    }

    /*
        Environment base behavior
    */

    /// `Environment::stepTimeOfDay` (simplified)
    pub fn step_time_of_day(&mut self, dtime: f32) {
        let speed = self.m_time_of_day_speed * 24.0 / 60.0;
        let old_tod = self.m_time_of_day as f32;
        self.m_time_of_day = ((self.m_time_of_day as f32 + dtime * speed) as u32) % 24000;
        let delta = (self.m_time_of_day as f32 - old_tod).abs();
        if (self.m_time_of_day as f32) < old_tod {
            self.m_day_count += 1;
        }
        let _ = delta;
    }

    /*
        This makes stuff happen
    */

    /// `ServerEnvironment::step`
    pub fn step(&mut self, dtime: f32) {
        /* Step time of day */
        self.step_time_of_day(dtime);

        // Upstream reads `dedicated_server_step`; the caller passes it as
        // the step quantum, so the recommended send interval tracks it.
        self.m_recommended_send_interval = dtime;

        /*
            Increment game time
        */
        {
            self.m_game_time_fraction_counter += dtime;
            let inc_i = self.m_game_time_fraction_counter as u32;
            self.m_game_time += inc_i;
            self.m_game_time_fraction_counter -= inc_i as f32;
        }

        /*
            Manage active block list
        */
        // (IntervalLimiter inlined)
        let mgmt_due = {
            self.m_active_blocks_mgmt_timer += dtime;
            let interval =
                self.m_cache_active_block_mgmt_interval / self.m_fast_active_block_divider as f32;
            if self.m_active_blocks_mgmt_timer >= interval {
                self.m_active_blocks_mgmt_timer -= interval;
                true
            } else {
                false
            }
        };
        if mgmt_due {
            /*
                Update list of active blocks, collecting changes
            */
            let mut blocks_removed = std::collections::BTreeSet::new();
            let mut blocks_added = std::collections::BTreeSet::new();
            let mut extra_blocks_added = std::collections::BTreeSet::new();
            // active_object_range handling (view cone) is a players-wave item
            let active_block_range = 2i16; // upstream default active_block_range
            let active_object_range = 8i16; // upstream default active_object_send_range_blocks
            let player_positions = self.m_active_player_positions.clone();
            self.m_active_blocks.update(
                &player_positions,
                active_block_range,
                active_object_range,
                &mut blocks_removed,
                &mut blocks_added,
                &mut extra_blocks_added,
            );

            /*
                Handle removed blocks
            */

            // Convert active objects that are no more in active blocks to
            // static
            self.deactivate_far_objects(false);

            for p in &blocks_removed {
                if let Some(block) = self.m_map.get_block_no_create_no_ex(*p) {
                    // Set current time as timestamp (and let it set ChangedFlag)
                    block.set_timestamp(self.m_game_time);
                }
            }

            /*
                Handle added blocks
            */

            for p in &blocks_added {
                let block = self.m_map.emerge_block(*p, true);
                let Some(block) = block else {
                    self.m_active_blocks.remove(*p);
                    continue;
                };
                let pos = block.get_pos();
                let _ = &block; // upstream: block dropped at end of scope
                self.activate_block(pos);
            }

            for p in &extra_blocks_added {
                // only activate if the block is already loaded
                let block = self.m_map.get_block_no_create_no_ex(*p);
                let Some(block) = block else {
                    self.m_active_blocks.remove(*p);
                    continue;
                };
                let pos = block.get_pos();
                let _ = &block; // upstream: block dropped at end of scope
                self.activate_block(pos);
            }

            if self.m_fast_active_block_divider > 1 {
                self.m_fast_active_block_divider -= 1;
            }
        }

        /*
            Mess around in active blocks — node timers
        */
        self.m_nodetimer_timer += dtime;
        if self.m_nodetimer_timer >= self.m_cache_nodetimer_interval {
            self.m_nodetimer_timer -= self.m_cache_nodetimer_interval;
            let dtime = self.m_cache_nodetimer_interval;

            let positions: Vec<V3s16> = self.m_active_blocks.m_list.iter().copied().collect();
            for p in positions {
                let Some(block) = self.m_map.get_block_no_create_no_ex(p) else {
                    continue;
                };

                // Reset block usage timer
                block.reset_usage_timer();

                // Set current time as timestamp
                block.set_timestamp_no_changed_flag(self.m_game_time);
                // If the block timestamp has changed considerably, mark it to
                // be re-saved.
                // C++ u32 arithmetic wraps; BLOCK_TIMESTAMP_UNDEFINED
                // (u32::MAX) + diff must wrap too.
                if block.get_timestamp()
                    > block
                        .get_disk_timestamp()
                        .wrapping_add(BLOCK_RESAVE_TIMESTAMP_DIFF)
                {
                    block.raise_modified(MOD_STATE_WRITE_AT_UNLOAD, MOD_REASON_BLOCK_EXPIRED);
                }

                // Run node timers
                let script = self.m_script.as_mut();
                block.step(dtime, &mut |p, _n, t: &NodeTimer| {
                    script.node_on_timer(p, t.elapsed, t.timeout)
                });
            }
        }

        /*
            Mess around in active blocks — ABMs
        */
        self.m_abm_timer += dtime;
        if self.m_abm_timer >= self.m_cache_abm_interval {
            self.m_abm_timer -= self.m_cache_abm_interval;
            let dtime_s = self.m_cache_abm_interval;

            let mut blocks_scanned = 0i32;
            let mut abms_run = 0i32;
            let mut blocks_cached = 0i32;
            let mut abms: Vec<AbmWithState> = std::mem::take(&mut self.m_abms);
            let gd = Rc::clone(self.m_map.gamedef());
            let handler = AbmHandler::new(&mut abms, dtime_s, &gd, true);
            self.m_abms = abms;

            let positions: Vec<V3s16> = self.m_active_blocks.m_abm_list.iter().copied().collect();
            for p in positions {
                if self.m_map.get_block_no_create_no_ex(p).is_none() {
                    continue;
                }
                handler.apply(self, p, &mut blocks_scanned, &mut abms_run, &mut blocks_cached);
            }
        }

        // (ABM handling wired above — see blockmodifier.rs)

        /*
            Step script environment (run global on_step())
        */
        self.m_script.environment_step(dtime);

        /*
            Step active objects
        */
        {
            // This helps the objects to send data at the same time
            let mut send_recommended = false;
            self.m_send_recommended_timer += dtime;
            if self.m_send_recommended_timer > self.get_send_recommended_interval() {
                self.m_send_recommended_timer -= self.get_send_recommended_interval();
                send_recommended = true;
            }

            let ids = self.m_ao_manager.ids();
            let env: &mut ServerEnvironment = self;
            for id in ids {
                let Some(rc) = env.m_ao_manager.get_active_object_rc(id) else {
                    continue;
                };
                if rc.borrow().common().is_gone() {
                    continue;
                }

                // Step object
                let mut obj = rc.borrow_mut();
                obj.step(env, dtime, send_recommended);
                // Read messages from object
                let mut queue = std::mem::take(&mut env.m_active_object_messages);
                obj.dump_aom_messages_to_queue(&mut queue);
                env.m_active_object_messages = queue;
            }
        }

        /*
            Manage active objects
        */
        self.m_object_management_timer += dtime;
        if self.m_object_management_timer >= 0.5 {
            self.m_object_management_timer -= 0.5;
            self.remove_removed_objects();
        }

        /*
            Manage particle spawner expiration
        */
        let env = self;
        env.m_particle_management_timer += dtime;
        if env.m_particle_management_timer >= 1.0 {
            env.m_particle_management_timer -= 1.0;
            let mut expired = Vec::new();
            for (id, time) in env.m_particle_spawners.iter_mut() {
                // non expiring spawners
                if *time == PARTICLE_SPAWNER_NO_EXPIRY {
                    continue;
                }
                *time -= 1.0;
                if *time <= 0.0 {
                    expired.push(*id);
                }
            }
            for id in expired {
                env.delete_particle_spawner(id, true);
            }
        }
    }

    /// `saveMeta`
    pub fn save_meta(&mut self, world_path: &str) -> Result<(), MetaError> {
        if !self.m_meta_loaded {
            return Ok(());
        }

        let path = format!("{}/env_meta.txt", world_path);

        let content = format!(
            "game_time = {}\n\
             time_of_day = {}\n\
             last_clear_objects_time = {}\n\
             lbm_introduction_times_version = 1\n\
             lbm_introduction_times =\n\
             day_count = {}\n\
             EnvArgsEnd\n",
            self.m_game_time,
            self.m_time_of_day,
            self.m_last_clear_objects_time,
            self.m_day_count
        );
        std::fs::write(&path, content).map_err(|_| MetaError::WriteFailed)?;
        Ok(())
    }

    /// `loadMeta`
    pub fn load_meta(&mut self, world_path: &str) -> Result<(), MetaError> {
        if self.m_meta_loaded {
            return Err(MetaError::AlreadyLoaded);
        }
        self.m_meta_loaded = true;

        let path = format!("{}/env_meta.txt", world_path);

        let content = match std::fs::read_to_string(&path) {
            Ok(c) => c,
            Err(_) => {
                // If file doesn't exist, load default environment metadata
                self.load_default_meta();
                return Ok(());
            }
        };

        let mut game_time: Option<u32> = None;
        let mut last_clear_objects_time = 0u32;
        let mut time_of_day: Option<u32> = None;
        let mut day_count = 0u32;
        for line in content.lines() {
            let line = line.trim();
            if line == "EnvArgsEnd" {
                break;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let value = value.trim();
            match key.trim() {
                "game_time" => game_time = value.parse().ok(),
                "time_of_day" => time_of_day = value.parse().ok(),
                "last_clear_objects_time" => last_clear_objects_time = value.parse().unwrap_or(0),
                "day_count" => day_count = value.parse().unwrap_or(0),
                _ => {}
            }
        }

        // Getting this is crucial, otherwise timestamps are useless
        self.m_game_time = game_time.ok_or(MetaError::NoGameTime)?;

        // if it's missing for some reason, set early morning
        self.set_time_of_day(time_of_day.unwrap_or(5250));

        // If missing, do as if clearObjects was never called
        self.m_last_clear_objects_time = last_clear_objects_time;
        self.m_day_count = day_count;

        Ok(())
    }

    /// called if env_meta.txt doesn't exist (e.g. new world)
    fn load_default_meta(&mut self) {
        // Upstream also resets the LBM manager here; LBMs are not ported.
    }

    /*
        ************ Private methods *************
    */

    #[allow(dead_code)] // used by later waves (PlayerSAO / script integration)
    fn m_script_mut(&mut self) -> &mut Box<dyn ServerEnvironmentScript> {
        &mut self.m_script
    }

    /// `addActiveObjectRaw`
    pub fn add_active_object_raw(
        &mut self,
        object: Rc<RefCell<dyn ServerActiveObject>>,
        from_static: Option<&StaticObject>,
        dtime_s: u32,
    ) -> u16 {
        if !self.m_ao_manager.register_sao(Rc::clone(&object)) {
            return 0;
        }
        // register_sao assigns a fresh id when needed (upstream reads the id
        // after registerObject as well)
        let id = object.borrow().get_id();

        // Register reference in scripting api (must be done before post-init)
        self.m_script.add_object_reference(id);

        // Post-initialize object
        // Note that this can change the value of isStaticAllowed() in case of
        // LuaEntitySAO
        object.borrow_mut().added_to_environment(self, dtime_s);

        let (static_exists, static_block, base_position, static_allowed) = {
            let obj = object.borrow();
            let c = obj.common();
            (
                c.m_static_exists,
                c.m_static_block,
                c.m_base_position,
                obj.is_static_allowed(),
            )
        };

        // Activate object
        if static_exists {
            let Some(from_static) = from_static else {
                // sanity check failed (upstream sanity_check)
                return 0;
            };
            /*
             * Note: Don't check isStaticAllowed() here. If an object has
             * static data when it shouldn't, we still need to activate it so
             * the static data can be properly removed.
             */
            let blockpos = static_block;
            let block = self.m_map.emerge_block(blockpos, true);
            if let Some(block) = block {
                block.m_static_objects.set_active(id, from_static.clone());
            } else {
                eprintln!(
                    "ServerEnvironment::addActiveObjectRaw(): object was supposed to be in block ({}, {}, {}), but this block disappeared.",
                    blockpos.x, blockpos.y, blockpos.z
                );
                object.borrow_mut().common_mut().m_static_exists = false;
            }
        }
        // Add static data to block
        else if static_allowed {
            let objectpos = base_position;
            let s_obj = self.make_static_object(&object, objectpos);
            // Add to the block where the object is located in
            let blockpos = get_node_block_pos(float_to_int(objectpos, BS));
            let block = self.m_map.emerge_block(blockpos, true);
            if let Some(block) = block {
                block.m_static_objects.set_active(id, s_obj);
                let mut obj = object.borrow_mut();
                obj.common_mut().m_static_exists = true;
                obj.common_mut().m_static_block = blockpos;

                block.raise_modified(MOD_STATE_WRITE_NEEDED, MOD_REASON_ADD_ACTIVE_OBJECT_RAW);
            } else {
                let p = float_to_int(objectpos, BS);
                eprintln!(
                    "ServerEnvironment::addActiveObjectRaw(): could not emerge block ({}, {}, {}) for storing id={} statically",
                    p.x, p.y, p.z, id
                );
                // clean in case of error
                object.borrow_mut().mark_for_removal(self);
                self.process_active_object_remove(id);
                self.m_ao_manager.remove_object(id);
                return 0;
            }
        }

        let object = object.borrow();
        object.get_id()
    }

    /// `StaticObject(const ServerActiveObject *s_obj, const v3f &pos_)`
    fn make_static_object(
        &mut self,
        obj: &Rc<RefCell<dyn ServerActiveObject>>,
        pos: V3f,
    ) -> StaticObject {
        let (type_, data) = {
            let o = obj.borrow();
            let mut data = String::new();
            // assert(s_obj->isStaticAllowed()) — callers guarantee this
            o.get_static_data(self, &mut data);
            (o.get_type(), data)
        };
        StaticObject::new(type_ as u8, pos, data)
    }

    /// `removeRemovedObjects` — remove objects that satisfy
    /// (isGone() && m_known_by_count==0)
    ///
    /// WARNING: only safe to call if you can ensure that no code is left
    /// holding pointers to any SAO.
    pub fn remove_removed_objects(&mut self) {
        let mut to_delete: Vec<u16> = Vec::new();
        let ids = self.m_ao_manager.ids();
        for id in ids {
            let Some(rc) = self.m_ao_manager.get_active_object_rc(id) else {
                continue;
            };
            let (gone, pending_removal, known_by_count) = {
                let obj = rc.borrow();
                let c = obj.common();
                (c.is_gone(), c.is_pending_removal(), c.m_known_by_count)
            };

            /*
                We will handle objects marked for removal or deactivation
            */
            if !gone {
                continue;
            }

            /*
                Delete static data from block if removed
            */
            if pending_removal {
                self.delete_static_from_block(id, MOD_REASON_REMOVE_OBJECTS_REMOVE, false);
            }

            // If still known by clients, don't actually remove. On some
            // future invocation this will be 0, which is when removal will
            // continue.
            if known_by_count > 0 {
                continue;
            }

            /*
                Move static data from active to stored if deactivated
            */
            if !pending_removal {
                self.finish_deactivation(id);
            }

            self.process_active_object_remove(id);

            // Delete
            to_delete.push(id);
        }

        for id in to_delete {
            self.m_ao_manager.remove_object(id);
        }
    }

    /// `createSAO`
    fn create_sao(
        &mut self,
        type_: ActiveObjectType,
        pos: V3f,
        data: &str,
    ) -> Option<Rc<RefCell<dyn ServerActiveObject>>> {
        match type_ {
            ActiveObjectType::LuaEntity => {
                let sao = LuaEntitySao::from_static_data(self, pos, data).ok()?;
                Some(Rc::new(RefCell::new(sao)))
            }
            _ => {
                eprintln!(
                    "ServerActiveObject: No factory for type={}",
                    type_ as u8
                );
                None
            }
        }
    }

    /// `activateObjects` — Convert stored objects from blocks near the
    /// players to active.
    pub fn activate_objects(&mut self, blockpos: V3s16, dtime_s: u32) {
        if self.m_shutting_down {
            return;
        }

        let block_pos_ok = {
            let Some(block) = self.m_map.get_block_no_create_no_ex(blockpos) else {
                return;
            };
            block.on_objects_activation()
        };
        if !block_pos_ok {
            return;
        }

        // Activate stored objects
        let Some(block) = self.m_map.get_block_no_create_no_ex(blockpos) else {
            return;
        };
        let stored: Vec<StaticObject> = block.m_static_objects.get_all_stored().to_vec();
        let mut new_stored: Vec<StaticObject> = Vec::new();
        for s_obj in &stored {
            // Create an active object from the data
            let Some(obj) = self.create_sao(
                ActiveObjectType::from_u8(s_obj.r#type),
                s_obj.pos,
                &s_obj.data,
            ) else {
                eprintln!(
                    "ServerEnvironment::activateObjects(): failed to create active object from static object in block ({}, {}, {}) type={} data:",
                    blockpos.x, blockpos.y, blockpos.z, s_obj.r#type
                );
                new_stored.push(s_obj.clone());
                continue;
            };

            obj.borrow_mut().common_mut().m_static_exists = true;
            obj.borrow_mut().common_mut().m_static_block = blockpos;

            // This will also add the object to the active static list
            let ok = self.add_active_object_raw(obj, Some(s_obj), dtime_s) != 0;
            let _ = ok;

            // callbacks could invalidate this block
            let orphan = self
                .m_map
                .get_block_no_create_no_ex(blockpos)
                .map(|b| b.is_orphan())
                .unwrap_or(true);
            if orphan {
                return;
            }
        }

        // Clear stored list
        // Add leftover failed stuff to stored list
        if let Some(block) = self.m_map.get_block_no_create_no_ex(blockpos) {
            block.m_static_objects.clear_stored();
            for s_obj in &new_stored {
                block.m_static_objects.push_stored(s_obj.clone());
            }
        }

        /*
            Note: Block hasn't really been modified here.
            The objects have just been activated and moved from the stored
            static list to the active static list.
            As such, the block is essentially the same.
            Thus, do not call block->raiseModified(MOD_STATE_WRITE_NEEDED).
            Otherwise there would be a huge amount of unnecessary I/O.
        */
    }

    /// `activateBlock`
    pub fn activate_block(&mut self, blockpos: V3s16) {
        let Some(block) = self.m_map.get_block_no_create_no_ex(blockpos) else {
            return;
        };
        // Reset usage timer immediately, otherwise a block that becomes
        // active again at around the same time as it would normally be
        // unloaded will get unloaded incorrectly.
        block.reset_usage_timer();

        // Get time difference
        let mut dtime_s: u32 = 0;
        let stamp = block.get_timestamp();
        if self.m_game_time > stamp && stamp != BLOCK_TIMESTAMP_UNDEFINED {
            dtime_s = self.m_game_time - stamp;
        }

        // Remove stored static objects if clearObjects was called since
        // block's timestamp. Note that non-generated blocks may still have
        // stored static objects.
        if stamp != BLOCK_TIMESTAMP_UNDEFINED && stamp < self.m_last_clear_objects_time {
            block.m_static_objects.clear_stored();
            // do not set changed flag to avoid unnecessary mapblock writes
        }

        // Set current time as timestamp
        block.set_timestamp_no_changed_flag(self.m_game_time);
        let _ = &block; // upstream: block dropped at end of scope

        // Activate stored objects
        self.activate_objects(blockpos, dtime_s);

        // Run LBMs. The stamp captured above (the block's deactivation
        // time) gates which LBMs are drained here ("queued LBM" processing);
        // the timestamp itself was already updated to m_game_time above.
        {
            let stamp = if stamp == BLOCK_TIMESTAMP_UNDEFINED { 0 } else { stamp };
            if self.m_mod_effector.lbm_mgr.is_query_mode() {
                let mut effector = std::mem::take(&mut self.m_mod_effector);
                effector
                    .lbm_mgr
                    .apply_lbms(self, blockpos, stamp, dtime_s as f32);
                self.m_mod_effector = effector;
            }
        }

        // Run node timers
        if let Some(block) = self.m_map.get_block_no_create_no_ex(blockpos) {
            let script = self.m_script.as_mut();
            block.step(dtime_s as f32, &mut |p, _n, t: &NodeTimer| {
                script.node_on_timer(p, t.elapsed, t.timeout)
            });
        }
    }

    /// `deactivateFarObjects` — Convert objects that are not standing inside
    /// active blocks to static.
    ///
    /// If m_known_by_count != 0, active object is not deleted, but static
    /// data is still updated.
    ///
    /// If force_delete is set, active object is deleted nevertheless. It
    /// shall only be set so in the destructor of the environment.
    pub fn deactivate_far_objects(&mut self, force_delete_in: bool) {
        let mut to_delete: Vec<u16> = Vec::new();

        let ids = self.m_ao_manager.ids();
        for id in ids {
            let Some(rc) = self.m_ao_manager.get_active_object_rc(id) else {
                continue;
            };

            let mut force_delete = force_delete_in;

            let (should_unload, gone, objectpos, static_allowed, static_exists, static_block) = {
                let obj = rc.borrow();
                let c = obj.common();
                (
                    obj.should_unload(),
                    c.is_gone(),
                    c.m_base_position,
                    obj.is_static_allowed(),
                    c.m_static_exists,
                    c.m_static_block,
                )
            };

            // Do not deactivate if disallowed
            if !force_delete && !should_unload {
                continue;
            }

            // removeRemovedObjects() is responsible for these
            if !force_delete && gone {
                continue;
            }

            // The block in which the object resides in
            let blockpos_o = get_node_block_pos(float_to_int(objectpos, BS));

            // If object's static data is stored in a deactivated block or it
            // has moved a bunch then re-save to the block in which the
            // object is now located in. This only applies if the object is
            // in a currently active block, since deactivating is handled by
            // the code further below.
            if !force_delete
                && static_allowed
                && static_exists
                && self.m_active_blocks.contains(blockpos_o)
                && (!self.m_active_blocks.contains(static_block)
                    || {
                    let d = blockpos_o - static_block;
                    (d.x * d.x + d.y * d.y + d.z * d.z) as i32
                }
                        >= ACTIVE_OBJECT_RESAVE_DISTANCE_SQ)
            {
                // Delete from block where object was located
                self.delete_static_from_block(id, MOD_REASON_STATIC_DATA_REMOVED, false);

                let s_obj = self.make_static_object(&rc, objectpos);
                // Save to block where object is located
                self.save_static_to_block(blockpos_o, id, &rc, &s_obj, MOD_REASON_STATIC_DATA_ADDED);

                continue;
            }

            // If block is still active, don't remove
            let still_active = if static_allowed {
                self.m_active_blocks.contains(blockpos_o)
            } else {
                self.m_map.get_block_no_create_no_ex(blockpos_o).is_some()
            };
            if !force_delete && still_active {
                continue;
            }

            // If known by some client, don't immediately delete.
            let pending_delete = rc.borrow().common().m_known_by_count > 0 && !force_delete;

            /*
                Update the static data
            */
            if gone {
                // This is only reached during shutdown.
                if !force_delete {
                    // sanity check
                    continue;
                }
                let pending_removal = rc.borrow().common().is_pending_removal();
                if pending_removal {
                    // In normal operation, when an object is marked for
                    // removal, its static data is deleted by the next call
                    // to removeRemovedObjects(). But if shutdown happens
                    // first, the static data still exists here. Delete it
                    // the same way.
                    self.delete_static_from_block(id, MOD_REASON_REMOVE_OBJECTS_REMOVE, false);
                } else {
                    // The object was previously marked for deactivation but
                    // kept around because it was known to a client. Now we're
                    // force-deleting it, so move its static data from the
                    // active list to the stored list.
                    self.finish_deactivation(id);
                }
            } else if static_allowed {
                // Create new static object
                let s_obj = self.make_static_object(&rc, objectpos);

                let mut stays_in_same_block = false;
                let mut data_changed = true;

                // Check if static data has changed considerably
                if static_exists {
                    if static_block == blockpos_o {
                        stays_in_same_block = true;
                    }

                    if let Some(block) = self.m_map.emerge_block(static_block, false) {
                        if let Some(static_old) = block.m_static_objects.get_all_actives().get(&id)
                        {
                            let save_movem = rc.borrow().get_minimum_saved_movement();

                            if static_old.data == s_obj.data
                                && (static_old.pos - objectpos).length() < save_movem
                            {
                                data_changed = false;
                            }
                        } else {
                            eprintln!(
                                "ServerEnvironment::deactivateFarObjects(): id={} m_static_exists=true but static data doesn't actually exist in ({}, {}, {})",
                                id, static_block.x, static_block.y, static_block.z
                            );
                        }
                    }
                }

                /*
                    While changes are always saved, blocks are only marked as
                    modified if the object has moved or different staticdata.
                    (see above)
                */
                let shall_be_written = !stays_in_same_block || data_changed;
                let reason = if shall_be_written {
                    MOD_REASON_STATIC_DATA_CHANGED
                } else {
                    MOD_REASON_UNKNOWN
                };

                // Delete old static object
                self.delete_static_from_block(id, reason, false);

                // Add to the block where the object is located in
                let blockpos = get_node_block_pos(float_to_int(objectpos, BS));

                // If pending, save to active list, otherwise save to stored list.
                let store_id = if pending_delete { id } else { 0 };
                if !self.save_static_to_block(blockpos, store_id, &rc, &s_obj, reason) {
                    force_delete = true;
                }
            } else {
                // If the object has static data but shouldn't we need to get
                // rid of it.
                self.delete_static_from_block(id, MOD_REASON_STATIC_DATA_REMOVED, false);
            }

            // Regardless of what happens to the object at this point,
            // deactivate it first. This ensures that LuaEntity
            // on_deactivate is always called.
            rc.borrow_mut().mark_for_deactivation(self);

            // If known by some client, don't delete yet.
            if pending_delete && !force_delete {
                continue;
            }

            self.process_active_object_remove(id);

            // Delete active object
            to_delete.push(id);
        }

        for id in to_delete {
            self.m_ao_manager.remove_object(id);
        }
    }

    /// `deleteStaticFromBlock`
    pub fn delete_static_from_block(&mut self, id: u16, mod_reason: u32, no_emerge: bool) {
        let (static_exists, static_block) = {
            let Some(rc) = self.m_ao_manager.get_active_object_rc(id) else {
                return;
            };
            let b = rc.borrow();
            let c = b.common();
            (c.m_static_exists, c.m_static_block)
        };
        if !static_exists {
            return;
        }

        let block = if no_emerge {
            self.m_map.get_block_no_create_no_ex(static_block)
        } else {
            self.m_map.emerge_block(static_block, false)
        };
        let Some(block) = block else {
            if !no_emerge {
                eprintln!(
                    "ServerEnv: Failed to emerge block ({}, {}, {}) when deleting static data of object from it. id={}",
                    static_block.x, static_block.y, static_block.z, id
                );
            }
            return;
        };

        block.m_static_objects.remove(id);
        if mod_reason != MOD_REASON_UNKNOWN {
            // Do not mark as modified if requested
            block.raise_modified(MOD_STATE_WRITE_NEEDED, mod_reason);
        }

        if let Some(rc) = self.m_ao_manager.get_active_object_rc(id) {
            rc.borrow_mut().common_mut().m_static_exists = false;
        }
    }

    /// `saveStaticToBlock`
    pub fn save_static_to_block(&mut self, blockpos: V3s16, store_id: u16, obj: &Rc<RefCell<dyn ServerActiveObject>>, s_obj: &StaticObject, mod_reason: u32) -> bool {
        let Some(block) = self.m_map.emerge_block(blockpos, true) else {
            eprintln!(
                "ServerEnv: Failed to emerge block when saving static data of object to it. id={}",
                store_id
            );
            return false;
        };

        if !block.save_static_object(store_id, s_obj.clone(), mod_reason) {
            return false;
        }

        let mut o = obj.borrow_mut();
        o.common_mut().m_static_exists = true;
        o.common_mut().m_static_block = blockpos;

        true
    }

    /// `finishDeactivation` — Moves static data from active list to stored list
    fn finish_deactivation(&mut self, id: u16) {
        let static_block = {
            let Some(rc) = self.m_ao_manager.get_active_object_rc(id) else {
                return;
            };
            let b = rc.borrow();
            b.common().m_static_block
        };
        if let Some(block) = self.m_map.emerge_block(static_block, false) {
            if !block.store_active_object(id) {
                eprintln!(
                    "ServerEnvironment::finishDeactivation(): id={} m_static_exists=true but static data doesn't actually exist in ({}, {}, {})",
                    id, static_block.x, static_block.y, static_block.z
                );
            }
        } else {
            eprintln!(
                "Failed to emerge block from which an object to be deactivated was loaded from. id={}",
                id
            );
        }
    }

    /// `processActiveObjectRemove`
    fn process_active_object_remove(&mut self, id: u16) {
        // markForRemoval or markForDeactivation should have been called
        // before — not because it's strictly necessary but because the Lua
        // callback is bound to that.

        // Tell the object about removal
        if let Some(rc) = self.m_ao_manager.get_active_object_rc(id) {
            rc.borrow_mut().removing_from_environment(self);
        }
        // Deregister in scripting api
        self.m_script.remove_object_reference(id);
    }

    /// `listAllLoadedBlocks`
    pub fn list_all_loaded_blocks(&mut self) -> Vec<V3s16> {
        let mut out = Vec::new();
        for (p2d, sector) in self.m_map.sectors().iter() {
            for block in sector.get_blocks() {
                let y = block.get_pos().y;
                out.push(V3s16::new(p2d.x, y, p2d.y));
            }
        }
        out
    }

    /// `listAllLoadableBlocks` — for the in-memory map slice every loaded
    /// block is loadable (databases do not retain unloaded block lists in
    /// this slice; the SQLite/Files database wave exposes them there).
    pub fn list_all_loadable_blocks(&mut self) -> Vec<V3s16> {
        self.list_all_loaded_blocks()
    }
}

/// `BlockStatus` — sorted by how ready a mapblock is
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum BlockStatus {
    Unknown,
    Emerging,
    Loaded,
    /// always highest value
    Active,
}

/// env_meta.txt errors
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MetaError {
    WriteFailed,
    AlreadyLoaded,
    NoGameTime,
}

/// `floatToInt` (upstream util/numeric.h)
pub fn float_to_int(v: V3f, d: f32) -> V3s16 {
    V3s16::new((v.x / d).floor() as i16, (v.y / d).floor() as i16, (v.z / d).floor() as i16)
}

impl ActiveObjectType {
    pub fn from_u8(v: u8) -> ActiveObjectType {
        match v {
            1 => ActiveObjectType::Test,
            7 => ActiveObjectType::LuaEntity,
            100 => ActiveObjectType::Player,
            101 => ActiveObjectType::Generic,
            _ => ActiveObjectType::Invalid,
        }
    }
}

impl SaoEnvApi for ServerEnvironment {
    fn get_active_object_rc(&mut self, id: u16) -> Option<Rc<RefCell<dyn ServerActiveObject>>> {
        self.m_ao_manager.get_active_object_rc(id)
    }

    fn update_object_pos(&mut self, id: u16, pos: V3f) {
        self.m_ao_manager.update_object_pos(id, pos)
    }

    fn script(&mut self) -> &mut dyn ServerEnvironmentScript {
        self.m_script.as_mut()
    }

    fn next_guid(&mut self) -> MyGuid {
        self.m_guid_generator.next()
    }

    fn get_send_recommended_interval(&self) -> f32 {
        self.m_recommended_send_interval
    }

    fn delete_particle_spawner(&mut self, id: u32, remove_from_object: bool) {
        ServerEnvironment::delete_particle_spawner(self, id, remove_from_object)
    }
}
