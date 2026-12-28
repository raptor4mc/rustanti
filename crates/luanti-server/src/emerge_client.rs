// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2026 luanti-rs contributors
//
//! Port of the server-side block streaming path:
//! `RemoteClient` block-send bookkeeping (`src/server/clientiface.{h,cpp}`:
//! `m_blocks_sent` / `m_blocks_sending` / `m_blocks_occ` / `GetNextBlocks`
//! / `SentBlock` / `GotBlock` / `SetBlockNotSent`) and
//! `Server::SendBlocks` / `Server::SendBlockNoLock` / `Server::SendBlock`
//! (`src/server.cpp`).
//!
//! Emerge requests for absent blocks go through the `luanti-map`
//! [`EmergeManager`] queue (`src/emerge.cpp` port); the server drives the
//! single-threaded emerge pipeline (`EmergeThread::run` == one
//! `process_one` per step) with the map database as the load hook.
//!
//! Documented deviations from upstream (see also the crate README):
//! - camera FOV culling (`isBlockInSight`) is not applied: the ported
//!   `PlayerSao` carries no fov/eye-offset properties, so every block in
//!   the (distance-limited) cube shell is treated as in sight — the same
//!   behaviour as upstream with the default 72° FOV for center-facing
//!   shells, but without directional narrowing.
//! - server-side occlusion culling (`m_occ_cull` /
//!   `Map::isBlockOccluded`) is not ported yet; `blocks_occ` is kept so
//!   the cache plumbing exists.

use std::collections::HashSet;

use luanti_map::emerge::{EmergeAction, EmergeHooks, EmergeManager};
use luanti_map::irr_math::{V3f, V3s16};
use luanti_map::map::Map;

/// `MAP_BLOCKSIZE`
pub const MAP_BLOCKSIZE: i32 = 16;
/// `BS` (units per node)
pub const BS: f32 = 10.0;
/// `BLOCK_ALWAYS_SEND_MAX_D`: below this distance the full per-client send
/// maximum is allowed regardless of the "building" limiter.
const BLOCK_ALWAYS_SEND_MAX_D: i16 = 2;
/// `LIMITED_BLOCK_SENDS_FACTOR` (clientiface.cpp)
const LIMITED_BLOCK_SENDS_FACTOR: u16 = 4;

/// `PrioritySortedBlockTransfer` (clientiface.h): one queued block send.
/// Lowest priority number first (lowest == most important).
#[derive(Debug, Clone, PartialEq)]
pub struct PrioritySortedBlockTransfer {
    pub priority: f32,
    pub pos: V3s16,
    pub peer_id: u16,
}

impl Eq for PrioritySortedBlockTransfer {}

impl PartialOrd for PrioritySortedBlockTransfer {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for PrioritySortedBlockTransfer {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        // upstream sorts by priority then (vector comparison) position
        self.priority
            .partial_cmp(&other.priority)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(self.pos.x.cmp(&other.pos.x))
            .then(self.pos.y.cmp(&other.pos.y))
            .then(self.pos.z.cmp(&other.pos.z))
    }
}

/// The per-client block-send bookkeeping (the `m_blocks_*` members of
/// upstream `RemoteClient`), kept as one struct next to the state machine
/// client.
#[derive(Debug, Clone)]
pub struct BlockSendState {
    /// `m_blocks_sent`: blocks already on the client (dedupe set).
    pub blocks_sent: HashSet<V3s16>,
    /// `m_blocks_sending`: blocks currently on the wire.
    pub blocks_sending: HashSet<V3s16>,
    /// `m_blocks_occ`: occlusion cache (currently unused; see module docs).
    pub blocks_occ: HashSet<V3s16>,
    /// `m_nearest_unsent_d`
    pub nearest_unsent_d: i16,
    /// `m_last_center`
    pub last_center: V3s16,
    /// `m_last_camera_dir` (always (0,0,1) in this port)
    pub last_camera_dir: V3f,
    /// `m_nothing_to_send_pause_timer`
    pub nothing_to_send_pause_timer: f32,
    /// `m_map_send_completion_timer`
    pub map_send_completion_timer: f32,
    /// `m_excess_gotblocks`
    pub excess_gotblocks: u32,
    /// `m_max_simul_sends` (`max_simultaneous_block_sends_per_client`)
    pub max_simul_sends: u16,
    /// `m_max_send_distance` (`max_block_send_distance`)
    pub max_send_distance: i16,
    /// `m_block_optimize_distance` (`block_send_optimize_distance`)
    pub block_optimize_distance: i16,
    /// `m_block_cull_optimize_distance` (`block_cull_optimize_distance`)
    pub block_cull_optimize_distance: i16,
    /// `m_max_gen_distance` (`max_block_generate_distance`)
    pub max_gen_distance: i16,
    /// `m_occ_cull` (`server_side_occlusion_culling`)
    pub occ_cull: bool,
    /// `m_min_time_from_building`
    /// (`full_block_send_enable_min_time_from_building`)
    pub min_time_from_building: f32,
}

