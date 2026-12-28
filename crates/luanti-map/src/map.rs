//! Map (upstream: src/map.{h,cpp}) — base map class with sector/block
//! lifecycle, node access, edit-event dispatch and forEachNodeInArea.

// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2010-2013 celeron55, Perttu Ahola <celeron55@gmail.com>

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;

use crate::irr_math::V3s16;
use crate::mapnode::LightBank;
use crate::mapblock::{get_node_block_pos, GameDef, MapBlock, MAP_BLOCKSIZE, MOD_STATE_CLEAN};
use crate::mapnode::{MapNode, CONTENT_AIR, CONTENT_IGNORE};
use crate::mapsector::{MapSector, V2s16};
use crate::metadata::NodeMetadata;
use crate::mapnode::ContentLightingFlags;
use crate::nodetimer::NodeTimer;
use crate::serialization::SerializationError;
use crate::voxel::VoxelArea;

/// `MapEditEventType`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MapEditEventType {
    /// Node added (changed from air or something else to something)
    AddNode,
    /// Node removed (changed to air)
    RemoveNode,
    /// Node swapped (changed without metadata change)
    SwapNode,
    /// Node metadata changed
    BlockNodeMetadataChanged,
    /// Anything else (modified_blocks are set unsent)
    Other,
}

/// `MapEditEvent`
#[derive(Debug, Clone)]
pub struct MapEditEvent {
    pub event_type: MapEditEventType,
    pub p: V3s16,
    pub n: MapNode,
    /// Represents a set
    pub modified_blocks: Vec<V3s16>,
    pub is_private_change: bool,
    /// Setting low_priority to true allows the server to send this change
    /// to clients with some delay.
    pub low_priority: bool,
}

impl Default for MapEditEvent {
    fn default() -> Self {
        MapEditEvent {
            event_type: MapEditEventType::Other,
            p: V3s16::new(0, 0, 0),
            n: MapNode::from_content(CONTENT_AIR),
            modified_blocks: Vec::new(),
            is_private_change: false,
            low_priority: false,
        }
    }
}

impl MapEditEvent {
    /// Sets the event's position and marks the block as modified.
    pub fn set_position_modified(&mut self, pos: V3s16) {
        self.p = pos;
        self.modified_blocks.push(get_node_block_pos(pos));
    }

    pub fn set_modified_blocks(&mut self, blocks: &BTreeSet<V3s16>) {
        self.modified_blocks = blocks.iter().copied().collect();
    }

    /// `getArea`
    pub fn get_area(&self) -> VoxelArea {
        match self.event_type {
            MapEditEventType::AddNode
            | MapEditEventType::RemoveNode
            | MapEditEventType::SwapNode
            | MapEditEventType::BlockNodeMetadataChanged => VoxelArea::from_point(self.p),
            MapEditEventType::Other => {
                let mut a = VoxelArea::default();
                for &p in &self.modified_blocks {
                    let np1 = V3s16::new(
                        p.x * MAP_BLOCKSIZE as i16,
                        p.y * MAP_BLOCKSIZE as i16,
                        p.z * MAP_BLOCKSIZE as i16,
                    );
                    let np2 = V3s16::new(
                        np1.x + MAP_BLOCKSIZE as i16 - 1,
                        np1.y + MAP_BLOCKSIZE as i16 - 1,
                        np1.z + MAP_BLOCKSIZE as i16 - 1,
                    );
                    a.add_point(np1);
                    a.add_point(np2);
                }
                a
            }
        }
    }
}

/// `MapEventReceiver`
pub trait MapEventReceiver {
    fn on_map_edit_event(&mut self, event: &MapEditEvent);
}

/// `Map` — base map class. The upstream virtual hooks
/// (`emergeSector`/`emergeBlock`/`saveBlock`/`deleteBlock`/`beginSave`/
/// `endSave`/`maySaveBlocks`/`save`/`reportMetrics`) are modeled as fields
/// and flags set by concrete map implementations (see [`DummyMap`]).
pub struct Map {
    gamedef: Rc<RefCell<dyn GameDef>>,

    m_event_receivers: Vec<Rc<RefCell<dyn MapEventReceiver>>>,

    m_sectors: HashMap<V2s16, MapSector>,

