//! MapBlock (upstream: src/mapblock.{h,cpp}), the modified-state constants
//! (upstream: src/modifiedstate.h) and the position helpers on v3s16.
//!
//! The upstream `IGameDef` interface is modeled as the [`GameDef`] trait;
//! blocks hold a `Rc<RefCell<dyn GameDef>>` where upstream holds a pointer.

// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2013 celeron55, Perttu Ahola <celeron55@gmail.com>

use std::cell::RefCell;
use std::rc::Rc;

use crate::irr_math::{V3f, V3s16};
use crate::metadata::InventoryHandle;
use crate::mapnode::{MapNode, ContentT, LightBank, CONTENT_AIR, CONTENT_IGNORE, CONTENT_MAX};
use crate::metadata::NodeMetadataList;
use crate::nameidmapping::NameIdMapping;
use crate::nodedef::{NodeDefManager, ContentFeatures};
use crate::nodetimer::{NodeTimer, NodeTimerList};
use crate::staticobject::StaticObjectList;
use crate::serialization::{
    compress, decompress, ser_ver_supported_read, ser_ver_supported_write, Reader, Writer,
    SerializationError,
};

pub const MAP_BLOCKSIZE: u32 = 16;
/// `BLOCK_TIMESTAMP_UNDEFINED` — means there is no timestamp.
pub const BLOCK_TIMESTAMP_UNDEFINED: u32 = 0xffffffff;

/// Upstream: src/constants.h `MAX_MAP_GENERATION_LIMIT`.
pub const MAX_MAP_GENERATION_LIMIT: i32 = 31007;

/// `BS` (upstream: src/constants.h)
pub const BS: f32 = 10.0;

/// `MOD_STATE_*` (upstream: src/modifiedstate.h)
pub const MOD_STATE_CLEAN: u16 = 0;
pub const MOD_STATE_WRITE_AT_UNLOAD: u16 = 1;
pub const MOD_STATE_WRITE_NEEDED: u16 = 2;

/// `ModReason` flags (upstream: src/mapblock.h)
pub const MOD_REASON_UNKNOWN: u32 = 1 << 0;
pub const MOD_REASON_SET_IS_UNDERGROUND: u32 = 1 << 1;
pub const MOD_REASON_SET_LIGHTING_COMPLETE: u32 = 1 << 2;
pub const MOD_REASON_SET_GENERATED: u32 = 1 << 3;
pub const MOD_REASON_SET_NODE: u32 = 1 << 4;
pub const MOD_REASON_SET_TIMESTAMP: u32 = 1 << 5;
pub const MOD_REASON_REPORT_META_CHANGE: u32 = 1 << 6;
pub const MOD_REASON_CLEAR_ALL_OBJECTS: u32 = 1 << 7;
pub const MOD_REASON_BLOCK_EXPIRED: u32 = 1 << 8;
pub const MOD_REASON_ADD_ACTIVE_OBJECT_RAW: u32 = 1 << 9;
pub const MOD_REASON_REMOVE_OBJECTS_REMOVE: u32 = 1 << 10;
pub const MOD_REASON_REMOVE_OBJECTS_DEACTIVATE: u32 = 1 << 11;
pub const MOD_REASON_TOO_MANY_OBJECTS: u32 = 1 << 12;
pub const MOD_REASON_STATIC_DATA_ADDED: u32 = 1 << 13;
pub const MOD_REASON_STATIC_DATA_REMOVED: u32 = 1 << 14;
pub const MOD_REASON_STATIC_DATA_CHANGED: u32 = 1 << 15;
pub const MOD_REASON_EXPIRE_IS_AIR: u32 = 1 << 16;
pub const MOD_REASON_VMANIP: u32 = 1 << 17;

/// `modified_reason_strings` (upstream: mapblock.cpp); index 0 is unused.
const MODIFIED_REASON_STRINGS: [&str; 19] = [
    "reallocate or initial",
    "setIsUnderground",
    "setLightingComplete",
    "setGenerated",
    "setNode",
    "setTimestamp",
    "reportMetadataChange",
    "clearAllObjects",
    "Timestamp expired (step)",
    "addActiveObjectRaw",
    "removeRemovedObjects: remove",
    "removeRemovedObjects: deactivate",
    "objects cleared due to overflow",
    "deactivateFarObjects: static data moved in",
    "deactivateFarObjects: static data moved out",
    "deactivateFarObjects: static data changed",
    "finishBlockMake: expireIsAir",
    "MMVManip::blitBackAll",
    "unknown",
];

/// The subset of upstream `IGameDef` that map storage needs.
pub trait GameDef {
    fn ndef(&self) -> &NodeDefManager;
    /// Mutable access for `allocateUnknownNodeId` (which registers new names).
    fn ndef_mut(&mut self) -> &mut NodeDefManager;
    /// Upstream `IGameDef::idef()`; node metadata deserialization needs
    /// inventories to be created for new metadata objects.
    fn new_inventory(&self) -> Box<dyn InventoryHandle>;
    /// Upstream `IGameDef::isClient()`.
    fn is_client(&self) -> bool;

    /// `IGameDef::allocateUnknownNodeId` (delegates to the nodedef manager,
    /// upstream `NodeDefManager::allocateDummy`).
    fn allocate_unknown_node_id(&mut self, name: &str) -> ContentT {
        self.ndef_mut().allocate_dummy(name)
    }
}

/// `IdIdMapping` — like an `unordered_map<content_t, content_t>`, but faster.
/// Unassigned entries are marked with 0xFFFF.
struct IdIdMapping {
    m_mapping: Vec<ContentT>,
    m_dirty: Vec<ContentT>,
}

impl IdIdMapping {
    fn new() -> Self {
        IdIdMapping {
            m_mapping: vec![0xFFFF; CONTENT_MAX as usize + 1],
            m_dirty: Vec::new(),
        }
    }

    fn get(&self, k: ContentT) -> ContentT {
        self.m_mapping[k as usize]
    }

    fn set(&mut self, k: ContentT, v: ContentT) {
        self.m_mapping[k as usize] = v;
        self.m_dirty.push(k);
    }

    fn clear(&mut self) {
        for &k in &self.m_dirty {
            self.m_mapping[k as usize] = 0xFFFF;
        }
        self.m_dirty.clear();
    }

    /// `giveClearedThreadLocalInstance`
    fn give_cleared() -> IdIdMapping {
        let mut m = IdIdMapping::new();
        m.clear();
        m
    }
}

/// `get_max_objects_per_block` (upstream reads a Settings key; here the
/// default of 256 is used).
fn get_max_objects_per_block() -> usize {
    256
}