impl BlockSendState {
    /// Defaults follow `defaultsettings.cpp` (`max_users` < 30 branch).
    pub fn new() -> Self {
        BlockSendState {
            blocks_sent: HashSet::new(),
            blocks_sending: HashSet::new(),
            blocks_occ: HashSet::new(),
            nearest_unsent_d: 0,
            last_center: V3s16::new(32767, 32767, 32767),
            last_camera_dir: V3f::new(0.0, 0.0, 1.0),
            nothing_to_send_pause_timer: -1.0,
            map_send_completion_timer: 0.0,
            excess_gotblocks: 0,
            max_simul_sends: 50,
            max_send_distance: 13,
            block_optimize_distance: 4,
            block_cull_optimize_distance: 25,
            max_gen_distance: 10,
            occ_cull: true,
            min_time_from_building: 2.0,
        }
    }

    /// `RemoteClient::isBlockSent`
    pub fn is_block_sent(&self, p: V3s16) -> bool {
        self.blocks_sent.contains(&p)
    }

    /// `RemoteClient::isBlockOnWire`
    pub fn is_block_on_wire(&self, p: V3s16) -> bool {
        self.blocks_sending.contains(&p)
    }

    /// `RemoteClient::getSendingCount`
    pub fn get_sending_count(&self) -> u32 {
        self.blocks_sending.len() as u32
    }

    /// `RemoteClient::SentBlock`
    pub fn sent_block(&mut self, p: V3s16) {
        self.blocks_sending.insert(p);
    }

    /// `RemoteClient::GotBlock`
    pub fn got_block(&mut self, p: V3s16) {
        if self.blocks_sending.remove(&p) {
            // only add to sent blocks if it actually was sending
            // (it might have been modified since)
            self.blocks_sent.insert(p);
        } else {
            self.excess_gotblocks += 1;
        }
    }

    /// `RemoteClient::SetBlockNotSent`
    pub fn set_block_not_sent(&mut self, mut p: V3s16) {
        self.nothing_to_send_pause_timer = 0.0;
        let was = self.blocks_sending.remove(&p) as u8 + self.blocks_sent.remove(&p) as u8;
        if was > 0 {
            // Cube-shell distance from the last center (not euclidean; see
            // upstream comment about getNextBlocks scan order).
            p = V3s16::new(
                p.x - self.last_center.x,
                p.y - self.last_center.y,
                p.z - self.last_center.z,
            );
            let this_d = p.x.abs().max(p.y.abs()).max(p.z.abs());
            self.nearest_unsent_d = self.nearest_unsent_d.min(this_d);
        }
    }
}

impl Default for BlockSendState {
    fn default() -> Self {
        Self::new()
    }
}

/// Per-player scan inputs for [`get_next_blocks`].
pub struct GetNextBlocksCtx {
    /// Player position in node coordinates (upstream: SAO base position).
    pub player_pos: V3f,
    /// Player speed (units/s); predicted one block ahead like upstream.
    pub player_speed: V3f,
    /// `sao->getWantedRange() + 1` (the port has no per-player range; the
    /// caller supplies the server default).
    pub wanted_range: i16,
    /// `m_time_from_building` (seconds since the client last built)
    pub time_from_building: f32,
}

