//! Emerge manager depth (upstream: `src/emerge.{h,cpp}`).
//!
//! This is a single-threaded, deterministic facade over the upstream emerge
//! queue: upstream runs `EmergeThread`s with per-thread `UniqueQueue`s;
//! `getOptimalThread()` with one thread (or idle threads) gives a plain FIFO
//! over `m_block_queue`, which is what this port implements. The queue
//! semantics (`pushBlockEmergeData` deduplication, per-peer queue limits,
//! `popBlockEmergeData`, completion callbacks, `cancelPendingItems`) are
//! ported bit-exactly.
//!
//! Block lifecycle naming: old task notes used the newer Luanti (>= 5.10)
//! `BlockState` names `Idle` / `InUse` / `Ready`. In this tree (5.x) the
//! same lifecycle is expressed through `EmergeAction` +
//! `EmergeThread::getBlockOrStartGen` / `finishGen`:
//!
//! | newer name | this tree (5.x)                                   |
//! |------------|---------------------------------------------------|
//! | `Idle`     | block not loaded (`getBlockNoCreateNoEx` → None); emerge cancelled (`EMERGE_CANCELLED`) |
//! | `InUse`    | item popped off the queue, `getBlockOrStartGen` running (from-memory check → disk load → `initBlockMake`) |
//! | `Ready`    | block loaded/generated and `isGenerated()` (`EMERGE_FROM_MEMORY` / `EMERGE_FROM_DISK` / `EMERGE_GENERATED`) |
//!
//! Generation itself is injectable (upstream: `Mapgen::makeChunk` +
//! `finishBlockMake`); the host provides a [`EmergeGenerator`] hook. Without
//! one, a "generate" request over an absent block yields
//! [`EmergeAction::Cancelled`], exactly like upstream failing
//! `initBlockMake`.

// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2010-2013 kwolekr, Ryan Kwolek <kwolekr@minetest.net>

use std::collections::{HashMap, VecDeque};

use crate::irr_math::V3s16;
use crate::map::Map;
use crate::mapblock::MapBlock;

/// `BLOCK_EMERGE_ALLOW_GEN`
pub const BLOCK_EMERGE_ALLOW_GEN: u16 = 1 << 0;
/// `BLOCK_EMERGE_FORCE_QUEUE`
pub const BLOCK_EMERGE_FORCE_QUEUE: u16 = 1 << 1;

/// `PEER_ID_INEXISTENT` (upstream `src/constants.h`)
pub const PEER_ID_INEXISTENT: u16 = 0;

/// `BlockState` — the newer-Luanti lifecycle names, tracked explicitly so
/// tests can observe the flow (see module docs for the 5.x mapping).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockState {
    /// block is not loaded (or its emerge was cancelled)
    Idle,
    /// an emerge item for this block is currently being processed
    InUse,
    /// block is loaded and generated
    Ready,
}

/// `EmergeAction` — result from processing an item on the emerge queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmergeAction {
    Cancelled,
    Errored,
    FromMemory,
    FromDisk,
    Generated,
}

/// `emergeActionStrs`
pub fn emerge_action_str(action: EmergeAction) -> &'static str {
    match action {
        EmergeAction::Cancelled => "cancelled",
        EmergeAction::Errored => "errored",
        EmergeAction::FromMemory => "from_memory",
        EmergeAction::FromDisk => "from_disk",
        EmergeAction::Generated => "generated",
    }
}

/// `EmergeCompletionCallback` — takes `(blockpos, action)`.
pub type EmergeCompletionCallback = Box<dyn FnOnce(V3s16, EmergeAction)>;

/// `EmergeCallbackList`
pub type EmergeCallbackList = Vec<EmergeCompletionCallback>;

/// `BlockEmergeData` — structure containing inputs/outputs for chunk
/// generation requests.
#[derive(Default)]
pub struct BlockEmergeData {
    pub peer_requested: u16,
    pub flags: u16,
    pub callbacks: EmergeCallbackList,
}

/// Upstream `BlockMakeData` + `Mapgen::makeChunk`/`finishBlockMake` and the
/// disk loader (`MapDatabaseAccessor::loadBlock`), injected by the host.
pub struct EmergeHooks<'a> {
    /// Load a block from the database into the map. Returns true if a
    /// generated block resulted. (upstream: `m_db.loadBlock` + `loadBlock`)
    pub load_block: Option<&'a mut dyn FnMut(&mut Map, V3s16) -> bool>,
    /// Generate a chunk. (upstream: `Mapgen::makeChunk` + `finishGen`)
    /// Must mark the target block generated.
    pub generate:
        Option<&'a mut dyn FnMut(&mut Map, V3s16) -> bool>,
}

impl Default for EmergeHooks<'_> {
    fn default() -> Self {
        EmergeHooks {
            load_block: None,
            generate: None,
        }
    }
}