    /// Upstream virtual `maySaveBlocks()`; checked before saving on unload.
    pub may_save_blocks_flag: bool,
    /// Upstream virtual `saveBlock(MapBlock*)` hook.
    pub save_block_hook: Option<Box<dyn FnMut(&MapBlock) -> bool>>,
    /// Upstream virtual `deleteBlock(v3s16)` hook.
    pub delete_block_hook: Option<Box<dyn FnMut(V3s16) -> bool>>,
}

impl Map {
    pub fn new(gamedef: Rc<RefCell<dyn GameDef>>) -> Self {
        Map {
            gamedef,
            m_event_receivers: Vec::new(),
            m_sectors: HashMap::new(),
            may_save_blocks_flag: true,
            save_block_hook: None,
            delete_block_hook: None,
        }
    }

    /// Direct access to the sector storage (for map subclasses).
    pub fn sectors(&mut self) -> &mut HashMap<V2s16, MapSector> {
        &mut self.m_sectors
    }

    pub fn gamedef(&self) -> &Rc<RefCell<dyn GameDef>> {
        &self.gamedef
    }

    ////
    //// Events
    ////

    pub fn add_event_receiver(&mut self, receiver: Rc<RefCell<dyn MapEventReceiver>>) {
        self.m_event_receivers.push(receiver);
    }

    pub fn remove_event_receiver(&mut self, receiver: &Rc<RefCell<dyn MapEventReceiver>>) {
        self.m_event_receivers
            .retain(|r| !Rc::ptr_eq(r, receiver));
    }

    /// `dispatchEvent`
    pub fn dispatch_event(&mut self, event: &MapEditEvent) {
        for receiver in &self.m_event_receivers {
            receiver.borrow_mut().on_map_edit_event(event);
        }
    }

    ////
    //// Sector / block access
    ////

    /// `getSectorNoGenerate` — None on failure.
    pub fn get_sector_no_generate(&mut self, p: V2s16) -> Option<&mut MapSector> {
        self.m_sectors.get_mut(&p)
    }

    /// Upstream virtual `emergeSector` — returns None in the base class.
    pub fn emerge_sector(&mut self, _p: V2s16) -> Option<&mut MapSector> {
        None
    }

    /// `getBlockNoCreate` — errors if not found.
    pub fn get_block_no_create(&mut self, p: V3s16) -> Result<&mut MapBlock, SerializationError> {
        let msg = "InvalidPositionException".to_string();
        self.get_block_no_create_no_ex(p)
            .ok_or(SerializationError::Serialization(msg))
    }

    /// `getBlockNoCreateNoEx` — None if not found.
    pub fn get_block_no_create_no_ex(&mut self, p: V3s16) -> Option<&mut MapBlock> {
        let sector = self.m_sectors.get_mut(&V2s16::new(p.x, p.z))?;
        sector.get_block_no_create_no_ex_mut(p.y)
    }

    /// Upstream virtual `emergeBlock` — defaults to `getBlockNoCreateNoEx`.
    pub fn emerge_block(&mut self, p: V3s16, create_blank: bool) -> Option<&mut MapBlock> {
        // Upstream: if block exists, return it; else if create_blank is set
        // (or the database has no stored copy) create a blank block.
        if self.get_block_no_create_no_ex(p).is_some() {
            return self.get_block_no_create_no_ex(p);
        }
        if !create_blank {
            // No database backend on the base `Map`: upstream would try
            // `m_database->loadBlock()` here; without one the block is
            // simply absent.
            return None;
        }
        if !self.m_sectors.contains_key(&V2s16::new(p.x, p.z)) {
            self.m_sectors.insert(
                V2s16::new(p.x, p.z),
                MapSector::new(V2s16::new(p.x, p.z), Rc::clone(&self.gamedef)),
            );
        }
        let sector = self.m_sectors.get_mut(&V2s16::new(p.x, p.z))?;
        sector.create_blank_block(p.y).ok()
    }

    ////
    //// Node access
    ////

    /// `isValidPosition`
    pub fn is_valid_position(&mut self, p: V3s16) -> bool {
        let blockpos = get_node_block_pos(p);
        self.get_block_no_create_no_ex(blockpos).is_some()
    }

