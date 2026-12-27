//! Voxel algorithms (upstream: `src/voxelalgorithms.{h,cpp}`) plus the
//! map-backed voxel manipulator `MmVManip` (upstream: `class MMVManip` in
//! `src/map.h` / `map.cpp`).
//!
//! Port notes (bit-exactness):
//! * Upstream `ChangingLight` stores a `MapBlock *`; blocks cannot be
//!   unloaded during a light update, so the Rust port stores the block
//!   position and re-looks the block up in the map on every access. The
//!   visiting order and all arithmetic are identical.
//! * Upstream `std::map<v3s16, MapBlock*> modified_blocks` becomes
//!   `BTreeSet<V3s16>` (the set of modified block positions).
//! * Upstream `MMVManip` holds a `Map *`; the Rust `MmVManip` takes the map
//!   as a parameter on `initial_emerge`/`blit_back_all` instead.
//! * The side-spill quirk is preserved exactly: when a node's new light is
//!   probed from its neighbors, a *sunlit* neighbor column (LIGHT_SUN = 15)
//!   contributes `spread - 1 = 14` — this is why the unittest expects day
//!   light `14` at `(-10, 0, 0)` and `13` at `(9, 9, -9)` after placing a
//!   hole into a sunlit box. Do not "fix" this.

// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2010-2013 celeron55, Perttu Ahola <celeron55@gmail.com>

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::rc::Rc;

use crate::irr_math::{V3f, V3s16};
use crate::light::{LIGHT_MAX, LIGHT_SUN};
use crate::map::Map;
use crate::mapblock::{
    get_node_block_pos, get_node_block_pos_with_offset, GameDef, MapBlock,
    MOD_REASON_VMANIP, MOD_STATE_WRITE_NEEDED,
};
use crate::mapnode::{ContentLightingFlags, LightBank, MapNode, CONTENT_IGNORE};
use crate::mapsector::V2s16;
use crate::voxel::{VoxelArea, VoxelManipulator, VOXELFLAG_NO_DATA};

pub type ModifiedBlocks = BTreeSet<V3s16>;

// The block size helpers used all over this module.
// Upstream `BS` in map code is the map block size (16), NOT the client
// network block size constant in mapblock.rs — block-position arithmetic
// here must match getNodeBlockPos/MAP_BLOCKSIZE.
const BS: i16 = crate::mapblock::MAP_BLOCKSIZE as i16;
const MB: i16 = crate::mapblock::MAP_BLOCKSIZE as i16;

type Gd = Rc<RefCell<dyn GameDef>>;

/// Lighting flags of a node, resolving through the gamedef (borrow-safe:
/// the `RefCell` borrow is dropped immediately).
fn lf(gd: &Gd, n: MapNode) -> ContentLightingFlags {
    gd.borrow().ndef().get_lighting_flags(n.get_content())
}

/// Read a node from a block without creating it; `CONTENT_IGNORE` if the
/// block is absent (upstream: `getBlockNoCreateNoEx()->getNodeNoCheck()`).
fn node_at(map: &mut Map, bp: V3s16, rel: V3s16) -> MapNode {
    match map.get_block_no_create_no_ex(bp) {
        Some(b) => b.get_node_no_check(rel),
        None => MapNode::from_content(CONTENT_IGNORE),
    }
}

/// Write a node into a block without creating it; no-op if the block is
/// absent (upstream: `block->setNodeNoCheck()` on a block that is known to
/// exist).
fn set_node_at(map: &mut Map, bp: V3s16, rel: V3s16, n: MapNode) {
    if let Some(b) = map.get_block_no_create_no_ex(bp) {
        b.set_node_no_check(rel, n);
    }
}

fn set_lighting_complete_at(map: &mut Map, bp: V3s16, bank: LightBank, dir: u8, val: bool) {
    if let Some(b) = map.get_block_no_create_no_ex(bp) {
        b.set_lighting_complete_bank(bank, dir, val);
    }
}

fn block_exists(map: &mut Map, bp: V3s16) -> bool {
    map.get_block_no_create_no_ex(bp).is_some()
}

/*
    MMVManip
*/

/// `MMVManip` — a `VoxelManipulator` bound to a `Map` at call time.
pub struct MmVManip {
    pub vm: VoxelManipulator,
}

impl Default for MmVManip {
    fn default() -> Self {
        Self::new()
    }
}

impl MmVManip {
    pub fn new() -> Self {
        MmVManip {
            vm: VoxelManipulator::new(),
        }
    }

    /// `MMVManip::initialEmerge`
    pub fn initial_emerge(
        &mut self,
        map: &mut Map,
        p_min: V3s16,
        p_max: V3s16,
        load_if_inexistent: bool,
    ) {
        let area = VoxelArea::new(
            V3s16::new(p_min.x * BS, p_min.y * BS, p_min.z * BS),
            V3s16::new(
                (p_max.x + 1) * BS - 1,
                (p_max.y + 1) * BS - 1,
                (p_max.z + 1) * BS - 1,
            ),
        );
        self.vm.add_area(area);

        for z in p_min.z..=p_max.z {
            for y in p_min.y..=p_max.y {
                for x in p_min.x..=p_max.x {
                    let p = V3s16::new(x, y, z);
                    match map.get_block_no_create_no_ex(p) {
                        Some(block) => self.copy_block_from(block, p),
                        None => {
                            if load_if_inexistent {
                                if let Some(block) = map.emerge_block(p, true) {
                                    self.copy_block_from(block, p);
                                }
                            } else {
                                // Mark area inexistent
                                let a = VoxelArea::new(
                                    V3s16::new(x * BS, y * BS, z * BS),
                                    V3s16::new(
                                        (x + 1) * BS - 1,
                                        (y + 1) * BS - 1,
                                        (z + 1) * BS - 1,
                                    ),
                                );
                                self.vm.set_flags(a, VOXELFLAG_NO_DATA);
                            }
                        }
                    }
                }
            }
        }
    }

    fn copy_block_from(&mut self, block: &MapBlock, bp: V3s16) {
        for zn in 0..BS {
            for yn in 0..BS {
                for xn in 0..BS {
                    let p = V3s16::new(bp.x * BS + xn, bp.y * BS + yn, bp.z * BS + zn);
                    let i = self.vm.m_area.index_p(p) as usize;
                    self.vm.m_data[i] = block.get_node_no_check_xyz(xn, yn, zn);
                    self.vm.m_flags[i] &= !VOXELFLAG_NO_DATA;
                }
            }
        }
    }