/// `objectpos_over_limit`
pub fn objectpos_over_limit(p: V3f) -> bool {
    let max_limit_bs = (MAX_MAP_GENERATION_LIMIT as f32 + 0.5) * BS;
    p.x < -max_limit_bs
        || p.x > max_limit_bs
        || p.y < -max_limit_bs
        || p.y > max_limit_bs
        || p.z < -max_limit_bs
        || p.z > max_limit_bs
}

/// `blockpos_over_max_limit`
pub fn blockpos_over_max_limit(p: V3s16) -> bool {
    let max_limit_bp = (MAX_MAP_GENERATION_LIMIT / MAP_BLOCKSIZE as i32) as i16;
    p.x < -max_limit_bp
        || p.x > max_limit_bp
        || p.y < -max_limit_bp
        || p.y > max_limit_bp
        || p.z < -max_limit_bp
        || p.z > max_limit_bp
}

/// Returns the position of the block where the node is located.
pub fn get_node_block_pos(p: V3s16) -> V3s16 {
    get_container_pos_v3(p, MAP_BLOCKSIZE as i16)
}

/// `getContainerPos(s16 p, s16 d)` — floor division (upstream quirk:
/// `(p >= 0 ? p : p - d + 1) / d` with truncating division).
pub fn get_container_pos(p: i16, d: i16) -> i16 {
    (if p >= 0 { p } else { p - d + 1 }) / d
}

/// `getContainerPos(v3s16 p, s16 d)`
pub fn get_container_pos_v3(p: V3s16, d: i16) -> V3s16 {
    V3s16::new(
        get_container_pos(p.x, d),
        get_container_pos(p.y, d),
        get_container_pos(p.z, d),
    )
}

/// `getNodeBlockPosWithOffset`
pub fn get_node_block_pos_with_offset(p: V3s16) -> (V3s16, V3s16) {
    let d = MAP_BLOCKSIZE as i16;
    let block = get_container_pos_v3(p, d);
    let offset = V3s16::new(p.x - block.x * d, p.y - block.y * d, p.z - block.z * d);
    (block, offset)
}

/// `MapBlock`
pub struct MapBlock {
    /// see `is_orphan()`
    m_orphan: bool,
    /// Position in blocks on parent
    m_pos: V3s16,
    /// Precalculated `pos * MAP_BLOCKSIZE`
    m_pos_relative: V3s16,
    m_refcount: i16,
    /// Node storage; exactly one node for a "monoblock", else `nodecount`.
    data: Vec<MapNode>,
    /// provides the item and node definitions
    gamedef: Rc<RefCell<dyn GameDef>>,
    /// When the block is accessed, this is set to 0.
    m_usage_timer: f32,
    /// For "monoblocks", the whole block is filled with the same node.
    m_is_mono_block: bool,
    //// ABM optimization ////
    pub do_not_cache_contents: bool,
    /// Cache of content types
    pub contents: Vec<ContentT>,
    m_is_air: bool,
    m_is_air_expired: bool,
    m_modified: u16,
    m_modified_reason: u32,
    m_timestamp: u32,
    m_disk_timestamp: u32,
    m_lighting_complete: u16,
    /// Whether mapgen has generated the content of this block (persisted)
    m_generated: bool,
    is_underground: bool,
    pub m_node_metadata: NodeMetadataList,
    pub m_static_objects: StaticObjectList,
    m_node_timers: NodeTimerList,
}

impl MapBlock {
    pub const YSTRIDE: u32 = MAP_BLOCKSIZE;
    pub const ZSTRIDE: u32 = MAP_BLOCKSIZE * MAP_BLOCKSIZE;
    pub const NODECOUNT: u32 = MAP_BLOCKSIZE * MAP_BLOCKSIZE * MAP_BLOCKSIZE;

    pub fn new(pos: V3s16, gamedef: Rc<RefCell<dyn GameDef>>) -> Self {
        let mut b = MapBlock {
            m_orphan: false,
            m_pos: pos,
            m_pos_relative: V3s16::new(
                pos.x * MAP_BLOCKSIZE as i16,
                pos.y * MAP_BLOCKSIZE as i16,
                pos.z * MAP_BLOCKSIZE as i16,
            ),
            m_refcount: 0,
            data: Vec::new(),
            gamedef,
            m_usage_timer: 0.0,
            m_is_mono_block: false,
            do_not_cache_contents: false,
            contents: Vec::new(),
            m_is_air: false,
            m_is_air_expired: true,
            m_modified: MOD_STATE_CLEAN,
            m_modified_reason: 0,
            m_timestamp: BLOCK_TIMESTAMP_UNDEFINED,
            m_disk_timestamp: BLOCK_TIMESTAMP_UNDEFINED,
            m_lighting_complete: 0xFFFF,
            m_generated: false,
            is_underground: false,
            m_node_metadata: NodeMetadataList::new(false),
            m_static_objects: StaticObjectList::default(),
            m_node_timers: NodeTimerList::new(),
        };
        // We start with nodecount nodes, because in the vast majority of the
        // cases a block is created just before it is de-serialized or
        // generated. (Upstream starts as a monoblock.)
        b.reallocate(1, MapNode::from_content(CONTENT_IGNORE));
        b
    }

    ////
    //// Orphan state
    ////

    /// Node storage access for tests and callers that need the whole array.
    pub fn data(&self) -> &[MapNode] {
        &self.data
    }

    pub fn data_mut(&mut self) -> &mut [MapNode] {
        &mut self.data
    }

    /// Whether the whole block is filled with one node ("monoblock").
    pub fn m_is_mono_block(&self) -> bool {
        self.m_is_mono_block
    }

    pub fn is_orphan(&self) -> bool {
        self.m_orphan
    }

    pub fn make_orphan(&mut self) {
        self.m_orphan = true;
    }

    ////
    //// Modification tracking
    ////

    /// `raiseModified`
    pub fn raise_modified(&mut self, mut state: u16, reason: u32) {
        if state > self.m_modified {
            self.m_modified = state;
            self.m_modified_reason = reason;
            if self.m_modified >= MOD_STATE_WRITE_AT_UNLOAD {
                self.m_disk_timestamp = self.m_timestamp;
            }
        } else if state == self.m_modified {
            self.m_modified_reason |= reason;
        }
        if state == MOD_STATE_WRITE_NEEDED {
            self.contents.clear();
        }
    }

    pub fn get_modified(&self) -> u16 {
        self.m_modified
    }

    pub fn get_modified_reason(&self) -> u32 {
        self.m_modified_reason
    }