/// FacePositionCache::getFacePositions(d) — the border coordinates of the
/// `d`-radius cube shell around the center. Upstream caches per-d lists;
/// the shell enumeration here is O((2d+1)^3) worst case but only the shell
/// is produced, matching upstream ordering (z, then y, then x asc).
pub fn face_positions(d: i16) -> Vec<V3s16> {
    let mut out = Vec::new();
    if d == 0 {
        out.push(V3s16::new(0, 0, 0));
        return out;
    }
    let d32 = d as i32;
    for z in -d32..=d32 {
        for y in -d32..=d32 {
            for x in -d32..=d32 {
                // only the shell: max axis distance == d
                let m = x.abs().max(y.abs()).max(z.abs());
                if m == d32 {
                    out.push(V3s16::new(x as i16, y as i16, z as i16));
                }
            }
        }
    }
    out
}

/// `blockpos_over_max_limit` (irrlichttypes/… mapgen limit check).
fn blockpos_over_max_limit(p: V3s16) -> bool {
    const MAX_MAP_GENERATION_LIMIT: i16 = 30927;
    let over = |v: i16| v.abs() > MAX_MAP_GENERATION_LIMIT;
    over(p.x) || over(p.y) || over(p.z)
}

/// `RemoteClient::GetNextBlocks` over the ported bookkeeping struct.
///
/// Returns `Ok(())` normally; `Err(())` mirrors upstream's
/// `goto queue_full_break` (the scan was cut short because the per-client
/// send budget was exhausted).
#[allow(clippy::result_unit_err, clippy::too_many_arguments)] // mirrors upstream signature
pub fn get_next_blocks(
#[allow(unused_assignments)] // upstream GetNextBlocks keeps the reassignments
    client: &mut BlockSendState,
    peer_id: u16,
    player_name: &str,
    dtime: f32,
    emerge: &mut EmergeManager,
    map: &mut Map,
    ctx: &GetNextBlocksCtx,
    dest: &mut Vec<PrioritySortedBlockTransfer>,
) -> Result<(), ()> {
    // Increment timers
    client.nothing_to_send_pause_timer -= dtime;
    client.map_send_completion_timer += dtime;

    // upstream: full-map-send watchdog restarts the scan periodically
    if client.map_send_completion_timer > 29.0 * 0.8 {
        client.map_send_completion_timer = 0.0;
        client.nearest_unsent_d = 0;
    }

    if client.nothing_to_send_pause_timer >= 0.0 {
        return Ok(());
    }

    // Won't send anything if already sending
    if client.blocks_sending.len() >= client.max_simul_sends as usize {
        return Ok(());
    }

    // Predict to next block (player speed direction * one block).
    let speed_len = (ctx.player_speed.x * ctx.player_speed.x
        + ctx.player_speed.y * ctx.player_speed.y
        + ctx.player_speed.z * ctx.player_speed.z)
        .sqrt();
    let mut playerpos_predicted = ctx.player_pos;
    if speed_len > 1.0 * BS {
        let dir = V3f::new(
            ctx.player_speed.x / speed_len,
            ctx.player_speed.y / speed_len,
            ctx.player_speed.z / speed_len,
        );
        playerpos_predicted = V3f::new(
            ctx.player_pos.x + dir.x * (MAP_BLOCKSIZE as f32 * BS),
            ctx.player_pos.y + dir.y * (MAP_BLOCKSIZE as f32 * BS),
            ctx.player_pos.z + dir.z * (MAP_BLOCKSIZE as f32 * BS),
        );
    }
    let center_nodepos = V3s16::new(
        (playerpos_predicted.x / BS).floor() as i16,
        (playerpos_predicted.y / BS).floor() as i16,
        (playerpos_predicted.z / BS).floor() as i16,
    );
    let center = V3s16::new(
        (center_nodepos.x as f32 / MAP_BLOCKSIZE as f32).floor() as i16,
        (center_nodepos.y as f32 / MAP_BLOCKSIZE as f32).floor() as i16,
        (center_nodepos.z as f32 / MAP_BLOCKSIZE as f32).floor() as i16,
    );

    // Decrease send rate if player is building stuff.
    let mut max_simul_sends_usually = client.max_simul_sends;
    if ctx.time_from_building < client.min_time_from_building {
        max_simul_sends_usually = (max_simul_sends_usually / LIMITED_BLOCK_SENDS_FACTOR).max(1);
    }

    let mut num_blocks_selected = client.blocks_sending.len() as u32;

    let mut new_nearest_unsent_d = -1;

    // Camera direction is fixed to (0,0,1) in this port (see module docs),
    // so the angle-change reset of m_nearest_unsent_d never triggers and
    // m_last_center only resets on movement.
    if client.last_center != center {
        client.nearest_unsent_d = 0;
        client.last_center = center;
        client.map_send_completion_timer = 0.0;
    }

    let d_start = client.nearest_unsent_d;

    let full_d_max = client.max_send_distance.min(ctx.wanted_range);
    let d_opt = client.block_optimize_distance.min(ctx.wanted_range);
    let d_cull_opt = client.block_cull_optimize_distance.min(ctx.wanted_range);
    let d_max_gen = client.max_gen_distance.min(ctx.wanted_range);

    let mut d_max = full_d_max;
    // Don't loop very much at a time
    let max_d_increment_at_time = if d_start < d_cull_opt * 2 { 2 } else { 1 };
    if d_max > d_start + max_d_increment_at_time {
        d_max = d_start + max_d_increment_at_time;
    }

    let mut nearest_emerged_d: i32 = -1;
    let mut nearest_sent_d: i32 = -1;
    let mut queue_full = false;

    'outer: for d in d_start..=d_max {
        for off in face_positions(d) {
            let p = V3s16::new(center.x + off.x, center.y + off.y, center.z + off.z);

            let max_simul_dynamic = if d <= BLOCK_ALWAYS_SEND_MAX_D {
                client.max_simul_sends
            } else {
                max_simul_sends_usually
            };

            if blockpos_over_max_limit(p) {
                continue;
            }

            // If this is true, inexistent block will be made from scratch
            let generate = d <= d_max_gen;

            // Don't select too many blocks for sending
            if num_blocks_selected >= max_simul_dynamic as u32 {
                queue_full = true;
                break 'outer;
            }

            // Don't send blocks that are currently being transferred
            if client.blocks_sending.contains(&p) {
                continue;
            }

            // Don't send already sent blocks
            if client.blocks_sent.contains(&p) {
                continue;
            }

            let want_emerge = match map.get_block_no_create_no_ex(p) {
                None => {
                    // block does not exist: must be emerged/loaded
                    true
                }
                Some(b) => {
                    if !b.is_generated() && !generate {
                        // not generated and generation not wanted: skip
                        continue;
                    }
                    // If block is not close, don't send it if it consists of
                    // air only.
                    if d >= d_opt && b.is_air() {
                        continue;
                    }
                    !b.is_generated()
                }
            };

            // (upstream: occlusion cache + Map::isBlockOccluded — not ported,
            // see module docs)

            // Add inexistent block to emerge queue.
            if want_emerge {
                if nearest_emerged_d == -1 {
                    nearest_emerged_d = d as i32;
                }
                if emerge.enqueue_block_emerge(peer_id, p, generate) {
                    continue;
                } else {
                    queue_full = true;
                    break 'outer;
                }
            }

            if nearest_sent_d == -1 {
                nearest_sent_d = d as i32;
            }

            // Add block to send queue. Upstream priority is the euclidean
            // node distance from the camera; the port uses the cube-shell
            // distance in blocks (same ordering for the sorted queue at
            // equal shell granularity).
            let dist = d as f32 * BS;
            dest.push(PrioritySortedBlockTransfer {
                priority: dist,
                pos: p,
                peer_id,
            });

            num_blocks_selected += 1;
        }
    }

    let d_end = d_max + 1;
    let _ = d_end;

    // If nothing was found for sending and nothing was queued for
    // emerging, continue next time browsing from here
    if nearest_emerged_d != -1 {
        new_nearest_unsent_d = nearest_emerged_d;
    } else if d_max > full_d_max {
        new_nearest_unsent_d = 0;
        client.nothing_to_send_pause_timer = 2.0;
        client.map_send_completion_timer = 0.0;
        let _ = player_name;
    } else if nearest_sent_d != -1 {
        new_nearest_unsent_d = nearest_sent_d;
    } else {
        new_nearest_unsent_d = d_max as i32 + 1;
    }

    if new_nearest_unsent_d != -1 && client.nearest_unsent_d != new_nearest_unsent_d as i16 {
        client.nearest_unsent_d = new_nearest_unsent_d as i16;
        // if the distance has changed, clear the occlusion cache
        client.blocks_occ.clear();
    }

    if queue_full {
        return Err(());
    }
    Ok(())
}