    /// Upstream `getCoveredBlocks` check: does *any* node of this block have
    /// data?
    fn has_any_data(&self, bp: V3s16) -> bool {
        for z in 0..BS {
            for y in 0..BS {
                for x in 0..BS {
                    let p = V3s16::new(bp.x * BS + x, bp.y * BS + y, bp.z * BS + z);
                    if self.vm.m_flags[self.vm.m_area.index_p(p) as usize] & VOXELFLAG_NO_DATA
                        == 0
                    {
                        return true;
                    }
                }
            }
        }
        false
    }

    /// `MMVManip::blitBackAll` — copies all blocks with data back to the map.
    pub fn blit_back_all(
        &self,
        map: &mut Map,
        mut modified_blocks: Option<&mut ModifiedBlocks>,
        overwrite_generated: bool,
    ) {
        if self.vm.m_area.has_empty_extent() {
            return;
        }
        let bpmin = get_node_block_pos(self.vm.m_area.min_edge);
        let bpmax = get_node_block_pos(self.vm.m_area.max_edge);

        for z in bpmin.z..=bpmax.z {
            for y in bpmin.y..=bpmax.y {
                for x in bpmin.x..=bpmax.x {
                    let bp = V3s16::new(x, y, z);
                    if !self.has_any_data(bp) {
                        continue;
                    }
                    let Some(block) = map.get_block_no_create_no_ex(bp) else {
                        continue;
                    };
                    if !overwrite_generated && block.is_generated() {
                        continue;
                    }
                    for zn in 0..BS {
                        for yn in 0..BS {
                            for xn in 0..BS {
                                let p = V3s16::new(x * BS + xn, y * BS + yn, z * BS + zn);
                                let i = self.vm.m_area.index_p(p) as usize;
                                if self.vm.m_flags[i] & VOXELFLAG_NO_DATA != 0 {
                                    continue;
                                }
                                block.set_node_no_check_xyz(xn, yn, zn, self.vm.m_data[i]);
                            }
                        }
                    }
                    block.raise_modified(MOD_STATE_WRITE_NEEDED, MOD_REASON_VMANIP);
                    block.expire_is_air_cache();
                    if let Some(mb) = modified_blocks.as_deref_mut() {
                        mb.insert(bp);
                    }
                }
            }
        }
    }
}

/*
    Light update algorithms
*/

/// A direction: 0=X+, 1=Y+, 2=Z+, 3=Z-, 4=Y-, 5=X-, 6=no direction.
/// Two directions are opposite only if their sum is 5.
type Direction = u8;

/// Contains information about a node whose light is about to change.
#[derive(Debug, Clone, Copy)]
struct ChangingLight {
    /// Relative position of the node in its map block (0..=15).
    rel_position: V3s16,
    /// Position of the node's block.
    block_position: V3s16,
    /// Direction from the node that caused this node's changing to this node.
    source_direction: Direction,
}

/// A fast, priority queue-like container for `ChangingLight`s, ordered by
/// light levels; the brightest light is returned first.
#[derive(Debug)]
struct LightQueue {
    lights: Vec<Vec<ChangingLight>>, // index = light level, LIGHT_SUN + 1 entries
    max_light: u8,
}

impl LightQueue {
    fn new() -> Self {
        LightQueue {
            lights: vec![Vec::new(); LIGHT_SUN as usize + 1],
            max_light: LIGHT_SUN,
        }
    }

    fn clear(&mut self) {
        self.max_light = LIGHT_SUN;
        for l in self.lights.iter_mut() {
            l.clear();
        }
    }

    /// Returns the next brightest `ChangingLight` and removes it from the
    /// queue. If the queue was empty, `None` is returned.
    fn next(&mut self) -> Option<(u8, ChangingLight)> {
        while self.lights[self.max_light as usize].is_empty() {
            if self.max_light == 0 {
                return None;
            }
            self.max_light -= 1;
        }
        let light = self.max_light;
        let data = self.lights[light as usize].pop();
        match data {
            Some(d) => Some((light, d)),
            None => panic!("queue entry must exist"),
        }
    }

    fn push(&mut self, light: u8, rel_pos: V3s16, block_pos: V3s16, source_dir: Direction) {
        debug_assert!(light <= LIGHT_SUN);
        self.lights[light as usize].push(ChangingLight {
            rel_position: rel_pos,
            block_position: block_pos,
            source_direction: source_dir,
        });
    }
}

/// neighbor_dirs[i] points towards the direction i.
const NEIGHBOR_DIRS: [V3s16; 6] = [
    V3s16::new(1, 0, 0),  // 0 right (X+)
    V3s16::new(0, 1, 0),  // 1 top (Y+)
    V3s16::new(0, 0, 1),  // 2 back (Z+)
    V3s16::new(0, 0, -1), // 3 front (Z-)
    V3s16::new(0, -1, 0), // 4 bottom (Y-)
    V3s16::new(-1, 0, 0), // 5 left (X-)
];

/// Transforms the given map block offset by one node towards the specified
/// direction. Returns true if the block changed.
fn step_rel_block_pos(dir: Direction, rel_pos: &mut V3s16, block_pos: &mut V3s16) -> bool {
    match dir {
        0 => {
            if rel_pos.x < BS - 1 {
                rel_pos.x += 1;
            } else {
                rel_pos.x = 0;
                block_pos.x += 1;
                return true;
            }
        }
        1 => {
            if rel_pos.y < BS - 1 {
                rel_pos.y += 1;
            } else {
                rel_pos.y = 0;
                block_pos.y += 1;
                return true;
            }
        }
        2 => {
            if rel_pos.z < BS - 1 {
                rel_pos.z += 1;
            } else {
                rel_pos.z = 0;
                block_pos.z += 1;
                return true;
            }
        }
        3 => {
            if rel_pos.z > 0 {
                rel_pos.z -= 1;
            } else {
                rel_pos.z = BS - 1;
                block_pos.z -= 1;
                return true;
            }
        }
        4 => {
            if rel_pos.y > 0 {
                rel_pos.y -= 1;
            } else {
                rel_pos.y = BS - 1;
                block_pos.y -= 1;
                return true;
            }
        }
        5 => {
            if rel_pos.x > 0 {
                rel_pos.x -= 1;
            } else {
                rel_pos.x = BS - 1;
                block_pos.x -= 1;
                return true;
            }
        }
        _ => {}
    }
    false
}