/// `EmergeManager`
pub struct EmergeManager {
    // The queue (upstream: EmergeThread::m_block_queue; one deterministic
    // FIFO in this port).
    m_block_queue: VecDeque<V3s16>,
    m_blocks_enqueued: HashMap<V3s16, BlockEmergeData>,
    m_peer_queue_count: HashMap<u16, u32>,

    m_qlimit_total: u32,
    m_qlimit_diskonly: u32,
    m_qlimit_generate: u32,

    /// Block lifecycle states (newer-Luanti `BlockState` observability).
    m_block_states: HashMap<V3s16, BlockState>,
}

impl Default for EmergeManager {
    fn default() -> Self {
        Self::new(32, 32, 32)
    }
}

impl EmergeManager {
    /// `EmergeManager::EmergeManager` — queue limits are injected (upstream
    /// reads `emergequeue_limit_total` / `_diskonly` / `_generate`).
    pub fn new(qlimit_total: u32, qlimit_diskonly: u32, qlimit_generate: u32) -> Self {
        EmergeManager {
            m_block_queue: VecDeque::new(),
            m_blocks_enqueued: HashMap::new(),
            m_peer_queue_count: HashMap::new(),
            m_qlimit_total: qlimit_total,
            m_qlimit_diskonly: qlimit_diskonly,
            m_qlimit_generate: qlimit_generate,
            m_block_states: HashMap::new(),
        }
    }

    /// `EmergeManager::enqueueBlockEmerge`
    pub fn enqueue_block_emerge(
        &mut self,
        peer_id: u16,
        blockpos: V3s16,
        allow_generate: bool,
    ) -> bool {
        self.enqueue_block_emerge_ex(
            peer_id,
            blockpos,
            if allow_generate {
                BLOCK_EMERGE_ALLOW_GEN
            } else {
                0
            },
            &mut Vec::new(),
            false,
        )
    }

    /// `EmergeManager::enqueueBlockEmergeEx` — with callback list and queue
    /// limit override. `flags` combines `BLOCK_EMERGE_*`.
    pub fn enqueue_block_emerge_ex(
        &mut self,
        peer_id: u16,
        blockpos: V3s16,
        flags: u16,
        callbacks: &mut EmergeCallbackList,
        ignore_queue_limits: bool,
    ) -> bool {
        let mut flags = flags;
        if ignore_queue_limits {
            flags |= BLOCK_EMERGE_FORCE_QUEUE;
        }

        let mut entry_already_exists = false;
        if !self.push_block_emerge_data(
            blockpos,
            peer_id,
            flags,
            callbacks,
            &mut entry_already_exists,
        ) {
            return false;
        }
        if entry_already_exists {
            return true;
        }
        // getOptimalThread()->pushBlock(pos)
        self.m_block_queue.push_back(blockpos);
        true
    }

    /// `EmergeManager::getQueueSize`
    pub fn get_queue_size(&self) -> usize {
        self.m_blocks_enqueued.len()
    }

    /// `EmergeManager::isBlockInQueue`
    pub fn is_block_in_queue(&self, pos: V3s16) -> bool {
        self.m_blocks_enqueued.contains_key(&pos)
    }

    /// `EmergeManager::pushBlockEmergeData`
    #[allow(clippy::too_many_arguments)]
    fn push_block_emerge_data(
        &mut self,
        pos: V3s16,
        peer_requested: u16,
        flags: u16,
        callbacks: &mut EmergeCallbackList,
        entry_already_exists: &mut bool,
    ) -> bool {
        let count_guard = self.m_peer_queue_count.entry(peer_requested).or_insert(0);

        if (flags & BLOCK_EMERGE_FORCE_QUEUE) == 0 {
            if self.m_blocks_enqueued.len() as u32 >= self.m_qlimit_total {
                return false;
            }

            if peer_requested != PEER_ID_INEXISTENT {
                let qlimit_peer = if (flags & BLOCK_EMERGE_ALLOW_GEN) != 0 {
                    self.m_qlimit_generate
                } else {
                    self.m_qlimit_diskonly
                };
                if *count_guard >= qlimit_peer {
                    return false;
                }
            } else {
                // limit block enqueue requests for active blocks to 1/2 of
                // total
                if *count_guard * 2 >= self.m_qlimit_total {
                    return false;
                }
            }
        }

        // upstream: unordered_map::emplace decides whether the entry already
        // existed
        let entry_existed = self.m_blocks_enqueued.contains_key(&pos);
        let entry = self
            .m_blocks_enqueued
            .entry(pos)
            .or_insert_with(BlockEmergeData::default);

        for cb in callbacks.drain(..) {
            entry.callbacks.push(cb);
        }

        if entry_existed {
            entry.flags |= flags;
        } else {
            entry.flags = flags;
            entry.peer_requested = peer_requested;
            *count_guard += 1;
        }
        *entry_already_exists = entry_existed;
        true
    }