    /// `getNode` — returns a `CONTENT_IGNORE` node if not found; the bool
    /// reports validity.
    pub fn get_node(&mut self, p: V3s16) -> (MapNode, bool) {
        let blockpos = get_node_block_pos(p);
        let Some(block) = self.get_block_no_create_no_ex(blockpos) else {
            return (MapNode::from_content(CONTENT_IGNORE), false);
        };

        let relpos = V3s16::new(
            p.x - blockpos.x * MAP_BLOCKSIZE as i16,
            p.y - blockpos.y * MAP_BLOCKSIZE as i16,
            p.z - blockpos.z * MAP_BLOCKSIZE as i16,
        );
        let node = block.get_node_no_check(relpos);
        (node, true)
    }

    /// `setNode` — errors if the block is not found.
    pub fn set_node(&mut self, p: V3s16, n: MapNode) -> Result<(), SerializationError> {
        let blockpos = get_node_block_pos(p);
        let gd = Rc::clone(&self.gamedef);
        let block = self.get_block_no_create(blockpos)?;
        let relpos = V3s16::new(
            p.x - blockpos.x * MAP_BLOCKSIZE as i16,
            p.y - blockpos.y * MAP_BLOCKSIZE as i16,
            p.z - blockpos.z * MAP_BLOCKSIZE as i16,
        );
        set_node_in_block(&gd, block, relpos, n);
        Ok(())
    }

    ////
    //// Node update with lighting / events
    ////

    /// `addNodeAndUpdate`
    ///
    /// Note: the lighting-recalculation branch of upstream calls
    /// `voxalgo::update_lighting_nodes` (voxelalgorithms), which is outside
    /// this slice; light is zeroed as upstream does and the touched block is
    /// reported via `modified_blocks`.
    pub fn add_node_and_update(
        &mut self,
        p: V3s16,
        n: MapNode,
        modified_blocks: &mut BTreeSet<V3s16>,
        remove_metadata: bool,
    ) -> Result<(), SerializationError> {
        let blockpos = get_node_block_pos(p);
        let block = self.get_block_no_create(blockpos)?;
        let relpos = V3s16::new(
            p.x - blockpos.x * MAP_BLOCKSIZE as i16,
            p.y - blockpos.y * MAP_BLOCKSIZE as i16,
            p.z - blockpos.z * MAP_BLOCKSIZE as i16,
        );

        // This is needed for updating the lighting
        let oldnode = block.get_node_no_check(relpos);

        // Check whether anything changed
        if n == oldnode {
            if !remove_metadata {
                return Ok(());
            }

            let meta = block.m_node_metadata.get(relpos);
            if meta.map(|m| m.empty()).unwrap_or(true) {
                return Ok(());
            }
        }

        // Remove node metadata
        if remove_metadata {
            self.remove_node_metadata(p);
        }

        // Set the node on the map
        let gd = Rc::clone(&self.gamedef);
        let f: ContentLightingFlags = gd.borrow().ndef().get_lighting_flags(n.get_content());
        let oldf: ContentLightingFlags = gd.borrow().ndef().get_lighting_flags(oldnode.get_content());
        let block = self.get_block_no_create(blockpos)?;
        if f == oldf {
            // No light update needed, just copy over the old light.
            let mut n2 = n;
            n2.set_light(LightBank::Day, oldnode.get_light_raw(LightBank::Day, oldf), f);
            n2.set_light(LightBank::Night, oldnode.get_light_raw(LightBank::Night, oldf), f);
            set_node_in_block(&gd, block, relpos, n2);
            modified_blocks.insert(blockpos);
        } else {
            // Ignore light (because calling voxalgo::update_lighting_nodes)
            let mut n2 = n;
            n2.set_light(LightBank::Day, 0, f);
            n2.set_light(LightBank::Night, 0, f);
            set_node_in_block(&gd, block, relpos, n2);
            modified_blocks.insert(blockpos);

            // Update lighting (upstream map.cpp:209-210)
            let oldnodes = vec![(p, oldnode)];
            crate::voxelalgorithms::update_lighting_nodes(self, &oldnodes, modified_blocks);
        }

        let block = self.get_block_no_create(blockpos)?;
        if n.get_content() != oldnode.get_content()
            && (oldnode.get_content() == CONTENT_AIR || n.get_content() == CONTENT_AIR)
        {
            block.expire_is_air_cache();
        }
        Ok(())
    }

    /// `removeNodeAndUpdate`
    pub fn remove_node_and_update(
        &mut self,
        p: V3s16,
        modified_blocks: &mut BTreeSet<V3s16>,
    ) -> Result<(), SerializationError> {
        self.add_node_and_update(
            p,
            MapNode::from_content(CONTENT_AIR),
            modified_blocks,
            true,
        )
    }