/// Removes all light that is potentially emitted by the specified light
/// sources. These nodes will have zero light. Returns all nodes whose light
/// became zero but should be re-lighted.
fn unspread_light(
    map: &mut Map,
    gd: &Gd,
    bank: LightBank,
    from_nodes: &mut LightQueue,
    light_sources: &mut LightQueue,
    modified_blocks: &mut ModifiedBlocks,
) {
    while let Some((current_light, current)) = from_nodes.next() {
        // There is no brightest neighbor
        let mut source_dir: Direction = 6;
        // The current node
        let node = node_at(map, current.block_position, current.rel_position);
        let f = lf(gd, node);
        // If the node emits light, it behaves like it had a brighter neighbor.
        let mut brightest_neighbor_light = f.light_source + 1;
        for i in 0..6u8 {
            // The node that changed this node has already zero light and it
            // can't give light to this node
            if current.source_direction + i == 5 {
                continue;
            }
            // Get the neighbor's position and block
            let mut neighbor_rel_pos = current.rel_position;
            let mut neighbor_block_pos = current.block_position;
            let crossed_block =
                step_rel_block_pos(i, &mut neighbor_rel_pos, &mut neighbor_block_pos);
            if crossed_block && !block_exists(map, neighbor_block_pos) {
                set_lighting_complete_at(map, current.block_position, bank, i, false);
                continue;
            }
            // Get the neighbor itself
            let mut neighbor =
                node_at(map, neighbor_block_pos, neighbor_rel_pos);
            let neighbor_f = lf(gd, neighbor);
            let mut neighbor_light = neighbor.get_light_raw(bank, neighbor_f);
            // If the neighbor has at least as much light as this node, then
            // it won't lose its light, since it should have been added to
            // from_nodes earlier, so its light would be zero.
            if neighbor_f.light_propagates && neighbor_light < current_light {
                // Unlight, but only if the node has light.
                if neighbor_light > 0 {
                    neighbor.set_light(bank, 0, neighbor_f);
                    set_node_at(map, neighbor_block_pos, neighbor_rel_pos, neighbor);
                    from_nodes.push(neighbor_light, neighbor_rel_pos, neighbor_block_pos, i);
                    // The current node was modified earlier, so its block
                    // is in modified_blocks.
                    if current.block_position != neighbor_block_pos {
                        modified_blocks.insert(neighbor_block_pos);
                    }
                }
            } else {
                // The neighbor can light up this node.
                if neighbor_light < neighbor_f.light_source {
                    neighbor_light = neighbor_f.light_source;
                }
                if brightest_neighbor_light < neighbor_light {
                    brightest_neighbor_light = neighbor_light;
                    source_dir = i;
                }
            }
        }
        // If the brightest neighbor is able to light up this node, then add
        // this node to the output nodes.
        if brightest_neighbor_light > 1 && f.light_propagates {
            brightest_neighbor_light -= 1;
            light_sources.push(
                brightest_neighbor_light,
                current.rel_position,
                current.block_position,
                if source_dir == 6 { 6 } else { 5 - source_dir },
            );
        }
    }
}

/// Spreads light from the specified starting nodes.
fn spread_light(
    map: &mut Map,
    gd: &Gd,
    bank: LightBank,
    light_sources: &mut LightQueue,
    modified_blocks: &mut ModifiedBlocks,
) {
    while let Some((spreading_light_v, current)) = light_sources.next() {
        let spreading_light = spreading_light_v - 1;
        for i in 0..6u8 {
            // This node can't light up its light source
            if current.source_direction + i == 5 {
                continue;
            }
            let mut neighbor_rel_pos = current.rel_position;
            let mut neighbor_block_pos = current.block_position;
            let crossed_block =
                step_rel_block_pos(i, &mut neighbor_rel_pos, &mut neighbor_block_pos);
            if crossed_block && !block_exists(map, neighbor_block_pos) {
                set_lighting_complete_at(map, current.block_position, bank, i, false);
                continue;
            }
            let mut neighbor = node_at(map, neighbor_block_pos, neighbor_rel_pos);
            let f = lf(gd, neighbor);
            if f.light_propagates {
                // Light up the neighbor, if it has less light than it should.
                let neighbor_light = neighbor.get_light_raw(bank, f);
                if neighbor_light < spreading_light {
                    neighbor.set_light(bank, spreading_light, f);
                    set_node_at(map, neighbor_block_pos, neighbor_rel_pos, neighbor);
                    light_sources.push(
                        spreading_light,
                        neighbor_rel_pos,
                        neighbor_block_pos,
                        i,
                    );
                    // The current node was modified earlier, so its block
                    // is in modified_blocks.
                    if current.block_position != neighbor_block_pos {
                        modified_blocks.insert(neighbor_block_pos);
                    }
                }
            }
        }
    }
}

/// Returns true if the node gets sunlight from the node above it.
pub fn is_sunlight_above(map: &mut Map, pos: V3s16, gd: &Gd) -> bool {
    let mut sunlight = true;
    let (source_block_pos, source_rel_pos) =
        get_node_block_pos_with_offset(V3s16::new(pos.x, pos.y + 1, pos.z));
    // If the node above has sunlight, this node also can get it.
    let above_exists = block_exists(map, source_block_pos);
    if above_exists {
        let above = node_at(map, source_block_pos, source_rel_pos);
        if above.get_content() == CONTENT_IGNORE {
            // Trust heuristics
            let underground = map
                .get_block_no_create_no_ex(source_block_pos)
                .map(|b| b.get_is_underground())
                .unwrap_or(false);
            if underground {
                sunlight = false;
            }
        } else {
            let above_f = lf(gd, above);
            if above.get_light(LightBank::Day, above_f) != LIGHT_SUN {
                // If the node above doesn't have sunlight, this node is in
                // shadow.
                sunlight = false;
            }
        }
    } else {
        // But if there is no node above, then use heuristics
        let node_block = map.get_block_no_create_no_ex(get_node_block_pos(pos));
        sunlight = match node_block {
            None => false,
            Some(b) => !b.get_is_underground(),
        };
    }
    sunlight
}

/// The banks processed by [`update_lighting_nodes`], in upstream order.
const BANKS: [LightBank; 2] = [LightBank::Day, LightBank::Night];