    /// `getModifiedReasonString`
    pub fn get_modified_reason_string(&self) -> String {
        let ubound = MODIFIED_REASON_STRINGS.len().min(32);
        let mut reason = String::new();
        for i in 0..ubound {
            if self.m_modified_reason & (1 << i) == 0 {
                continue;
            }
            reason += MODIFIED_REASON_STRINGS[i];
            reason += ", ";
        }
        if reason.len() > 2 {
            reason.truncate(reason.len() - 2);
        }
        reason
    }

    pub fn reset_modified(&mut self) {
        self.m_modified = MOD_STATE_CLEAN;
        self.m_modified_reason = 0;
    }

    ////
    //// Flags
    ////

    pub fn get_is_underground(&self) -> bool {
        self.is_underground
    }

    pub fn set_is_underground(&mut self, a_is_underground: bool) {
        self.is_underground = a_is_underground;
        self.raise_modified(MOD_STATE_WRITE_NEEDED, MOD_REASON_SET_IS_UNDERGROUND);
    }

    pub fn set_lighting_complete(&mut self, newflags: u16) {
        if newflags != self.m_lighting_complete {
            self.m_lighting_complete = newflags;
            self.raise_modified(
                MOD_STATE_WRITE_AT_UNLOAD,
                MOD_REASON_SET_LIGHTING_COMPLETE,
            );
        }
    }

    pub fn get_lighting_complete(&self) -> u16 {
        self.m_lighting_complete
    }

    pub fn set_lighting_complete_bank(
        &mut self,
        bank: LightBank,
        direction: u8,
        is_complete: bool,
    ) {
        debug_assert!(direction <= 5);
        let mut direction = direction;
        if bank == LightBank::Night {
            direction += 6;
        }
        let mut newflags = self.m_lighting_complete;
        if is_complete {
            newflags |= 1 << direction;
        } else {
            newflags &= !(1 << direction);
        }
        self.set_lighting_complete(newflags);
    }

    pub fn is_lighting_complete(&self, bank: LightBank, direction: u8) -> bool {
        debug_assert!(direction <= 5);
        let mut direction = direction;
        if bank == LightBank::Night {
            direction += 6;
        }
        (self.m_lighting_complete & (1 << direction)) != 0
    }

    pub fn is_generated(&self) -> bool {
        self.m_generated
    }

    pub fn set_generated(&mut self, b: bool) {
        if b != self.m_generated {
            self.raise_modified(MOD_STATE_WRITE_NEEDED, MOD_REASON_SET_GENERATED);
            self.m_generated = b;
        }
    }

    ////
    //// Position stuff
    ////

    /// map position of block
    pub fn get_pos(&self) -> V3s16 {
        self.m_pos
    }

    /// in-world position of the block (== pos * MAP_BLOCKSIZE)
    pub fn get_pos_relative(&self) -> V3s16 {
        self.m_pos_relative
    }

    /// in-world box of the block (inclusive min/max corners)
    pub fn get_box(&self) -> (V3s16, V3s16) {
        Self::get_box_at(self.m_pos_relative)
    }

    pub fn get_box_at(pos_relative: V3s16) -> (V3s16, V3s16) {
        (
            pos_relative,
            V3s16::new(
                pos_relative.x + MAP_BLOCKSIZE as i16 - 1,
                pos_relative.y + MAP_BLOCKSIZE as i16 - 1,
                pos_relative.z + MAP_BLOCKSIZE as i16 - 1,
            ),
        )
    }

    ////
    //// Regular MapNode get-setters
    ////

    pub fn is_valid_position(&self, p: V3s16) -> bool {
        p.x >= 0
            && p.x < MAP_BLOCKSIZE as i16
            && p.y >= 0
            && p.y < MAP_BLOCKSIZE as i16
            && p.z >= 0
            && p.z < MAP_BLOCKSIZE as i16
    }

    /// Returns a `CONTENT_IGNORE` node if the position is not valid; the
    /// boolean reports validity (upstream `getNode(p, bool*)`).
    pub fn get_node(&self, p: V3s16) -> (MapNode, bool) {
        let valid = self.is_valid_position(p);
        if !valid {
            return (MapNode::from_content(CONTENT_IGNORE), false);
        }
        let i = self.index(p);
        (self.data[i], true)
    }

    /// `getNodeNoEx` — returns `CONTENT_IGNORE` for invalid positions.
    pub fn get_node_no_ex(&self, p: V3s16) -> MapNode {
        self.get_node(p).0
    }

    /// `setNode` — errors on invalid position.
    pub fn set_node(&mut self, p: V3s16, n: MapNode) -> Result<(), SerializationError> {
        if !self.is_valid_position(p) {
            return Err(SerializationError::Serialization(
                "InvalidPositionException".into(),
            ));
        }
        self.expand_nodes_if_needed();
        let i = self.index(p);
        self.data[i] = n;
        self.raise_modified(MOD_STATE_WRITE_NEEDED, MOD_REASON_SET_NODE);
        Ok(())
    }

    ////
    //// Non-checking variants
    ////

    pub fn get_node_no_check(&self, p: V3s16) -> MapNode {
        let i = self.index(p);
        self.data[i]
    }

    pub fn get_node_no_check_xyz(&self, x: i16, y: i16, z: i16) -> MapNode {
        self.get_node_no_check(V3s16::new(x, y, z))
    }

    pub fn set_node_no_check(&mut self, p: V3s16, n: MapNode) {
        self.expand_nodes_if_needed();
        let i = self.index(p);
        self.data[i] = n;
        self.raise_modified(MOD_STATE_WRITE_NEEDED, MOD_REASON_SET_NODE);
    }

    pub fn set_node_no_check_xyz(&mut self, x: i16, y: i16, z: i16, n: MapNode) {
        self.set_node_no_check(V3s16::new(x, y, z), n);
    }

    fn index(&self, p: V3s16) -> usize {
        if self.m_is_mono_block {
            0
        } else {
            (p.z as usize) * (Self::ZSTRIDE as usize)
                + (p.y as usize) * (Self::YSTRIDE as usize)
                + (p.x as usize)
        }
    }

    ////
    //// Monoblock handling
    ////

    /// `reallocate`
    fn reallocate(&mut self, count: u32, n: MapNode) {
        debug_assert!(count == 1 || count == Self::NODECOUNT);
        self.data.clear();
        self.data.resize(count as usize, n);
        self.m_is_mono_block = count == 1;
    }