    /// `addNodeWithEvent`
    pub fn add_node_with_event(
        &mut self,
        p: V3s16,
        n: MapNode,
        remove_metadata: bool,
    ) -> bool {
        let mut event = MapEditEvent::default();
        event.event_type = if remove_metadata {
            MapEditEventType::AddNode
        } else {
            MapEditEventType::SwapNode
        };
        event.p = p;
        event.n = n;

        let mut succeeded = true;
        let mut modified_blocks = BTreeSet::new();
        if let Err(_e) = self.add_node_and_update(p, n, &mut modified_blocks, remove_metadata) {
            succeeded = false;
        }
        event.set_modified_blocks(&modified_blocks);

        self.dispatch_event(&event);
        succeeded
    }

    /// `removeNodeWithEvent`
    pub fn remove_node_with_event(&mut self, p: V3s16) -> bool {
        let mut event = MapEditEvent::default();
        event.event_type = MapEditEventType::RemoveNode;
        event.p = p;

        let mut succeeded = true;
        let mut modified_blocks = BTreeSet::new();
        if let Err(_e) = self.remove_node_and_update(p, &mut modified_blocks) {
            succeeded = false;
        }
        event.set_modified_blocks(&modified_blocks);

        self.dispatch_event(&event);
        succeeded
    }

    ////
    //// Save lifecycle (virtual hooks)
    ////

    pub fn begin_save(&mut self) {
        // virtual: no-op in the base class
    }

    pub fn end_save(&mut self) {
        // virtual: no-op in the base class
    }

    /// Upstream virtual `save(ModifiedState)` is a FATAL_ERROR FIXME in the
    /// base class; there is no behavior to port.
    pub fn may_save_blocks(&self) -> bool {
        self.may_save_blocks_flag
    }

    /// Upstream virtual `saveBlock(MapBlock*)` — false in the base class.
    pub fn save_block(&mut self, block: &MapBlock) -> bool {
        if let Some(hook) = self.save_block_hook.as_mut() {
            return hook(block);
        }
        false
    }

    /// Upstream virtual `deleteBlock(v3s16)` — false in the base class.
    pub fn delete_block(&mut self, blockpos: V3s16) -> bool {
        if let Some(hook) = self.delete_block_hook.as_mut() {
            return hook(blockpos);
        }
        false
    }

    ////
    //// Block unloading
    ////