/// `update_lighting_nodes` — updates the lighting on the map.
///
/// The result will be correct only if no nodes were changed except the given
/// ones. Before calling this procedure make sure that all new nodes on the
/// map have zero light level!
pub fn update_lighting_nodes(
    map: &mut Map,
    oldnodes: &[(V3s16, MapNode)],
    modified_blocks: &mut ModifiedBlocks,
) {
    let gd = Rc::clone(map.gamedef());
    let mut disappearing_lights = LightQueue::new();
    let mut light_sources = LightQueue::new();

    // Process each light bank separately
    for bank in BANKS {
        disappearing_lights.clear();
        light_sources.clear();
        // Nodes that are brighter than the brightest modified node was won't
        // change, since they didn't get their light from a modified node.
        let mut min_safe_light = 0u8;
        for (_, n) in oldnodes {
            let old_light = n.get_light(bank, lf(&gd, *n));
            if old_light > min_safe_light {
                min_safe_light = old_light;
            }
        }
        // If only one node changed, even nodes with the same brightness
        // didn't get their light from the changed node.
        if oldnodes.len() > 1 {
            min_safe_light += 1;
        }
        // For each changed node process sunlight and initialize
        for (p, old_node) in oldnodes {
            // Get position and block of the changed node
            let (block_pos, rel_pos) = get_node_block_pos_with_offset(*p);
            if !block_exists(map, block_pos) {
                continue;
            }
            // Get the new node
            let n = node_at(map, block_pos, rel_pos);

            // Light of the old node
            let old_light = old_node.get_light(bank, lf(&gd, *old_node));

            // Add the block of the added node to modified_blocks
            modified_blocks.insert(block_pos);

            // Get new light level of the node
            let mut new_light = 0u8;
            let f = lf(&gd, n);
            if f.light_propagates {
                if bank == LightBank::Day && f.sunlight_propagates && is_sunlight_above(map, *p, &gd)
                {
                    new_light = LIGHT_SUN;
                } else {
                    new_light = f.light_source;
                    for neighbor_dir in NEIGHBOR_DIRS {
                        let p2 = *p + neighbor_dir;
                        let (n2, is_valid_position) = map.get_node(p2);
                        if is_valid_position {
                            let spread = n2.get_light(bank, lf(&gd, n2));
                            // If it is sure that the neighbor won't be
                            // unlighted, its light can spread to this node.
                            if spread > new_light && spread >= min_safe_light {
                                new_light = spread - 1;
                            }
                        }
                    }
                }
            } else {
                // If this is an opaque node, it still can emit light.
                new_light = f.light_source;
            }

            if new_light > 0 {
                light_sources.push(new_light, rel_pos, block_pos, 6);
            }

            if new_light < old_light {
                // The node became opaque or doesn't provide as much light as
                // the previous one, so it must be unlighted.

                // Add to unlight queue
                let mut n = n;
                n.set_light(bank, 0, f);
                set_node_at(map, block_pos, rel_pos, n);
                disappearing_lights.push(old_light, rel_pos, block_pos, 6);

                // Remove sunlight, if there was any
                if bank == LightBank::Day && old_light == LIGHT_SUN {
                    let mut y = p.y - 1;
                    loop {
                        let n2pos = V3s16::new(p.x, y, p.z);
                        let (n2, is_valid_position) = map.get_node(n2pos);
                        if !is_valid_position {
                            break;
                        }
                        // If this node doesn't have sunlight, the nodes
                        // below it don't have too.
                        let f2 = lf(&gd, n2);
                        if n2.get_light(LightBank::Day, f2) != LIGHT_SUN {
                            break;
                        }
                        // Remove sunlight and add to unlight queue.
                        let mut n2 = n2;
                        n2.set_light(LightBank::Day, 0, f2);
                        let _ = map.set_node(n2pos, n2);
                        let (block_pos2, rel_pos2) = get_node_block_pos_with_offset(n2pos);
                        modified_blocks.insert(block_pos2);
                        disappearing_lights.push(
                            LIGHT_SUN,
                            rel_pos2,
                            block_pos2,
                            4, /* The node above caused the change */
                        );
                        y -= 1;
                    }
                }
            } else if new_light > old_light {
                // It is sure that the node provides more light than the
                // previous one, unlighting is not necessary.
                // Propagate sunlight
                if bank == LightBank::Day && new_light == LIGHT_SUN {
                    let mut y = p.y - 1;
                    loop {
                        let n2pos = V3s16::new(p.x, y, p.z);
                        let (n2, is_valid_position) = map.get_node(n2pos);
                        if !is_valid_position {
                            break;
                        }
                        // This should not happen, but if the node has
                        // sunlight then the iteration should stop.
                        let f2 = lf(&gd, n2);
                        if n2.get_light(LightBank::Day, f2) == LIGHT_SUN {
                            break;
                        }
                        // If the node terminates sunlight, stop.
                        if !f2.sunlight_propagates {
                            break;
                        }
                        let (block_pos2, rel_pos2) = get_node_block_pos_with_offset(n2pos);
                        modified_blocks.insert(block_pos2);
                        // Mark node for lighting.
                        light_sources.push(LIGHT_SUN, rel_pos2, block_pos2, 4);
                        y -= 1;
                    }
                }
            }
        }
        // Remove lights
        unspread_light(
            map,
            &gd,
            bank,
            &mut disappearing_lights,
            &mut light_sources,
            modified_blocks,
        );
        // Initialize light values for light spreading.
        for i in 0..=LIGHT_SUN {
            let batch: Vec<ChangingLight> = light_sources.lights[i as usize].clone();
            for cl in batch {
                let n = node_at(map, cl.block_position, cl.rel_position);
                let mut n = n;
                n.set_light(bank, i, lf(&gd, n));
                set_node_at(map, cl.block_position, cl.rel_position, n);
            }
        }
        // Spread lights.
        spread_light(map, &gd, bank, &mut light_sources, modified_blocks);
    }
}

/*
    Border lighting and bulk updates
*/

/// Borders of a map block in relative node coordinates. Compatible with type
/// `direction`.
fn block_borders() -> [VoxelArea; 6] {
    let b = MB - 1;
    [
        VoxelArea::new(V3s16::new(b, 0, 0), V3s16::new(b, b, b)), // X+
        VoxelArea::new(V3s16::new(0, b, 0), V3s16::new(b, b, b)), // Y+
        VoxelArea::new(V3s16::new(0, 0, b), V3s16::new(b, b, b)), // Z+
        VoxelArea::new(V3s16::new(0, 0, 0), V3s16::new(b, b, 0)), // Z-
        VoxelArea::new(V3s16::new(0, 0, 0), V3s16::new(b, 0, b)), // Y-
        VoxelArea::new(V3s16::new(0, 0, 0), V3s16::new(0, b, b)), // X-
    ]
}

/// Returns true if the node's light is the same as the maximum of its light
/// source and its brightest neighbor minus one.
fn is_light_locally_correct(map: &mut Map, gd: &Gd, bank: LightBank, pos: V3s16) -> bool {
    let (n, _is_valid_position) = map.get_node(pos);
    let f = lf(gd, n);
    if !f.has_light {
        return true;
    }
    let light = n.get_light(bank, f);
    let mut brightest_neighbor = f.light_source + 1;
    for neighbor_dir in NEIGHBOR_DIRS {
        let (n2, valid) = map.get_node(pos + neighbor_dir);
        if valid {
            let light2 = n2.get_light(bank, lf(gd, n2));
            if brightest_neighbor < light2 {
                brightest_neighbor = light2;
            }
        }
    }
    brightest_neighbor == light + 1
}