/// `EmergeThread` load hook bound to a map database: load the serialized
/// block from disk and place it on the map (upstream `EmergeThread::run`
/// calls `map->loadBlock`).
pub fn load_block_from_db<F>(map: &mut Map, pos: V3s16, mut load: F) -> bool
where
    F: FnMut(V3s16, &mut Vec<u8>),
{
    let mut data = Vec::new();
    load(pos, &mut data);
    if data.is_empty() {
        return false;
    }
    // Map::loadBlock: create the block on the map and de-serialize the
    // disk format into it (disk = true, highest supported disk version).
    if map.get_block_no_create_no_ex(pos).is_some() {
        return true;
    }
    let Some(block) = map.emerge_block(pos, true) else {
        return false;
    };
    block
        .de_serialize(&data, luanti_map::serialization::SER_FMT_VER_HIGHEST_READ as u8, true)
        .is_ok()
}

/// Drive one emerge-queue item (upstream `EmergeThread::run` body). Called
/// once per server step while the queue is non-empty.
pub fn process_emerge_one(
    emerge: &mut EmergeManager,
    map: &mut Map,
    load_block: &mut dyn FnMut(V3s16, &mut Vec<u8>),
) -> Option<(V3s16, EmergeAction)> {
    let mut hooks = EmergeHooks {
        load_block: Some(&mut |map, pos| load_block_from_db(map, pos, |p, buf| load_block(p, buf))),
        generate: None, // on-demand mapgen is not ported (see README)
    };
    emerge.process_one(map, &mut hooks)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn test_face_positions_shell() {
        assert_eq!(face_positions(0).len(), 1);
        assert_eq!(face_positions(1).len(), 26);
        // every position of d=2 shell has max-axis distance 2
        for p in face_positions(2) {
            let m = p.x.abs().max(p.y.abs()).max(p.z.abs());
            assert_eq!(m, 2);
        }
    }

    #[test]
    fn test_sent_got_block_dedupe() {
        let mut st = BlockSendState::new();
        let p = V3s16::new(1, 2, 3);
        st.sent_block(p);
        assert!(st.is_block_on_wire(p));
        assert!(!st.is_block_sent(p));
        assert_eq!(st.get_sending_count(), 1);
        st.got_block(p);
        assert!(st.is_block_sent(p));
        assert!(!st.is_block_on_wire(p));
        assert_eq!(st.get_sending_count(), 0);
        // excess gotblocks for unknown blocks
        st.got_block(V3s16::new(9, 9, 9));
        assert_eq!(st.excess_gotblocks, 1);
        assert!(!st.is_block_sent(V3s16::new(9, 9, 9)));
    }

    #[test]
    fn test_priority_order() {
        let mut v = [
            PrioritySortedBlockTransfer { priority: 30.0, pos: V3s16::new(0, 0, 0), peer_id: 1 },
            PrioritySortedBlockTransfer { priority: 10.0, pos: V3s16::new(1, 0, 0), peer_id: 1 },
            PrioritySortedBlockTransfer { priority: 20.0, pos: V3s16::new(2, 0, 0), peer_id: 2 },
        ];
        v.sort();
        assert_eq!(v[0].peer_id, 1);
        assert!(v[0].priority < v[1].priority && v[1].priority < v[2].priority);
    }
}