    /// `timerUpdate` — updates usage timers and unloads unused blocks and
    /// sectors. `max_loaded_blocks < 0` disables the limit (upstream branch);
    /// `unload_timeout < 0` keeps everything.
    ///
    /// `reportMetrics` (virtual, logging-only upstream) is not ported.
    pub fn timer_update(
        &mut self,
        dtime: f32,
        unload_timeout: f32,
        max_loaded_blocks: i32,
        mut unloaded_blocks: Option<&mut Vec<V3s16>>,
    ) {
        let save_before_unloading = self.may_save_blocks();

        let mut sector_deletion_queue: Vec<V2s16> = Vec::new();
        #[allow(unused_assignments, unused_variables)]
        let mut deleted_blocks_count: u32 = 0;
        #[allow(unused_assignments, unused_variables)]
        let mut saved_blocks_count: u32 = 0;
        #[allow(unused_assignments)]
        #[allow(unused_assignments)] // upstream counts but never reads this stat
        let mut block_count_all: u32 = 0;

        // Extract the save hook so that block borrows don't conflict with it.
        let mut save_hook = self.save_block_hook.take();

        self.begin_save();

        // Iterate sector keys first to avoid borrow issues while deleting.
        let sector_keys: Vec<V2s16> = self.m_sectors.keys().copied().collect();

        if max_loaded_blocks < 0 {
            for key in sector_keys {
                let sector = self.m_sectors.get_mut(&key).unwrap_or_else(|| {
                    // key came from the map itself
                    unreachable!()
                });
                let mut all_blocks_deleted = true;

                let block_ys: Vec<i16> = sector.blocks().map(|(y, _)| *y).collect();
                for y in block_ys {
                    let (delete, pos) = {
                        let Some(block) = sector.get_block_no_create_no_ex_mut(y) else {
                            continue;
                        };
                        block.increment_usage_timer(dtime);
                        let pos = block.get_pos();
                        if block.ref_get() == 0 && block.get_usage_timer() > unload_timeout {
                            // Save if modified
                            if block.get_modified() != MOD_STATE_CLEAN && save_before_unloading {
                                let ok = save_hook
                                    .as_mut()
                                    .map(|h| h(block))
                                    .unwrap_or(false);
                                if !ok {
                                    continue;
                                }
                                saved_blocks_count += 1;
                            }
                            (true, pos)
                        } else {
                            all_blocks_deleted = false;
                            block_count_all += 1;
                            (false, pos)
                        }
                    };
                    let _ = pos;
                    if delete {
                        if let Some(block) = sector.detach_block(y) {
                            if let Some(unloaded) = unloaded_blocks.as_deref_mut() {
                                unloaded.push(block.get_pos());
                            }
                            deleted_blocks_count += 1;
                        }
                    }
                }

                // Delete sector if we emptied it
                if all_blocks_deleted {
                    sector_deletion_queue.push(key);
                }
            }
        } else {
            // max_loaded_blocks limiting: order blocks by usage timer, oldest
            // first (upstream: TimeOrderedMapBlock priority queue, which is a
            // max-heap keyed by getUsageTimer, popped smallest-first? no —
            // upstream pops while size > limit or usage > timeout, i.e.
            // largest usage first because operator< orders ascending).
            let mut queue: Vec<(V2s16, i16, f32)> = Vec::new();
            for key in &sector_keys {
                let sector = self.m_sectors.get_mut(key).unwrap_or_else(|| unreachable!());
                for (y, block) in sector.blocks_mut() {
                    block.increment_usage_timer(dtime);
                    queue.push((*key, *y, block.get_usage_timer()));
                }
            }
            block_count_all = queue.len() as u32;
            // ascending by usage timer; pop from the back (= largest usage)
            queue.sort_by(|a, b| a.2.partial_cmp(&b.2).unwrap_or(std::cmp::Ordering::Equal));

            while let Some(&(key, y, usage)) = queue.last() {
                if (queue.len() as i32) <= max_loaded_blocks && usage <= unload_timeout {
                    break;
                }
                queue.pop();

                let Some(sector) = self.m_sectors.get_mut(&key) else {
                    continue;
                };
                let Some(block) = sector.get_block_no_create_no_ex_mut(y) else {
                    continue;
                };
                if block.ref_get() != 0 {
                    // locked
                    continue;
                }

                let _pos = block.get_pos();
                if block.get_modified() != MOD_STATE_CLEAN && save_before_unloading {
                    let ok = save_hook.as_mut().map(|h| h(block)).unwrap_or(false);
                    if !ok {
                        continue;
                    }
                    saved_blocks_count += 1;
                }

                if let Some(block) = sector.detach_block(y) {
                    if let Some(unloaded) = unloaded_blocks.as_deref_mut() {
                        unloaded.push(block.get_pos());
                    }
                    deleted_blocks_count += 1;
                    block_count_all -= 1;
                }
            }

            // Delete empty sectors
            for key in &sector_keys {
                if self
                    .m_sectors
                    .get(key)
                    .map(|s| s.empty())
                    .unwrap_or(false)
                {
                    sector_deletion_queue.push(*key);
                }
            }
        }

        self.end_save();
        self.save_block_hook = save_hook;

        // Finally delete the empty sectors
        self.delete_sectors(&sector_deletion_queue);

    }

    /// `unloadUnreferencedBlocks`
    pub fn unload_unreferenced_blocks(&mut self, unloaded_blocks: Option<&mut Vec<V3s16>>) {
        self.timer_update(0.0, -1.0, 0, unloaded_blocks);
    }

    /// `deleteSectors`
    pub fn delete_sectors(&mut self, list: &[V2s16]) {
        for &j in list {
            self.m_sectors.remove(&j);
        }
    }

    /// `PrintInfo`
    pub fn print_info(&self, out: &mut String) {
        out.push_str("Map: ");
    }

    ////
    //// Node metadata (coordinate wrappers to MapBlock)
    ////