/// `update_block_border_lighting` — updates borders of the given mapblock.
/// Only updates if the block was marked with incomplete lighting and the
/// neighbor is also loaded.
pub fn update_block_border_lighting(
    map: &mut Map,
    blockpos: V3s16,
    modified_blocks: &mut ModifiedBlocks,
) {
    let gd = Rc::clone(map.gamedef());
    let mut disappearing_lights = LightQueue::new();
    let mut light_sources = LightQueue::new();

    for bank in BANKS {
        disappearing_lights.clear();
        light_sources.clear();
        // Get incorrect lights
        for d in 0..6u8 {
            // For each direction
            // Get neighbor block
            let otherpos = blockpos + NEIGHBOR_DIRS[d as usize];
            if !block_exists(map, otherpos) {
                continue;
            }
            // Only update if lighting was not completed.
            let block_complete = map
                .get_block_no_create_no_ex(blockpos)
                .map(|b| b.is_lighting_complete(bank, d))
                .unwrap_or(true);
            let other_complete = map
                .get_block_no_create_no_ex(otherpos)
                .map(|b| b.is_lighting_complete(bank, 5 - d))
                .unwrap_or(true);
            if block_complete && other_complete {
                continue;
            }
            // Reset flags
            set_lighting_complete_at(map, blockpos, bank, d, true);
            set_lighting_complete_at(map, otherpos, bank, 5 - d, true);

            // The two blocks and their connecting surfaces
            let areas = block_borders();
            let a_other = areas[5 - d as usize];
            let a_block = areas[d as usize];
            // For both blocks
            for blocknum in 0..2u8 {
                let (bp, a) = if blocknum == 0 {
                    (blockpos, a_block)
                } else {
                    (otherpos, a_other)
                };
                // For all nodes
                for x in a.min_edge.x..=a.max_edge.x {
                    for z in a.min_edge.z..=a.max_edge.z {
                        for y in a.min_edge.y..=a.max_edge.y {
                            let rel = V3s16::new(x, y, z);
                            let n = node_at(map, bp, rel);
                            let f = lf(&gd, n);
                            let light = n.get_light(bank, f);
                            // Sunlight is fixed
                            if light < LIGHT_SUN {
                                // Unlight if not correct
                                if !is_light_locally_correct(
                                    map,
                                    &gd,
                                    bank,
                                    V3s16::new(
                                        x + bp.x * MB,
                                        y + bp.y * MB,
                                        z + bp.z * MB,
                                    ),
                                ) {
                                    // Initialize for unlighting
                                    let mut n = n;
                                    n.set_light(bank, 0, lf(&gd, n));
                                    set_node_at(map, bp, rel, n);
                                    modified_blocks.insert(bp);
                                    disappearing_lights.push(light, rel, bp, 6);
                                }
                            }
                        }
                    }
                }
            }
        }
        // Remove lights
        unspread_light(
            map,
            &gd,
            bank,
            &mut disappearing_lights,
            &mut light_sources,
            modified_blocks,
        );
        // Initialize light values for light spreading.
        for i in 0..=LIGHT_SUN {
            let batch: Vec<ChangingLight> = light_sources.lights[i as usize].clone();
            for cl in batch {
                let n = node_at(map, cl.block_position, cl.rel_position);
                let mut n = n;
                n.set_light(bank, i, lf(&gd, n));
                set_node_at(map, cl.block_position, cl.rel_position, n);
            }
        }
        // Spread lights.
        spread_light(map, &gd, bank, &mut light_sources, modified_blocks);
    }
}

/*
    Bulk light updates
*/

#[derive(Debug, Clone, Copy)]
struct SunlightPropagationUnit {
    /// (x, z) relative node coordinates in the target block.
    relative_pos: V2s16,
    is_sunlit: bool,
}

#[derive(Debug, Default)]
struct SunlightPropagationData {
    data: Vec<SunlightPropagationUnit>,
    target_block: V3s16,
}

type SunlightGrid = [[bool; 16]; 16];

/// Returns incoming sunlight for one map block. If the block above is not
/// found, it is loaded.
fn is_sunlight_above_block(
    map: &mut Map,
    pos: V3s16,
    gd: &Gd,
    light: &mut SunlightGrid,
) {
    let source_block_pos = V3s16::new(pos.x, pos.y + 1, pos.z);
    // Get or load source block. It might take a while to load, but
    // correcting incorrect sunlight may be even slower.
    // Trust only generated blocks.
    let source_generated = map
        .emerge_block(source_block_pos, false)
        .map(|b| b.is_generated())
        .unwrap_or(false);
    if source_generated {
        // For each column:
        for z in 0..MB {
            for x in 0..MB {
                // Get the bottom node.
                let above = node_at(map, source_block_pos, V3s16::new(x, 0, z));
                let above_f = lf(gd, above);
                light[z as usize][x as usize] =
                    above.get_light(LightBank::Day, above_f) == LIGHT_SUN;
            }
        }
    } else {
        // But if there is no block above, then use heuristics
        let sunlight = match map.get_block_no_create_no_ex(pos) {
            None => false, // This should not happen.
            Some(b) => !b.get_is_underground(),
        };
        for z in 0..MB {
            for x in 0..MB {
                light[z as usize][x as usize] = sunlight;
            }
        }
    }
}

/// Propagates sunlight down in a given map block.
///
/// Returns true if the block was modified, false otherwise.
fn propagate_block_sunlight(
    map: &mut Map,
    gd: &Gd,
    data: &mut SunlightPropagationData,
    unlight: &mut LightQueue,
    relight: &mut LightQueue,
) -> bool {
    let mut modified = false;
    // Get the block.
    if !block_exists(map, data.target_block) {
        // The work is done if the block does not contain data.
        data.data.clear();
        return false;
    }
    // For each changing column of nodes:
    let mut index = 0usize;
    while index < data.data.len() {
        let it = data.data[index];
        // Relative position of the currently inspected node.
        let mut current_pos = V3s16::new(it.relative_pos.x, MB - 1, it.relative_pos.y);
        if it.is_sunlit {
            // Propagate sunlight. For each node downwards:
            while current_pos.y >= 0 {
                let n = node_at(map, data.target_block, current_pos);
                let f = lf(gd, n);
                if n.get_light_raw(LightBank::Day, f) < LIGHT_SUN && f.sunlight_propagates {
                    // This node gets sunlight.
                    let mut n = n;
                    n.set_light(LightBank::Day, LIGHT_SUN, f);
                    set_node_at(map, data.target_block, current_pos, n);
                    modified = true;
                    relight.push(LIGHT_SUN, current_pos, data.target_block, 4);
                } else {
                    // Light already valid, propagation stopped.
                    break;
                }
                current_pos.y -= 1;
            }
        } else {
            // Propagate shadow. For each node downwards:
            while current_pos.y >= 0 {
                let n = node_at(map, data.target_block, current_pos);
                let f = lf(gd, n);
                if n.get_light_raw(LightBank::Day, f) == LIGHT_SUN {
                    // The sunlight is no longer valid.
                    let mut n = n;
                    n.set_light(LightBank::Day, 0, f);
                    set_node_at(map, data.target_block, current_pos, n);
                    modified = true;
                    unlight.push(LIGHT_SUN, current_pos, data.target_block, 4);
                } else {
                    // Reached shadow, propagation stopped.
                    break;
                }
                current_pos.y -= 1;
            }
        }
        if current_pos.y >= 0 {
            // Propagation stopped, remove from data.
            data.data.swap_remove(index);
        } else {
            index += 1;
        }
    }
    modified
}