    /// `EmergeManager::popBlockEmergeData`
    fn pop_block_emerge_data(&mut self, pos: V3s16) -> Option<BlockEmergeData> {
        let bedata = self.m_blocks_enqueued.remove(&pos)?;
        let count_peer = self
            .m_peer_queue_count
            .get_mut(&bedata.peer_requested)
            .unwrap_or_else(|| panic!("peer count must exist"));
        debug_assert!(*count_peer != 0);
        *count_peer = count_peer.saturating_sub(1);
        Some(bedata)
    }

    /// `EmergeThread::getBlockOrStartGen` — one step of the emerge pipeline.
    ///
    /// `from_db` == false is the first invocation (memory check only);
    /// `from_db` == true is the second invocation after the database load.
    /// The resulting state transitions are recorded in `m_block_states`.
    pub fn get_block_or_start(
        &mut self,
        map: &mut Map,
        pos: V3s16,
        allow_gen: bool,
        from_db: bool,
        hooks: &mut EmergeHooks,
    ) -> EmergeAction {
        let block_ok = |b: Option<&MapBlock>| b.map(|b| b.is_generated()).unwrap_or(false);

        self.m_block_states.insert(pos, BlockState::InUse);

        // 1). Attempt to fetch block from memory
        if let Some(b) = map.get_block_no_create_no_ex(pos) {
            if block_ok(Some(&*b)) {
                self.m_block_states.insert(pos, BlockState::Ready);
                // if we just read it from the db but the block exists that
                // means someone else was faster. don't touch it to prevent
                // data loss.
                return EmergeAction::FromMemory;
            }
        } else if !from_db {
            // 2). We should attempt loading it
            return EmergeAction::FromDisk;
        } else {
            // 2). Second invocation, we have the data
            let loaded = match hooks.load_block.as_deref_mut() {
                Some(f) => f(map, pos),
                None => map.emerge_block(pos, false).is_some(),
            };
            if loaded
                && block_ok(map.get_block_no_create_no_ex(pos).map(|b| &*b))
            {
                self.m_block_states.insert(pos, BlockState::Ready);
                return EmergeAction::FromDisk;
            }
        }

        // 3). Attempt to start generation
        if allow_gen {
            let generated = match hooks.generate.as_deref_mut() {
                Some(f) => f(map, pos),
                None => false,
            };
            if generated {
                self.m_block_states.insert(pos, BlockState::Ready);
                return EmergeAction::Generated;
            }
        }

        // All attempts failed; cancel this block emerge
        self.m_block_states.insert(pos, BlockState::Idle);
        EmergeAction::Cancelled
    }

    /// `EmergeThread::run` for one item: pops the front of the queue
    /// (deterministic FIFO), runs the emerge pipeline and the completion
    /// callbacks. Returns `(blockpos, action)` or `None` when the queue is
    /// empty.
    pub fn process_one(
        &mut self,
        map: &mut Map,
        hooks: &mut EmergeHooks,
    ) -> Option<(V3s16, EmergeAction)> {
        // popBlockEmerge
        let pos = self.m_block_queue.pop_front()?;
        let Some(bedata) = self.pop_block_emerge_data(pos) else {
            return Some((pos, EmergeAction::Cancelled));
        };

        let allow_gen = (bedata.flags & BLOCK_EMERGE_ALLOW_GEN) != 0;

        let mut action =
            self.get_block_or_start(map, pos, allow_gen, false, hooks);

        // Try to load it
        if action == EmergeAction::FromDisk {
            // actually load it, then decide again
            action = self.get_block_or_start(map, pos, allow_gen, true, hooks);
        }

        self.run_completion_callbacks(pos, action, bedata.callbacks);
        Some((pos, action))
    }

    /// `EmergeThread::runCompletionCallbacks`
    pub fn run_completion_callbacks(
        &mut self,
        pos: V3s16,
        action: EmergeAction,
        callbacks: EmergeCallbackList,
    ) {
        for cb in callbacks {
            cb(pos, action);
        }
    }

    /// `EmergeThread::cancelPendingItems` — drains the queue, invoking every
    /// completion callback with `EMERGE_CANCELLED`; all affected blocks end
    /// up `BlockState::Idle`.
    pub fn cancel_pending_items(&mut self) {
        while let Some(pos) = self.m_block_queue.pop_front() {
            if let Some(bedata) = self.pop_block_emerge_data(pos) {
                self.m_block_states.insert(pos, BlockState::Idle);
                self.run_completion_callbacks(pos, EmergeAction::Cancelled, bedata.callbacks);
            }
        }
    }

    /// Current lifecycle state (0 = `Idle` if never seen).
    pub fn block_state(&self, pos: V3s16) -> BlockState {
        self
            .m_block_states
            .get(&pos)
            .copied()
            .unwrap_or(BlockState::Idle)
    }

    /// Raw queue view (front = next to process).
    pub fn queue_front(&self) -> Option<V3s16> {
        self.m_block_queue.front().copied()
    }
}