    /// `findNodesWithMetadata`
    pub fn find_nodes_with_metadata(&mut self, p1: V3s16, p2: V3s16) -> Vec<V3s16> {
        let mut positions_with_meta: Vec<V3s16> = Vec::new();

        let (mut p1, mut p2) = (p1, p2);
        sort_box_vertices(&mut p1, &mut p2);
        let bpmin = get_node_block_pos(p1);
        let bpmax = get_node_block_pos(p2);

        let area = VoxelArea::new(p1, p2);

        for z in bpmin.z..=bpmax.z {
            for y in bpmin.y..=bpmax.y {
                for x in bpmin.x..=bpmax.x {
                    let blockpos = V3s16::new(x, y, z);

                    let block = if self.get_block_no_create_no_ex(blockpos).is_some() {
                        self.get_block_no_create_no_ex(blockpos)
                    } else {
                        self.emerge_block(blockpos, false)
                    };
                    let Some(block) = block else {
                        continue;
                    };

                    let p_base = V3s16::new(
                        blockpos.x * MAP_BLOCKSIZE as i16,
                        blockpos.y * MAP_BLOCKSIZE as i16,
                        blockpos.z * MAP_BLOCKSIZE as i16,
                    );
                    for key in block.m_node_metadata.get_all_keys() {
                        let p = V3s16::new(
                            key.x + p_base.x,
                            key.y + p_base.y,
                            key.z + p_base.z,
                        );
                        if !area.contains(p) {
                            continue;
                        }
                        positions_with_meta.push(p);
                    }
                }
            }
        }

        positions_with_meta
    }

    /// `getNodeMetadata`
    pub fn get_node_metadata(&mut self, p: V3s16) -> Option<&NodeMetadata> {
        let blockpos = get_node_block_pos(p);
        let p_rel = V3s16::new(
            p.x - blockpos.x * MAP_BLOCKSIZE as i16,
            p.y - blockpos.y * MAP_BLOCKSIZE as i16,
            p.z - blockpos.z * MAP_BLOCKSIZE as i16,
        );
        self.get_block_no_create_no_ex(blockpos)
            .and_then(|b| b.m_node_metadata.get(p_rel))
    }

    /// `setNodeMetadata` — takes ownership of the metadata object.
    pub fn set_node_metadata(
        &mut self,
        p: V3s16,
        meta: NodeMetadata,
    ) -> Result<Option<NodeMetadata>, SerializationError> {
        let blockpos = get_node_block_pos(p);
        let p_rel = V3s16::new(
            p.x - blockpos.x * MAP_BLOCKSIZE as i16,
            p.y - blockpos.y * MAP_BLOCKSIZE as i16,
            p.z - blockpos.z * MAP_BLOCKSIZE as i16,
        );
        let block = self
            .get_block_no_create_no_ex(blockpos)
            .ok_or(SerializationError::Serialization(
                "Map::setNodeMetadata(): Block not found".into(),
            ))?;
        Ok(block.m_node_metadata.set(p_rel, meta))
    }

    /// `removeNodeMetadata` — returns the removed metadata, if any.
    pub fn remove_node_metadata(&mut self, p: V3s16) -> Option<NodeMetadata> {
        let blockpos = get_node_block_pos(p);
        let p_rel = V3s16::new(
            p.x - blockpos.x * MAP_BLOCKSIZE as i16,
            p.y - blockpos.y * MAP_BLOCKSIZE as i16,
            p.z - blockpos.z * MAP_BLOCKSIZE as i16,
        );
        let block = self.get_block_no_create_no_ex(blockpos)?;
        block.m_node_metadata.remove(p_rel)
    }

    ////
    //// Node timers (coordinate wrappers to MapBlock)
    ////

    /// `getNodeTimer`
    pub fn get_node_timer(&mut self, p: V3s16) -> NodeTimer {
        let blockpos = get_node_block_pos(p);
        let p_rel = V3s16::new(
            p.x - blockpos.x * MAP_BLOCKSIZE as i16,
            p.y - blockpos.y * MAP_BLOCKSIZE as i16,
            p.z - blockpos.z * MAP_BLOCKSIZE as i16,
        );
        let Some(block) = self.get_block_no_create_no_ex(blockpos) else {
            return NodeTimer::at_position(p);
        };
        let t = block.get_node_timer(p_rel);
        NodeTimer::new(t.timeout, t.elapsed, p)
    }

    /// `setNodeTimer`
    pub fn set_node_timer(&mut self, t: NodeTimer) {
        let blockpos = get_node_block_pos(t.position);
        let p_rel = V3s16::new(
            t.position.x - blockpos.x * MAP_BLOCKSIZE as i16,
            t.position.y - blockpos.y * MAP_BLOCKSIZE as i16,
            t.position.z - blockpos.z * MAP_BLOCKSIZE as i16,
        );
        if let Some(block) = self.get_block_no_create_no_ex(blockpos) {
            block.set_node_timer(NodeTimer::new(t.timeout, t.elapsed, p_rel));
        }
    }