    /// `tryShrinkNodes` — if all nodes are identical, convert to monoblock.
    pub fn try_shrink_nodes(&mut self) {
        // For now monoblocks are disabled on the client.
        if self.gamedef.borrow().is_client() {
            return;
        }
        if self.m_is_mono_block {
            return;
        }
        let n = self.data[0];
        let is_mono_block = self.data.iter().all(|&d| d == n);
        if is_mono_block {
            self.reallocate(1, n);
            self.m_is_air = n.get_content() == CONTENT_AIR;
            self.m_is_air_expired = false;
        }
    }

    /// `expandNodesIfNeeded`
    pub fn expand_nodes_if_needed(&mut self) {
        if self.m_is_mono_block {
            let n = self.data[0];
            self.reallocate(Self::NODECOUNT, n);
        }
    }

    /// `actuallyUpdateIsAir`
    pub fn actually_update_is_air(&mut self) {
        // Running this function un-expires m_is_air
        self.m_is_air_expired = false;

        if self.m_is_mono_block {
            self.m_is_air = self.data[0].get_content() == CONTENT_AIR;
            return;
        }
        let only_air = self
            .data
            .iter()
            .all(|n| n.get_content() == CONTENT_AIR);
        self.m_is_air = only_air;
    }

    /// `expireIsAirCache`
    pub fn expire_is_air_cache(&mut self) {
        self.m_is_air_expired = true;
    }

    pub fn is_air(&mut self) -> bool {
        if self.m_is_air_expired {
            self.actually_update_is_air();
        }
        self.m_is_air
    }

    /// `isAir()` for immutable contexts (recomputes if expired).
    pub fn is_air_fresh(&self) -> bool {
        self.data.iter().all(|n| n.get_content() == CONTENT_AIR)
    }

    ////
    //// Static objects
    ////

    /// `onObjectsActivation`
    pub fn on_objects_activation(&mut self) -> bool {
        // Ignore if no stored objects (to not set changed flag)
        if self.m_static_objects.get_all_stored().is_empty() {
            return false;
        }
        let count = self.m_static_objects.get_stored_size();
        if count > get_max_objects_per_block() {
            // suspiciously large amount of objects: remove all of them
            self.m_static_objects.clear_stored();
            self.raise_modified(MOD_STATE_WRITE_NEEDED, MOD_REASON_TOO_MANY_OBJECTS);
            return false;
        }
        true
    }

    /// `saveStaticObject`
    pub fn save_static_object(
        &mut self,
        id: u16,
        obj: crate::staticobject::StaticObject,
        reason: u32,
    ) -> bool {
        if self.m_static_objects.get_stored_size() >= get_max_objects_per_block() {
            return false;
        }
        self.m_static_objects.insert(id, obj);
        if reason != MOD_REASON_UNKNOWN {
            // Do not mark as modified if requested
            self.raise_modified(MOD_STATE_WRITE_NEEDED, reason);
        }
        true
    }

    /// `storeActiveObject`
    pub fn store_active_object(&mut self, id: u16) -> bool {
        if self.m_static_objects.store_active_object(id) {
            self.raise_modified(
                MOD_STATE_WRITE_NEEDED,
                MOD_REASON_REMOVE_OBJECTS_DEACTIVATE,
            );
            return true;
        }
        false
    }

    /// `clearObjects` — clears and returns the number of removed objects.
    pub fn clear_objects(&mut self) -> u32 {
        let size = self.m_static_objects.size() as u32;
        if size > 0 {
            self.m_static_objects.clear();
            self.raise_modified(MOD_STATE_WRITE_NEEDED, MOD_REASON_CLEAR_ALL_OBJECTS);
        }
        size
    }

    ////
    //// Timers / step
    ////

    /// `step` — runs callbacks for elapsed node timers; `on_timer_cb`
    /// receives (absolute position, node, timer) and returns whether to
    /// restart the timer.
    pub fn step(
        &mut self,
        dtime: f32,
        on_timer_cb: &mut dyn FnMut(V3s16, MapNode, &NodeTimer) -> bool,
    ) {
        let elapsed_timers = self.m_node_timers.step(dtime);
        for it in &elapsed_timers {
            let n = self.get_node_no_ex(it.position);
            let p = V3s16::new(
                it.position.x + self.m_pos_relative.x,
                it.position.y + self.m_pos_relative.y,
                it.position.z + self.m_pos_relative.z,
            );
            if on_timer_cb(p, n, it) {
                // restart
                self.set_node_timer(NodeTimer::new(it.timeout, 0.0, it.position));
            }
            if self.is_orphan() {
                return;
            }
        }
    }

    ////
    //// Timestamp
    ////

    pub fn set_timestamp(&mut self, time: u32) {
        self.m_timestamp = time;
        self.raise_modified(MOD_STATE_WRITE_AT_UNLOAD, MOD_REASON_SET_TIMESTAMP);
    }

    pub fn set_timestamp_no_changed_flag(&mut self, time: u32) {
        self.m_timestamp = time;
    }

    pub fn get_timestamp(&self) -> u32 {
        self.m_timestamp
    }

    /// @deprecated don't use in new code, unclear semantics.
    pub fn get_disk_timestamp(&self) -> u32 {
        self.m_disk_timestamp
    }

    ////
    //// Usage timer
    ////

    pub fn reset_usage_timer(&mut self) {
        self.m_usage_timer = 0.0;
    }

    pub fn increment_usage_timer(&mut self, dtime: f32) {
        self.m_usage_timer += dtime;
    }

    pub fn get_usage_timer(&self) -> f32 {
        self.m_usage_timer
    }

    ////
    //// Reference counting
    ////

    pub fn ref_grab(&mut self) {
        debug_assert!(self.m_refcount < i16::MAX);
        self.m_refcount += 1;
    }

    pub fn ref_drop(&mut self) {
        debug_assert!(self.m_refcount > 0);
        self.m_refcount -= 1;
    }

    pub fn ref_get(&self) -> i16 {
        self.m_refcount
    }

    ////
    //// Node Timers
    ////

    pub fn get_node_timer(&self, p: V3s16) -> NodeTimer {
        self.m_node_timers.get(p)
    }

    pub fn remove_node_timer(&mut self, p: V3s16) {
        self.m_node_timers.remove(p);
    }

    pub fn set_node_timer(&mut self, t: NodeTimer) {
        self.m_node_timers.set(t);
    }

    pub fn clear_node_timers(&mut self) {
        self.m_node_timers.clear();
    }

    ////
    //// VoxelManipulator copy
    ////