/// Borders of a map block in relative node coordinates. The areas do not
/// overlap. Compatible with type `direction`.
fn block_pads() -> [VoxelArea; 6] {
    let b1 = MB - 1;
    let b2 = MB - 2;
    [
        VoxelArea::new(V3s16::new(b1, 0, 0), V3s16::new(b1, b1, b1)), // X+
        VoxelArea::new(V3s16::new(1, b1, 0), V3s16::new(b2, b1, b1)), // Y+
        VoxelArea::new(V3s16::new(1, 1, b1), V3s16::new(b2, b2, b1)), // Z+
        VoxelArea::new(V3s16::new(1, 1, 0), V3s16::new(b2, b2, 0)),   // Z-
        VoxelArea::new(V3s16::new(1, 0, 0), V3s16::new(b2, 0, b1)),   // Y-
        VoxelArea::new(V3s16::new(0, 0, 0), V3s16::new(0, b1, b1)),   // X-
    ]
}

/// The common part of bulk light updates — it is always executed.
///
/// The procedure handles the correction of all lighting except direct
/// sunlight spreading.
fn finish_bulk_light_update(
    map: &mut Map,
    minblock: V3s16,
    maxblock: V3s16,
    unlight: &mut [LightQueue; 2],
    relight: &mut [LightQueue; 2],
    modified_blocks: &mut ModifiedBlocks,
) {
    let gd = Rc::clone(map.gamedef());

    // --- STEP 1: Do unlighting
    for (bank_i, bank) in BANKS.iter().enumerate() {
        unspread_light(map, &gd, *bank, &mut unlight[bank_i], &mut relight[bank_i],
            modified_blocks);
    }

    // --- STEP 2: Get all newly inserted light sources
    for bx in minblock.x..=maxblock.x {
        for by in minblock.y..=maxblock.y {
            for bz in minblock.z..=maxblock.z {
                let blockpos = V3s16::new(bx, by, bz);
                if !block_exists(map, blockpos) {
                    // Skip not existing blocks
                    continue;
                }
                // For each node in the block (upstream order: Z, X, Y):
                for rz in 0..MB {
                    for rx in 0..MB {
                        for ry in 0..MB {
                            let relpos = V3s16::new(rx, ry, rz);
                            let node = node_at(map, blockpos, relpos);
                            let f = lf(&gd, node);
                            // For each light bank
                            for (b, bank) in BANKS.iter().enumerate() {
                                let light = if f.has_light {
                                    node.get_light(*bank, f)
                                } else {
                                    f.light_source
                                };
                                if light > 1 {
                                    relight[b].push(light, relpos, blockpos, 6);
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    // --- STEP 3: do light spreading
    for (b, bank) in BANKS.iter().enumerate() {
        // Sunlight is already initialized.
        let maxlight = if b == 0 { LIGHT_MAX } else { LIGHT_SUN };
        // Initialize light values for light spreading.
        for i in 0..=maxlight {
            let batch: Vec<ChangingLight> = relight[b].lights[i as usize].clone();
            for cl in batch {
                let n = node_at(map, cl.block_position, cl.rel_position);
                let mut n = n;
                n.set_light(*bank, i, lf(&gd, n));
                set_node_at(map, cl.block_position, cl.rel_position, n);
            }
        }
        // Spread lights.
        spread_light(map, &gd, *bank, &mut relight[b], modified_blocks);
    }
}

/// `blit_back_with_light` — copies back nodes from a voxel manipulator to
/// the map and updates lighting. For server use only.
pub fn blit_back_with_light(
    map: &mut Map,
    vm: &mut MmVManip,
    modified_blocks: &mut ModifiedBlocks,
) {
    let gd = Rc::clone(map.gamedef());
    if vm.vm.m_area.has_empty_extent() {
        return;
    }
    let minblock = get_node_block_pos(vm.vm.m_area.min_edge);
    let maxblock = get_node_block_pos(vm.vm.m_area.max_edge);
    // First queue is for day light, second is for night light.
    let mut unlight = [LightQueue::new(), LightQueue::new()];
    let mut relight = [LightQueue::new(), LightQueue::new()];
    // Will hold sunlight data.
    let mut lights: SunlightGrid = [[false; 16]; 16];
    let mut data = SunlightPropagationData::default();

    // --- STEP 1: reset everything to sunlight
    for x in minblock.x..=maxblock.x {
        for z in minblock.z..=maxblock.z {
            // Extract sunlight above.
            is_sunlight_above_block(map, V3s16::new(x, maxblock.y, z), &gd, &mut lights);
            // Reset the voxel manipulator.
            fill_with_sunlight_vm(vm, &gd, V2s16::new(x * MB, z * MB), &mut lights);
            // Copy sunlight data
            data.target_block = V3s16::new(x, minblock.y - 1, z);
            for z2 in 0..MB {
                for x2 in 0..MB {
                    data.data.push(SunlightPropagationUnit {
                        relative_pos: V2s16::new(x2, z2),
                        is_sunlit: lights[z2 as usize][x2 as usize],
                    });
                }
            }
            // Propagate sunlight and shadow below the voxel manipulator.
            while !data.data.is_empty() {
                if propagate_block_sunlight(map, &gd, &mut data, &mut unlight[0],
                    &mut relight[0])
                {
                    modified_blocks.insert(data.target_block);
                }
                // Step downwards.
                data.target_block.y -= 1;
            }
        }
    }

    // --- STEP 2: Get nodes from borders to unlight
    // In case there are unloaded holes in the voxel manipulator unlight each
    // block.
    for bx in minblock.x..=maxblock.x {
        for by in minblock.y..=maxblock.y {
            for bz in minblock.z..=maxblock.z {
                let blockpos = V3s16::new(bx, by, bz);
                if !block_exists(map, blockpos) {
                    // Skip not existing blocks.
                    continue;
                }
                let offset = V3s16::new(bx * MB, by * MB, bz * MB);
                // For each border of the block:
                for a in block_pads() {
                    // For each node of the border (upstream order: Z, X, Y):
                    for rz in a.min_edge.z..=a.max_edge.z {
                        for rx in a.min_edge.x..=a.max_edge.x {
                            for ry in a.min_edge.y..=a.max_edge.y {
                                let relpos = V3s16::new(rx, ry, rz);
                                // Get old and new node
                                let oldnode = node_at(map, blockpos, relpos);
                                let oldf = lf(&gd, oldnode);
                                let newnode = vm.vm.get_node_no_ex_no_emerge(relpos + offset);
                                let newf = lf(&gd, newnode);
                                // For each light bank
                                for (b, bank) in BANKS.iter().enumerate() {
                                    let oldlight = if oldf.has_light {
                                        oldnode.get_light(*bank, oldf)
                                    } else {
                                        LIGHT_SUN // no light information, force unlighting
                                    };
                                    let newlight = if newf.has_light {
                                        newnode.get_light(*bank, newf)
                                    } else {
                                        newf.light_source
                                    };
                                    // If the new node is dimmer, unlight.
                                    if oldlight > newlight {
                                        unlight[b].push(oldlight, relpos, blockpos, 6);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    // --- STEP 3: All information extracted, overwrite
    vm.blit_back_all(map, Some(modified_blocks), true);

    // --- STEP 4: Finish light update
    finish_bulk_light_update(map, minblock, maxblock, &mut unlight, &mut relight,
        modified_blocks);
}

/// Resets the lighting of the given voxel manipulator to complete darkness
/// and full sunlight. Operates in one map sector column.
///
/// `light[z][x]` is true if there is sunlight above the voxel manipulator at
/// the given x-z coordinates; afterwards it contains outgoing light at the
/// bottom of the voxel manipulator.
fn fill_with_sunlight_vm(vm: &mut MmVManip, gd: &Gd, offset: V2s16, light: &mut SunlightGrid) {
    // Distance in array between two nodes on top of each other.
    let ystride = vm.vm.m_area.get_extent().x;
    // For each column of nodes:
    for z in 0..MB {
        for x in 0..MB {
            // Position of the column on the map.
            let real_x = offset.x + x;
            let real_z = offset.y + z;
            // Array indices in the voxel manipulator
            let maxindex = vm.vm.m_area.index(real_x, vm.vm.m_area.max_edge.y, real_z);
            let minindex = vm.vm.m_area.index(real_x, vm.vm.m_area.min_edge.y, real_z);
            // True if the current node has sunlight.
            let mut lig = light[z as usize][x as usize];
            // For each node, downwards:
            let mut i = maxindex;
            while i >= minindex {
                if vm.vm.m_flags[i as usize] & VOXELFLAG_NO_DATA != 0 {
                    i -= ystride;
                    continue;
                }
                // Ignore IGNORE nodes, these are not generated yet.
                if vm.vm.m_data[i as usize].get_content() == CONTENT_IGNORE {
                    i -= ystride;
                    continue;
                }
                let f = lf(gd, vm.vm.m_data[i as usize]);
                if lig && !f.sunlight_propagates {
                    // Sunlight is stopped.
                    lig = false;
                }
                // Reset light
                vm.vm.m_data[i as usize].set_light(LightBank::Day, if lig { 15 } else { 0 }, f);
                vm.vm.m_data[i as usize].set_light(LightBank::Night, 0, f);
                i -= ystride;
            }
            // Output outgoing light.
            light[z as usize][x as usize] = lig;
        }
    }
}

/// Resets the lighting of the given map block to complete darkness and full
/// sunlight.
fn fill_with_sunlight(block: &mut MapBlock, gd: &Gd, light: &mut SunlightGrid) {
    // For each column of nodes:
    for z in 0..MB {
        for x in 0..MB {
            // True if the current node has sunlight.
            let mut lig = light[z as usize][x as usize];
            // For each node, downwards:
            for y in (0..MB).rev() {
                let n = block.get_node_no_check_xyz(x, y, z);
                // Ignore IGNORE nodes, these are not generated yet.
                if n.get_content() == CONTENT_IGNORE {
                    continue;
                }
                let f = lf(gd, n);
                if lig && !f.sunlight_propagates {
                    // Sunlight is stopped.
                    lig = false;
                }
                // Reset light
                let mut n = n;
                n.set_light(LightBank::Day, if lig { 15 } else { 0 }, f);
                n.set_light(LightBank::Night, 0, f);
                block.set_node_no_check_xyz(x, y, z, n);
            }
            // Output outgoing light.
            light[z as usize][x as usize] = lig;
        }
    }
}

/// `repair_block_light` — corrects the light in a map block. For server use
/// only. (The block pointer of upstream's signature becomes a block
/// position; absent blocks are ignored.)
pub fn repair_block_light(
    map: &mut Map,
    blockpos: V3s16,
    modified_blocks: &mut ModifiedBlocks,
) {
    if !block_exists(map, blockpos) {
        return;
    }
    let gd = Rc::clone(map.gamedef());
    // First queue is for day light, second is for night light.
    let mut unlight = [LightQueue::new(), LightQueue::new()];
    let mut relight = [LightQueue::new(), LightQueue::new()];
    // Will hold sunlight data.
    let mut lights: SunlightGrid = [[false; 16]; 16];
    let mut data = SunlightPropagationData::default();

    // --- STEP 1: reset everything to sunlight
    modified_blocks.insert(blockpos);
    // Extract sunlight above.
    is_sunlight_above_block(map, blockpos, &gd, &mut lights);
    // Reset the block.
    {
        let Some(block) = map.get_block_no_create_no_ex(blockpos) else {
            return;
        };
        fill_with_sunlight(block, &gd, &mut lights);
    }
    // Copy sunlight data
    data.target_block = V3s16::new(blockpos.x, blockpos.y - 1, blockpos.z);
    for z in 0..MB {
        for x in 0..MB {
            data.data.push(SunlightPropagationUnit {
                relative_pos: V2s16::new(x, z),
                is_sunlit: lights[z as usize][x as usize],
            });
        }
    }
    // Propagate sunlight and shadow below the block.
    while !data.data.is_empty() {
        if propagate_block_sunlight(map, &gd, &mut data, &mut unlight[0], &mut relight[0]) {
            modified_blocks.insert(data.target_block);
        }
        // Step downwards.
        data.target_block.y -= 1;
    }

    // --- STEP 2: Get nodes from borders to unlight
    // For each border of the block:
    for a in block_pads() {
        // For each node of the border (upstream order: X, Z, Y):
        for rx in a.min_edge.x..=a.max_edge.x {
            for rz in a.min_edge.z..=a.max_edge.z {
                for ry in a.min_edge.y..=a.max_edge.y {
                    let relpos = V3s16::new(rx, ry, rz);
                    // Get node
                    let node = node_at(map, blockpos, relpos);
                    let f = lf(&gd, node);
                    // For each light bank
                    for (b, bank) in BANKS.iter().enumerate() {
                        let light = if f.has_light {
                            node.get_light(*bank, f)
                        } else {
                            f.light_source
                        };
                        // If the new node is dimmer than sunlight, unlight.
                        // (if it has maximal light, it is pointless to remove
                        // surrounding light, as it can only become brighter)
                        if LIGHT_SUN > light {
                            unlight[b].push(LIGHT_SUN, relpos, blockpos, 6);
                        }
                    }
                }
            }
        }
    }

    // --- STEP 3: Remove and spread light
    finish_bulk_light_update(map, blockpos, blockpos, &mut unlight, &mut relight,
        modified_blocks);
}

/*
    VoxelLineIterator
*/

/// This struct iterates through voxels that intersect with a line. The
/// collision detection does not see nodeboxes, every voxel is a cube and is
/// returned. This iterator steps to all nodes exactly once.
pub struct VoxelLineIterator {
    /// Starting position of the line in world coordinates.
    pub m_start_position: V3f,
    /// Direction and length of the line in world coordinates.
    pub m_line_vector: V3f,
    /// Each component stores the next smallest positive number, by which
    /// multiplying the line's vector gives a vector that ends on the
    /// intersection of two nodes.
    pub m_next_intersection_multi: V3f,
    /// Each component stores the smallest positive number, by which
    /// `m_next_intersection_multi`'s components can be increased.
    pub m_intersection_multi_inc: V3f,
    /// Direction of the line. Each component can be -1 or 1 (if a component
    /// of the line's vector is 0, then there will be 1).
    pub m_step_directions: V3s16,
    /// Position of the current node.
    pub m_current_node_pos: V3s16,
    /// Index of the current node
    pub m_current_index: i16,
    /// Position of the start node.
    pub m_start_node_pos: V3s16,
    /// Index of the last node
    pub m_last_index: i16,
}

impl VoxelLineIterator {
    /// Creates a voxel line iterator with the given line.
    /// `start_position` is in voxel coordinates; `start_position +
    /// line_vector` is the end of the line.
    pub fn new(start_position: V3f, line_vector: V3f) -> Self {
        let mut it = VoxelLineIterator {
            m_start_position: start_position,
            m_line_vector: line_vector,
            m_next_intersection_multi: V3f::new(10000.0, 10000.0, 10000.0),
            m_intersection_multi_inc: V3f::new(10000.0, 10000.0, 10000.0),
            m_step_directions: V3s16::new(1, 1, 1),
            m_current_node_pos: V3s16::new(0, 0, 0),
            m_current_index: 0,
            m_start_node_pos: V3s16::new(0, 0, 0),
            m_last_index: 0,
        };
        it.m_current_node_pos = float_to_int(start_position, 1.0);
        it.m_start_node_pos = it.m_current_node_pos;
        it.m_last_index = it.get_index(float_to_int(start_position + line_vector, 1.0));

        let cn = it.m_current_node_pos;
        if line_vector.x > 0.0 {
            it.m_next_intersection_multi.x = (cn.x as f32 + 0.5 - start_position.x) / line_vector.x;
            it.m_intersection_multi_inc.x = 1.0 / line_vector.x;
        } else if line_vector.x < 0.0 {
            it.m_next_intersection_multi.x = (cn.x as f32 - 0.5 - start_position.x) / line_vector.x;
            it.m_intersection_multi_inc.x = -1.0 / line_vector.x;
            it.m_step_directions.x = -1;
        }
        if line_vector.y > 0.0 {
            it.m_next_intersection_multi.y = (cn.y as f32 + 0.5 - start_position.y) / line_vector.y;
            it.m_intersection_multi_inc.y = 1.0 / line_vector.y;
        } else if line_vector.y < 0.0 {
            it.m_next_intersection_multi.y = (cn.y as f32 - 0.5 - start_position.y) / line_vector.y;
            it.m_intersection_multi_inc.y = -1.0 / line_vector.y;
            it.m_step_directions.y = -1;
        }
        if line_vector.z > 0.0 {
            it.m_next_intersection_multi.z = (cn.z as f32 + 0.5 - start_position.z) / line_vector.z;
            it.m_intersection_multi_inc.z = 1.0 / line_vector.z;
        } else if line_vector.z < 0.0 {
            it.m_next_intersection_multi.z = (cn.z as f32 - 0.5 - start_position.z) / line_vector.z;
            it.m_intersection_multi_inc.z = -1.0 / line_vector.z;
            it.m_step_directions.z = -1;
        }
        it
    }

    /// Steps to the next voxel. Note that it works even if `has_next()` is
    /// false, continuing the line as a ray.
    pub fn next(&mut self) {
        self.m_current_index += 1;
        if (self.m_next_intersection_multi.x < self.m_next_intersection_multi.y)
            && (self.m_next_intersection_multi.x < self.m_next_intersection_multi.z)
        {
            self.m_next_intersection_multi.x += self.m_intersection_multi_inc.x;
            self.m_current_node_pos.x += self.m_step_directions.x;
        } else if self.m_next_intersection_multi.y < self.m_next_intersection_multi.z {
            self.m_next_intersection_multi.y += self.m_intersection_multi_inc.y;
            self.m_current_node_pos.y += self.m_step_directions.y;
        } else {
            self.m_next_intersection_multi.z += self.m_intersection_multi_inc.z;
            self.m_current_node_pos.z += self.m_step_directions.z;
        }
    }

    /// Returns true if the next voxel intersects the given line.
    pub fn has_next(&self) -> bool {
        self.m_current_index < self.m_last_index
    }

    /// Returns how many times `next()` must be called until
    /// voxel == `m_current_node_pos`.
    pub fn get_index(&self, voxel: V3s16) -> i16 {
        (voxel.x - self.m_start_node_pos.x).abs()
            + (voxel.y - self.m_start_node_pos.y).abs()
            + (voxel.z - self.m_start_node_pos.z).abs()
    }
}

/// `floatToInt` (upstream `util/numeric.h`); same convention as
/// `serverenvironment::float_to_int`.
/// `floatToInt` (upstream `util/numeric.h:378`): `(p + (p > 0 ? +d/2 : -d/2))/d`
/// truncated toward zero — NOT plain floor (differs for negative inputs).
fn float_to_int(p: V3f, d: f32) -> V3s16 {
    let conv = |v: f32| -> i16 {
        ((v + if v > 0.0 { d / 2.0 } else { -d / 2.0 }) / d) as i16
    };
    V3s16::new(conv(p.x), conv(p.y), conv(p.z))
}