    /// `removeNodeTimer`
    pub fn remove_node_timer(&mut self, p: V3s16) {
        let blockpos = get_node_block_pos(p);
        let p_rel = V3s16::new(
            p.x - blockpos.x * MAP_BLOCKSIZE as i16,
            p.y - blockpos.y * MAP_BLOCKSIZE as i16,
            p.z - blockpos.z * MAP_BLOCKSIZE as i16,
        );
        if let Some(block) = self.get_block_no_create_no_ex(blockpos) {
            block.remove_node_timer(p_rel);
        }
    }

    ////
    //// Utilities
    ////

    /// `forEachNodeInArea` — iterates through all nodes in the area in an
    /// unspecified order. The callback takes (position, node) and returns
    /// false to stop early.
    pub fn for_each_node_in_area(
        &mut self,
        minp: V3s16,
        maxp: V3s16,
        mut func: impl FnMut(V3s16, MapNode) -> bool,
    ) {
        let bpmin = get_node_block_pos(minp);
        let bpmax = get_node_block_pos(maxp);
        for bz in bpmin.z..=bpmax.z {
            for bx in bpmin.x..=bpmax.x {
                for by in bpmin.y..=bpmax.y {
                    // y is iterated innermost to make use of the sector cache.
                    let bp = V3s16::new(bx, by, bz);
                    let mut block = self.get_block_no_create_no_ex(bp);
                    let basep = V3s16::new(
                        bp.x * MAP_BLOCKSIZE as i16,
                        bp.y * MAP_BLOCKSIZE as i16,
                        bp.z * MAP_BLOCKSIZE as i16,
                    );
                    let minx_block = rangelim(minp.x - basep.x, 0, MAP_BLOCKSIZE as i16 - 1);
                    let miny_block = rangelim(minp.y - basep.y, 0, MAP_BLOCKSIZE as i16 - 1);
                    let minz_block = rangelim(minp.z - basep.z, 0, MAP_BLOCKSIZE as i16 - 1);
                    let maxx_block = rangelim(maxp.x - basep.x, 0, MAP_BLOCKSIZE as i16 - 1);
                    let maxy_block = rangelim(maxp.y - basep.y, 0, MAP_BLOCKSIZE as i16 - 1);
                    let maxz_block = rangelim(maxp.z - basep.z, 0, MAP_BLOCKSIZE as i16 - 1);
                    for z_block in minz_block..=maxz_block {
                        for y_block in miny_block..=maxy_block {
                            for x_block in minx_block..=maxx_block {
                                let p = V3s16::new(
                                    basep.x + x_block,
                                    basep.y + y_block,
                                    basep.z + z_block,
                                );
                                let n = if let Some(b) = &mut block {
                                    b.get_node_no_check(V3s16::new(x_block, y_block, z_block))
                                } else {
                                    MapNode::from_content(CONTENT_IGNORE)
                                };
                                if !func(p, n) {
                                    return;
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// `rangelim` (upstream: util/numeric.h)
fn rangelim(v: i16, min: i16, max: i16) -> i16 {
    if v < min {
        min
    } else if v > max {
        max
    } else {
        v
    }
}

/// `sortBoxVerticies` (upstream: util/numeric.h)
fn sort_box_vertices(p1: &mut V3s16, p2: &mut V3s16) {
    if p1.x > p2.x {
        std::mem::swap(&mut p1.x, &mut p2.x);
    }
    if p1.y > p2.y {
        std::mem::swap(&mut p1.y, &mut p2.y);
    }
    if p1.z > p2.z {
        std::mem::swap(&mut p1.z, &mut p2.z);
    }
}

/// `set_node_in_block` — never allow placing CONTENT_IGNORE.
fn set_node_in_block(
    gamedef: &Rc<RefCell<dyn GameDef>>,
    block: &mut MapBlock,
    relpos: V3s16,
    n: MapNode,
) {
    if n.get_content() == CONTENT_IGNORE {
        // upstream logs an error and keeps the old node
        return;
    }
    let _ = gamedef;
    block.set_node_no_check(relpos, n);
}