    /// `copyTo` — copies data to a VoxelManipulator at `getPosRelative()`.
    pub fn copy_to(&self, dst: &mut crate::voxel::VoxelManipulator) {
        let data_size = V3s16::new(
            MAP_BLOCKSIZE as i16,
            MAP_BLOCKSIZE as i16,
            MAP_BLOCKSIZE as i16,
        );
        let data_area = crate::voxel::VoxelArea::new(
            V3s16::new(0, 0, 0),
            V3s16::new(data_size.x - 1, data_size.y - 1, data_size.z - 1),
        );
        dst.copy_from(
            &self.data,
            self.m_is_mono_block,
            data_area,
            V3s16::new(0, 0, 0),
            self.get_pos_relative(),
            data_size,
        );
    }

    /// `copyFrom` — copies data from a VoxelManipulator at
    /// `getPosRelative()`.
    pub fn copy_from(&mut self, src: &crate::voxel::VoxelManipulator) {
        let data_size = V3s16::new(
            MAP_BLOCKSIZE as i16,
            MAP_BLOCKSIZE as i16,
            MAP_BLOCKSIZE as i16,
        );
        let data_area = crate::voxel::VoxelArea::new(
            V3s16::new(0, 0, 0),
            V3s16::new(data_size.x - 1, data_size.y - 1, data_size.z - 1),
        );
        let pos_rel = self.get_pos_relative();
        self.expand_nodes_if_needed();
        src.copy_to(&mut self.data, data_area, V3s16::new(0, 0, 0), pos_rel, data_size);
        self.try_shrink_nodes();
    }

    ////
    //// Serialization
    ////

    /// `getBlockNodeIdMapping` — lists relevant id-name pairs for ids in the
    /// block using the nodedef, renumbering content IDs starting at 0.
    /// Operates on a scratch copy of the node array (as upstream does).
    fn get_block_node_id_mapping(
        nimap: &mut NameIdMapping,
        nodes: &mut [MapNode],
        nodedef: &NodeDefManager,
    ) {
        let mut mapping = IdIdMapping::give_cleared();

        let mut id_counter: ContentT = 0;
        for node in nodes.iter_mut() {
            let global_id = node.get_content();
            let id;
            // Try to find an existing mapping
            let found = mapping.get(global_id);
            if found != 0xFFFF {
                id = found;
            } else {
                // We have to assign a new mapping
                id = id_counter;
                id_counter += 1;
                mapping.set(global_id, id);

                let name = nodedef.get(global_id).name.clone();
                nimap.set(id, &name);
            }
            // Update the MapNode
            node.set_content(id);
        }
    }

    /// `correctBlockNodeIds` — corrects ids in the block to match the nodedef
    /// based on names; unknown ones are allocated in the nodedef.
    fn correct_block_node_ids(
        nimap: &NameIdMapping,
        nodes: &mut [MapNode],
        gamedef: &mut dyn GameDef,
    ) -> Result<(), SerializationError> {
        let mut mapping_cache = IdIdMapping::give_cleared();

        for node in nodes.iter_mut() {
            let local_id = node.get_content();

            let found = mapping_cache.get(local_id);
            if found != 0xFFFF {
                node.set_content(found);
                continue;
            }

            let name = nimap.get_name(local_id).ok_or_else(|| {
                SerializationError::Serialization(format!(
                    "MapBlock::correctBlockNodeIds(): Block contains id {local_id} with no name mapping"
                ))
            })?;

            let global_id = match gamedef.ndef_mut().get_id(&name) {
                Some(id) => id,
                None => {
                    let id = gamedef.allocate_unknown_node_id(&name);
                    if id == CONTENT_IGNORE {
                        return Err(SerializationError::Serialization(format!(
                            "MapBlock::correctBlockNodeIds(): Could not allocate global id for node name \"{name}\""
                        )));
                    }
                    id
                }
            };
            node.set_content(global_id);

            // Save previous node local_id & global_id result
            mapping_cache.set(local_id, global_id);
        }
        Ok(())
    }

    /// `serialize` — writes the wire format for `version` (upstream: no
    /// version byte is written by this function itself).
    ///
    /// `disk` selects the on-disk (true) vs over-the-network (false) format.
    /// `compression_level` follows the upstream zlib convention (-1 default).
    pub fn serialize(
        &mut self,
        os_compressed: &mut Writer,
        version: u8,
        disk: bool,
        compression_level: i32,
    ) -> Result<(), SerializationError> {
        if !ser_ver_supported_write(version as i32) {
            return Err(SerializationError::VersionMismatch(
                "ERROR: MapBlock format not supported".into(),
            ));
        }

        let mut os_raw = Writer::new();
        // upstream: `os` aliases os_compressed before v29, os_raw otherwise
        let use_raw = version >= 29;

        // First byte
        let mut flags: u8 = 0;
        if self.is_underground {
            flags |= 0x01;
        }
        // This flag used to be day-night-differs; it is written anyway so
        // that old servers can still use it (see RemoteClient::getNextBlocks).
        if !self.is_air_fresh() {
            flags |= 0x02;
        }
        if !self.m_generated {
            flags |= 0x08;
        }
        let os: &mut Writer = if use_raw { &mut os_raw } else { os_compressed };
        os.write_u8(flags);
        if version >= 27 {
            os.write_u16(self.m_lighting_complete);
        }

        /*
            Bulk node data
        */
        let mut nimap = NameIdMapping::new();
        let content_width: u8 = 2;
        let params_width: u8 = 2;
        let buf;
        if disk {
            let size = if self.m_is_mono_block { 1 } else { Self::NODECOUNT as usize };
            let mut tmp_nodes: Vec<MapNode> = self.data[..size].to_vec();
            let gd = self.gamedef.borrow();
            Self::get_block_node_id_mapping(&mut nimap, &mut tmp_nodes, gd.ndef());

            buf = MapNode::serialize_bulk(
                version as i32,
                &tmp_nodes,
                Self::NODECOUNT,
                content_width,
                params_width,
                self.m_is_mono_block,
            )?;

            // write timestamp and node/id mapping first
            if version >= 29 {
                os.write_u32(self.get_timestamp());
                nimap.serialize(os);
            }
        } else {
            buf = MapNode::serialize_bulk(
                version as i32,
                &self.data,
                Self::NODECOUNT,
                content_width,
                params_width,
                self.m_is_mono_block,
            )?;
        }

        {
            let os: &mut Writer = if use_raw { &mut os_raw } else { os_compressed };
            os.write_u8(content_width);
            os.write_u8(params_width);
            if version >= 29 {
                os.buf.extend_from_slice(&buf);
            } else {
                // prior to 29 node data was compressed individually
                let c = compress(&buf, version, compression_level)?;
                os.buf.extend_from_slice(&c);
            }
        }

        /*
            Node metadata
        */
        if version >= 29 {
            self.m_node_metadata
                .serialize(&mut os_raw, version, disk, false, false);
        } else {
            // prior to 29 node data was compressed individually
            let mut meta_writer = Writer::new();
            self.m_node_metadata
                .serialize(&mut meta_writer, version, disk, false, false);
            let c = compress(meta_writer.buf.as_slice(), version, compression_level)?;
            os_compressed.buf.extend_from_slice(&c);
        }

        /*
            Data that goes to disk, but not the network
        */
        if disk {
            let os: &mut Writer = if use_raw { &mut os_raw } else { os_compressed };
            if version <= 24 {
                // Node timers
                self.m_node_timers.serialize(os, version);
            }

            // Static objects
            self.m_static_objects.serialize(os);

            if version < 29 {
                // Timestamp
                os.write_u32(self.get_timestamp());

                // Write block-specific node definition id mapping
                nimap.serialize(os);
            }

            if version >= 25 {
                // Node timers
                self.m_node_timers.serialize(os, version);
            }
        }

        if use_raw {
            // now compress the whole thing
            let c = compress(os_raw.buf.as_slice(), version, compression_level)?;
            os_compressed.buf.extend_from_slice(&c);
        }
        Ok(())
    }

    /// `serializeNetworkSpecific`
    pub fn serialize_network_specific(os: &mut Writer) {
        os.write_u8(2); // version
    }

    /// `deSerialize` — input is the (possibly compressed) wire data without
    /// the version byte; trailing bytes beyond the consumed section are
    /// ignored on success.
    pub fn de_serialize(
        &mut self,
        in_compressed: &[u8],
        version: u8,
        disk: bool,
    ) -> Result<(), SerializationError> {
        if !ser_ver_supported_read(version as i32) {
            return Err(SerializationError::VersionMismatch(
                "ERROR: MapBlock format not supported".into(),
            ));
        }

        if version < 29 {
            return self.de_serialize_pre29(in_compressed, version, disk);
        }

        // Decompress the whole block (version >= 29)
        let (raw, _) = decompress(in_compressed, version)?;
        self.de_serialize_uncompressed(&raw, version, disk)
    }

    /// `deSerializeUncompressed` (version >= 29)
    pub fn de_serialize_uncompressed(
        &mut self,
        is: &[u8],
        version: u8,
        disk: bool,
    ) -> Result<(), SerializationError> {
        self.m_is_air_expired = true;
        self.expand_nodes_if_needed();

        let mut is = Reader::new(is);

        let flags = is.read_u8()?;
        self.is_underground = (flags & 0x01) != 0;
        // IMPORTANT: when the version is bumped to 30 we can read m_is_air
        // m_is_air = (flags & 0x02) == 0;

        self.m_lighting_complete = is.read_u16()?;
        self.m_generated = (flags & 0x08) == 0;

        let mut nimap = NameIdMapping::new();
        if disk {
            // Timestamp
            self.set_timestamp_no_changed_flag(is.read_u32()?);
            self.m_disk_timestamp = self.m_timestamp;

            // Node/id mapping
            nimap.de_serialize(&mut is)?;
        }

        let content_width = is.read_u8()?;
        let params_width = is.read_u8()?;
        if content_width != 1 && content_width != 2 {
            return Err(SerializationError::Serialization(
                "MapBlock::deSerialize(): invalid content_width".into(),
            ));
        }
        if params_width != 2 {
            return Err(SerializationError::Serialization(
                "MapBlock::deSerialize(): invalid params_width".into(),
            ));
        }

        /*
            Bulk node data
        */
        MapNode::de_serialize_bulk(
            &mut is,
            version as i32,
            &mut self.data,
            Self::NODECOUNT,
            content_width,
            params_width,
        )?;

        /*
            NodeMetadata
        */
        let gd = Rc::clone(&self.gamedef);
        let inv_factory = || gd.borrow().new_inventory();
        self.m_node_metadata
            .de_serialize(&mut is, &inv_factory, false)?;

        /*
            Data that is only on disk
        */
        if disk {
            // Static objects
            self.m_static_objects.de_serialize(&mut is)?;

            // Dynamically re-set ids based on node names
            {
                let mut gd = self.gamedef.borrow_mut();
                let data_copy = self.data.clone();
                let mut tmp = data_copy;
                Self::correct_block_node_ids(&nimap, &mut tmp, &mut *gd)?;
                self.data.copy_from_slice(&tmp);
            }

            self.m_node_timers.de_serialize(&mut is, version)?;

            if nimap.size() == 1 {
                self.try_shrink_nodes();

                self.m_is_air = nimap.get_id("air").is_some();
                self.m_is_air_expired = false;
            }
        }
        Ok(())
    }

    /// `deSerializeNetworkSpecific`
    pub fn de_serialize_network_specific(is: &[u8]) -> Result<(), SerializationError> {
        let mut is = Reader::new(is);
        is.read_u8()?; // version
        Ok(())
    }

    /*
        Legacy serialization
    */

    /// `deSerialize_pre29`
    /// `deSerialize_pre29`
    fn de_serialize_pre29(
        &mut self,
        is: &[u8],
        version: u8,
        disk: bool,
    ) -> Result<(), SerializationError> {
        self.m_is_air_expired = true;
        self.expand_nodes_if_needed();

        if version <= 21 {
            return self.de_serialize_pre22(is, version, disk);
        }

        let mut pos = 0usize;
        let mut cursor = Reader::new(&is[pos..]);
        let flags = cursor.read_u8()?;
        self.is_underground = (flags & 0x01) != 0;

        if version < 27 {
            self.m_lighting_complete = 0xFFFF;
        } else {
            self.m_lighting_complete = cursor.read_u16()?;
        }
        self.m_generated = (flags & 0x08) == 0;

        let content_width = cursor.read_u8()?;
        let params_width = cursor.read_u8()?;
        pos += cursor.pos();
        cursor = Reader::new(&is[pos..]);
        if content_width != 1 && content_width != 2 {
            return Err(SerializationError::Serialization(
                "MapBlock::deSerialize(): invalid content_width".into(),
            ));
        }
        if params_width != 2 {
            return Err(SerializationError::Serialization(
                "MapBlock::deSerialize(): invalid params_width".into(),
            ));
        }

        /*
            Bulk node data
        */
        let (in_raw, consumed) = decompress(&is[pos..], version)?;
        pos += consumed;
        MapNode::de_serialize_bulk(
            &mut Reader::new(&in_raw),
            version as i32,
            &mut self.data,
            Self::NODECOUNT,
            content_width,
            params_width,
        )?;

        /*
            NodeMetadata (errors are ignored, upstream warns)
        */
        let mut res = (|| {
            let (meta_raw, consumed) = decompress(&is[pos..], version)?;
            pos += consumed;
            if version >= 23 {
                let gd = Rc::clone(&self.gamedef);
                let inv_factory = || gd.borrow().new_inventory();
                self.m_node_metadata
                    .de_serialize(&mut Reader::new(&meta_raw), &inv_factory, false)
            } else {
                let gd = Rc::clone(&self.gamedef);
                let inv_factory = || gd.borrow().new_inventory();
                crate::content_nodemeta::content_nodemeta_deserialize_legacy(
                    &meta_raw,
                    &mut self.m_node_metadata,
                    &mut self.m_node_timers,
                    &inv_factory,
                )
            }
        })();
        if let Err(e) = res {
            // upstream: "Ignoring an error while deserializing node metadata"
            let _ = e;
        }

        /*
            Data that is only on disk
        */
        if disk {
            let mut cursor = Reader::new(&is[pos..]);
            // Node timers
            if version == 23 {
                // Read unused zero
                cursor.read_u8()?;
            }
            if version == 24 {
                self.m_node_timers.de_serialize(&mut cursor, version)?;
            }

            // Static objects
            self.m_static_objects.de_serialize(&mut cursor)?;
            let mut cursor = Reader::new(&is[pos + cursor.pos()..]);

            // Timestamp
            eprintln!("DBG pre-static pos={} cpos={} tsbytes={:02x?}", pos, cursor.pos(), &is[pos+cursor.pos()..pos+cursor.pos()+10]);
            self.set_timestamp_no_changed_flag(cursor.read_u32()?);
            self.m_disk_timestamp = self.m_timestamp;

            let mut nimap = NameIdMapping::new();

            // Node/id mapping
            nimap.de_serialize(&mut cursor)?;
            eprintln!("DBG after-nimap pos={} cpos={}", pos, cursor.pos());
            let mut cursor = Reader::new(&is[pos + cursor.pos()..]);

            // Dynamically re-set ids based on node names
            {
                let mut gd = self.gamedef.borrow_mut();
                let mut tmp = std::mem::take(&mut self.data);
                let r = Self::correct_block_node_ids(&nimap, &mut tmp, &mut *gd);
                self.data = tmp;
                r?;
            }

            if version >= 25 {
                self.m_node_timers.de_serialize(&mut cursor, version)?;
            }

            if nimap.size() == 1 {
                self.try_shrink_nodes();

                self.m_is_air = nimap.get_id("air").is_some();
                self.m_is_air_expired = false;
            }
        }
        Ok(())
    }

    /// `deSerialize_pre22`
    fn de_serialize_pre22(
        &mut self,
        is: &[u8],
        version: u8,
        disk: bool,
    ) -> Result<(), SerializationError> {
        // Initialize default flags
        self.is_underground = false;
        self.m_is_air = false;
        self.m_lighting_complete = 0xFFFF;
        self.m_generated = true;

        // Make a temporary buffer
        let ser_length = MapNode::serialized_length(version)? as usize;
        let nodecount = Self::NODECOUNT as usize;
        let mut databuf_nodelist = vec![0u8; nodecount * ser_length];

        let mut pos = 0usize;
        let mut cursor = Reader::new(&is[pos..]);

        // These have no compression
        if version <= 3 || version == 5 || version == 6 {
            let tmp = cursor.read_u8()?;
            self.is_underground = tmp != 0;
            let want = nodecount * ser_length;
            let got = cursor.take(want)?;
            databuf_nodelist.copy_from_slice(got);
        } else if version <= 10 {
            let t8 = cursor.read_u8()?;
            pos += cursor.pos();
            cursor = Reader::new(&is[pos..]);
            self.is_underground = t8 != 0;

            // Uncompress and set material data
            let (s, consumed) = decompress(&is[pos..], version)?;
            pos += consumed;
            if s.len() != nodecount {
                return Err(SerializationError::Serialization(
                    "deSerialize_pre22: not enough input data".into(),
                ));
            }
            for (i, &c) in s.iter().enumerate() {
                databuf_nodelist[i * ser_length] = c;
            }

            // Uncompress and set param data
            let (s, consumed) = decompress(&is[pos..], version)?;
            pos += consumed;
            if s.len() != nodecount {
                return Err(SerializationError::Serialization(
                    "deSerialize_pre22: not enough input data".into(),
                ));
            }
            for (i, &c) in s.iter().enumerate() {
                databuf_nodelist[i * ser_length + 1] = c;
            }

            if version >= 10 {
                // Uncompress and set param2 data
                let (s, consumed) = decompress(&is[pos..], version)?;
                pos += consumed;
                if s.len() != nodecount {
                    return Err(SerializationError::Serialization(
                        "deSerialize_pre22: not enough input data".into(),
                    ));
                }
                for (i, &c) in s.iter().enumerate() {
                    databuf_nodelist[i * ser_length + 2] = c;
                }
            }
        } else {
            // All other versions (11 to 21)
            let flags = cursor.read_u8()?;
            pos += cursor.pos();
            cursor = Reader::new(&is[pos..]);
            self.is_underground = (flags & 0x01) != 0;
            if version >= 18 {
                self.m_generated = (flags & 0x08) == 0;
            }

            // Uncompress data
            let (s, consumed) = decompress(&is[pos..], version)?;
            pos += consumed;
            if s.len() != nodecount * 3 {
                return Err(SerializationError::Serialization(
                    "deSerialize_pre22: decompress resulted in size other than nodecount*3"
                        .into(),
                ));
            }

            // deserialize nodes from buffer
            for i in 0..nodecount {
                databuf_nodelist[i * ser_length] = s[i];
                databuf_nodelist[i * ser_length + 1] = s[i + nodecount];
                databuf_nodelist[i * ser_length + 2] = s[i + nodecount * 2];
            }

            /*
                NodeMetadata (errors are ignored)
            */
            if version >= 14 {
                let mut res = (|| {
                    if version <= 15 {
                        let data = cursor.read_string16()?;
                        pos += cursor.pos();
                        cursor = Reader::new(&is[pos..]);
                        let gd = Rc::clone(&self.gamedef);
                        let inv_factory = || gd.borrow().new_inventory();
                        crate::content_nodemeta::content_nodemeta_deserialize_legacy(
                            data.as_bytes(),
                            &mut self.m_node_metadata,
                            &mut self.m_node_timers,
                            &inv_factory,
                        )
                    } else {
                        let (meta_raw, consumed) = decompress(&is[pos..], 11)?;
                        pos += consumed;
                        cursor = Reader::new(&is[pos..]);
                        let gd = Rc::clone(&self.gamedef);
                        let inv_factory = || gd.borrow().new_inventory();
                        crate::content_nodemeta::content_nodemeta_deserialize_legacy(
                            &meta_raw,
                            &mut self.m_node_metadata,
                            &mut self.m_node_timers,
                            &inv_factory,
                        )
                    }
                });
                if let Err(e) = res() {
                    // upstream: "Ignoring an error while deserializing node metadata"
                    let _ = e;
                }
            }
        }

        // Deserialize node data
        for i in 0..nodecount {
            self.data[i]
                .de_serialize(&databuf_nodelist[i * ser_length..(i + 1) * ser_length], version)?;
        }

        if disk {
            let mut cursor = Reader::new(&is[pos..]);
            /*
                Versions up from 9 have block objects. (DEPRECATED)
            */
            if version >= 9 {
                let count = cursor.read_u16()?;
                // Not supported and length not known if count is not 0
                if count != 0 {
                    // Ignoring stuff coming at and after MBOs
                    return Ok(());
                }
            }

            /*
                Versions up from 15 have static objects.
            */
            if version >= 15 {
                self.m_static_objects.de_serialize(&mut cursor)?;
                cursor = Reader::new(&is[pos + cursor.pos()..]);
            }

            // Timestamp
            if version >= 17 {
                self.set_timestamp_no_changed_flag(cursor.read_u32()?);
                self.m_disk_timestamp = self.m_timestamp;
            } else {
                self.set_timestamp_no_changed_flag(BLOCK_TIMESTAMP_UNDEFINED);
            }
            cursor = Reader::new(&is[pos + cursor.pos()..]);

            // Dynamically re-set ids based on node names
            let mut nimap = NameIdMapping::new();
            if version >= 21 {
                // If supported, read node definition id mapping
                nimap.de_serialize(&mut cursor)?;
                cursor = Reader::new(&is[pos + cursor.pos()..]);
                self.m_is_air = nimap.size() == 1 && nimap.get_id("air").is_some();
            } else {
                // Else set the legacy mapping
                crate::content_mapnode::content_mapnode_get_name_id_mapping(&mut nimap);
                self.m_is_air = false;
                self.m_is_air_expired = true;
            }
            {
                let mut gd = self.gamedef.borrow_mut();
                let mut tmp = std::mem::take(&mut self.data);
                let r = Self::correct_block_node_ids(&nimap, &mut tmp, &mut *gd);
                self.data = tmp;
                r?;
            }
        }

        // Legacy data changes: convert from pre-22 to post-22 format.
        {
            let gd = self.gamedef.borrow();
            let nodedef = gd.ndef();
            let mut updates: Vec<(usize, MapNode)> = Vec::new();
            for (i, node) in self.data.iter().enumerate() {
                let mut n = *node;
                let f: &ContentFeatures = nodedef.get(n.get_content());
                // Mineral
                if nodedef.get_id("default:stone") == Some(n.get_content())
                    && n.get_param1() == 1
                {
                    n.set_content(
                        nodedef
                            .get_id("default:stone_with_coal")
                            .unwrap_or(n.get_content()),
                    );
                    n.set_param1(0);
                } else if nodedef.get_id("default:stone") == Some(n.get_content())
                    && n.get_param1() == 2
                {
                    n.set_content(
                        nodedef
                            .get_id("default:stone_with_iron")
                            .unwrap_or(n.get_content()),
                    );
                    n.set_param1(0);
                }
                // facedir_simple
                if f.legacy_facedir_simple {
                    n.set_param2(n.get_param1());
                    n.set_param1(0);
                }
                // wall_mounted
                if f.legacy_wallmounted {
                    let wallmounted_new_to_old: [u8; 8] = [0x04, 0x08, 0x01, 0x02, 0x10, 0x20, 0, 0];
                    let dir_old_format = n.get_param2();
                    let mut dir_new_format: u8 = 0;
                    for (j, &mask) in wallmounted_new_to_old.iter().enumerate() {
                        if (dir_old_format & mask) != 0 {
                            dir_new_format = j as u8;
                            break;
                        }
                    }
                    n.set_param2(dir_new_format);
                }
                if n != *node {
                    updates.push((i, n));
                }
            }
            drop(gd);
            for (i, n) in updates {
                self.data[i] = n;
            }
        }
        Ok(())
    }
}

/// `analyze_block` — a quick string describing what a block contains.
pub fn analyze_block(block: Option<&MapBlock>) -> String {
    let block = match block {
        None => return "NULL".to_string(),
        Some(b) => b,
    };

    let mut desc = String::new();
    let p = block.get_pos();
    desc.push_str(&format!("({:2},{:2},{:2}), ", p.x, p.y, p.z));

    match block.get_modified() {
        MOD_STATE_CLEAN => desc.push_str("CLEAN,           "),
        MOD_STATE_WRITE_AT_UNLOAD => desc.push_str("WRITE_AT_UNLOAD, "),
        MOD_STATE_WRITE_NEEDED => desc.push_str("WRITE_NEEDED,    "),
        m => desc.push_str(&format!("unknown getModified()={m}, ")),
    }

    if block.is_generated() {
        desc.push_str("is_gen [X], ");
    } else {
        desc.push_str("is_gen [ ], ");
    }

    if block.get_is_underground() {
        desc.push_str("is_ug [X], ");
    } else {
        desc.push_str("is_ug [ ], ");
    }

    desc.push_str(&format!("lighting_complete: {}, ", block.get_lighting_complete()));

    let mut full_ignore = true;
    let mut some_ignore = false;
    let mut full_air = true;
    let mut some_air = false;
    for z0 in 0..MAP_BLOCKSIZE as i16 {
        for y0 in 0..MAP_BLOCKSIZE as i16 {
            for x0 in 0..MAP_BLOCKSIZE as i16 {
                let n = block.get_node_no_ex(V3s16::new(x0, y0, z0));
                let c = n.get_content();
                if c == CONTENT_IGNORE {
                    some_ignore = true;
                } else {
                    full_ignore = false;
                }
                if c == CONTENT_AIR {
                    some_air = true;
                } else {
                    full_air = false;
                }
            }
        }
    }

    desc.push_str("content {");
    let mut ss = String::new();
    if full_ignore {
        ss.push_str("IGNORE (full), ");
    } else if some_ignore {
        ss.push_str("IGNORE, ");
    }
    if full_air {
        ss.push_str("AIR (full), ");
    } else if some_air {
        ss.push_str("AIR, ");
    }
    if ss.len() >= 2 {
        desc.push_str(&ss[..ss.len() - 2]);
    }
    desc.push_str("}, ");

    desc[..desc.len() - 2].to_string()
}
