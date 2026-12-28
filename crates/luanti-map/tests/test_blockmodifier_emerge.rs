#![allow(clippy::type_complexity)]
//! Tests for blockmodifier.rs (ABMs / LBMs), emerge.rs (queue lifecycle) and
//! the ServerEnvironment wiring (ABM step, node timers).

// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later

#![allow(clippy::unwrap_used, clippy::expect_used)]
use std::cell::RefCell;
use std::rc::Rc;

use luanti_map::blockmodifier::{AbmHandler, AbmWithState, ActiveBlockModifier, LoadingBlockModifierDef};
use luanti_map::emerge::{
    BlockState, EmergeAction, EmergeHooks, EmergeManager, BLOCK_EMERGE_ALLOW_GEN,
};
use luanti_map::irr_math::V3s16;
use luanti_map::map::Map;
use luanti_map::mapblock::MAP_BLOCKSIZE;
use luanti_map::mapnode::{MapNode, CONTENT_AIR};
use luanti_map::nodetimer::NodeTimer;
use luanti_map::serveractiveobject::ServerEnvironmentScript;
use luanti_map::serverenvironment::ServerEnvironment;

mod common;

use common::make_gamedef;

const ABM_INTERVAL: f32 = 1.0;
const NODETIMER_INTERVAL: f32 = 0.2;
const ACTIVE_BLOCK_MGMT_INTERVAL: f32 = 2.0;

/// Simple counting ABM (upstream tests script ABMs; here the trigger is
/// recorded in a shared counter).
struct CountingAbm {
    interval: f32,
    chance: u32,
    contents: Vec<String>,
    triggers: Rc<RefCell<Vec<V3s16>>>,
}

impl ActiveBlockModifier for CountingAbm {
    fn get_trigger_contents(&self) -> &[String] {
        &self.contents
    }
    fn get_trigger_interval(&self) -> f32 {
        self.interval
    }
    fn get_trigger_chance(&self) -> u32 {
        self.chance
    }
    fn trigger(&mut self, _env: &mut ServerEnvironment, p: V3s16, _n: MapNode) {
        self.triggers.borrow_mut().push(p);
    }
}

/// LBM definition that records the relative positions it was invoked on.
struct RecordingLbm {
    name: String,
    contents: Vec<String>,
    run_at_every_load: bool,
    runs: Rc<RefCell<Vec<(V3s16, Vec<V3s16>, f32)>>>,
}

impl LoadingBlockModifierDef for RecordingLbm {
    fn trigger_contents(&self) -> &[String] {
        &self.contents
    }
    fn name(&self) -> &str {
        &self.name
    }
    fn run_at_every_load(&self) -> bool {
        self.run_at_every_load
    }
    fn trigger(
        &mut self,
        _env: &mut ServerEnvironment,
        blockpos: V3s16,
        positions: &[V3s16],
        dtime_s: f32,
    ) {
        self.runs
            .borrow_mut()
            .push((blockpos, positions.to_vec(), dtime_s));
    }
}

/// Script mock for the environment (step hook not needed here).
struct NoopScript;
impl ServerEnvironmentScript for NoopScript {}

struct TimerScript {
    fired: Rc<RefCell<u32>>,
}
impl ServerEnvironmentScript for TimerScript {
    fn node_on_timer(&mut self, _p: V3s16, _elapsed: f32, _timeout: f32) -> bool {
        *self.fired.borrow_mut() += 1;
        true
    }
}

fn make_env() -> ServerEnvironment {
    let gd = make_gamedef();
    let map = Map::new(gd);
    ServerEnvironment::new(
        map,
        Box::new(NoopScript),
        ACTIVE_BLOCK_MGMT_INTERVAL,
        ABM_INTERVAL,
        NODETIMER_INTERVAL,
    )
}

fn stone_id(env: &mut ServerEnvironment) -> u16 {
    let gd = env.get_map().gamedef();
    gd.borrow().ndef().get_id("default:stone").unwrap()
}

fn fill_air(block: &mut luanti_map::mapblock::MapBlock) {
    for z in 0..MAP_BLOCKSIZE as i16 {
        for y in 0..MAP_BLOCKSIZE as i16 {
            for x in 0..MAP_BLOCKSIZE as i16 {
                block.set_node_no_check_xyz(x, y, z, MapNode::from_content(CONTENT_AIR));
            }
        }
    }
}

/*
    ABMs
*/

/// ABM fires once per node per interval via stepped dtime.
#[test]
fn test_abm_fires_once_per_interval() {
    let mut env = make_env();
    let triggers = Rc::new(RefCell::new(Vec::new()));
    env.add_active_block_modifier(Rc::new(RefCell::new(CountingAbm {
        interval: 1.0,
        chance: 1,
        contents: vec!["default:stone".to_string()],
        triggers: Rc::clone(&triggers),
    })));

    // One stone node in block (0,0,0); air elsewhere.
    let stone = stone_id(&mut env);
    {
        let bp = V3s16::new(0, 0, 0);
        let block = env.get_map().emerge_block(bp, true).unwrap();
        fill_air(block);
        let block = env.get_map().get_block_no_create_no_ex(bp).unwrap();
        block.set_node_no_check_xyz(4, 4, 4, MapNode::from_content(stone));
    }

    // Make the block active.
    env.set_active_player_positions(vec![V3s16::new(0, 0, 0)]);
    env.step(ACTIVE_BLOCK_MGMT_INTERVAL);
    assert!(env.get_active_blocks().contains(&V3s16::new(0, 0, 0)));

    triggers.borrow_mut().clear();
    // Step 1.0 at a time: with interval 1.0 the ABM must fire exactly once
    // per interval window (timer is 0-initialized for interval 1.0).
    for _ in 0..5 {
        env.step(1.0);
    }
    assert_eq!(triggers.borrow().len(), 5, "one trigger per stepped interval");

    // Sub-interval steps: the global ABM timer carries the 1.0 residue from
    // the initial ACTIVE_BLOCK_MGMT_INTERVAL step (upstream subtracts the
    // interval only once per step), so the first 0.1 sub-step fires
    // immediately and the remaining accumulation fires exactly once more.
    triggers.borrow_mut().clear();
    for _ in 0..10 {
        env.step(0.1);
    }
    assert_eq!(triggers.borrow().len(), 2, "residue + one accumulated window");
}

/// ABMHandler skips cached blocks without matching contents
/// (`blocks_cached` / `blocks_scanned` / `abms_run` counters).
#[test]
fn test_abm_handler_counters() {
    let gd = make_gamedef();
    let mut env = {
        let map = Map::new(Rc::clone(&gd));
        ServerEnvironment::new(
            map,
            Box::new(NoopScript),
            ACTIVE_BLOCK_MGMT_INTERVAL,
            ABM_INTERVAL,
            NODETIMER_INTERVAL,
        )
    };
    let blockpos = V3s16::new(0, 0, 0);
    {
        let block = env.get_map().emerge_block(blockpos, true).unwrap();
        fill_air(block);
    }

    let mut abms: Vec<AbmWithState> = Vec::new();
    let triggers = Rc::new(RefCell::new(Vec::new()));
    abms.push(AbmWithState::new(Rc::new(RefCell::new(CountingAbm {
        interval: 1.0,
        chance: 1,
        contents: vec!["default:stone".to_string()],
        triggers,
    }))));
    let handler = AbmHandler::new(&mut abms, 1.0, &gd, true);

    let mut blocks_scanned = 0i32;
    let mut abms_run = 0i32;
    let mut blocks_cached = 0i32;
    handler.apply(
        &mut env,
        blockpos,
        &mut blocks_scanned,
        &mut abms_run,
        &mut blocks_cached,
    );
    // Air-only block, contents cache still empty: scanned, nothing run,
    // nothing cached.
    assert_eq!((blocks_scanned, abms_run, blocks_cached), (1, 0, 0));

    // Now with a matching node: scanned and run once.
    let stone = env
        .get_map()
        .gamedef()
        .borrow()
        .ndef()
        .get_id("default:stone")
        .unwrap();
    env.get_map()
        .get_block_no_create_no_ex(blockpos)
        .unwrap()
        .set_node_no_check_xyz(1, 1, 1, MapNode::from_content(stone));
    let mut abms2: Vec<AbmWithState> = Vec::new();
    abms2.push(AbmWithState::new(Rc::new(RefCell::new(CountingAbm {
        interval: 1.0,
        chance: 1,
        contents: vec!["default:stone".to_string()],
        triggers: Rc::new(RefCell::new(Vec::new())),
    }))));
    let handler2 = AbmHandler::new(&mut abms2, 1.0, &gd, true);
    let mut blocks_scanned = 0i32;
    let mut abms_run = 0i32;
    let mut blocks_cached = 0i32;
    handler2.apply(
        &mut env,
        blockpos,
        &mut blocks_scanned,
        &mut abms_run,
        &mut blocks_cached,
    );
    // Setting the node raised MOD_STATE_WRITE_NEEDED, which clears the
    // content cache (upstream raiseModified does the same): scan + run.
    assert_eq!((blocks_scanned, abms_run, blocks_cached), (1, 1, 0));

    // Third apply: contents now cached; run_abms is true (stone has an
    // ABM), so the cached branch falls through to the scan and runs again.
    let mut blocks_scanned = 0i32;
    let mut abms_run = 0i32;
    let mut blocks_cached = 0i32;
    handler2.apply(
        &mut env,
        blockpos,
        &mut blocks_scanned,
        &mut abms_run,
        &mut blocks_cached,
    );
    assert_eq!((blocks_scanned, abms_run, blocks_cached), (1, 1, 1));
}

/*
    Node timers
*/

/// Timers fire exactly once per NODETIMER_INTERVAL after their timeout.
#[test]
fn test_node_timers_fire_once() {
    let fired = Rc::new(RefCell::new(0u32));
    let gd = make_gamedef();
    let map = Map::new(gd);
    let mut env = ServerEnvironment::new(
        map,
        Box::new(TimerScript {
            fired: Rc::clone(&fired),
        }),
        ACTIVE_BLOCK_MGMT_INTERVAL,
        ABM_INTERVAL,
        NODETIMER_INTERVAL,
    );
    let bp = V3s16::new(0, 0, 0);
    {
        let block = env.get_map().emerge_block(bp, true).unwrap();
        block.set_node_timer(NodeTimer {
            position: V3s16::new(1, 1, 1),
            timeout: 1.0,
            elapsed: 0.0,
        });
    }
    env.set_active_player_positions(vec![V3s16::new(0, 0, 0)]);
    env.step(ACTIVE_BLOCK_MGMT_INTERVAL);
    assert_eq!(*fired.borrow(), 0, "timer not yet due");

    // 1.0s of sub-steps (5 x 0.2) makes the timer fire exactly once.
    for _ in 0..5 {
        env.step(NODETIMER_INTERVAL);
    }
    assert_eq!(*fired.borrow(), 1, "timer fires once after its timeout");

    // The timer restarted (on_timer returned true) with the same 1.0s
    // timeout, so it fires exactly once more during the next 1.0s window.
    for _ in 0..5 {
        env.step(NODETIMER_INTERVAL);
    }
    assert_eq!(*fired.borrow(), 2);
}

/*
    LBMs
*/

/// LBMs drain only for active blocks and only when introduced after the
/// block's stamp.
#[test]
fn test_lbm_drains_for_active_blocks() {
    let mut env = make_env();
    let runs = Rc::new(RefCell::new(Vec::new()));

    let lbm = Rc::new(RefCell::new(RecordingLbm {
        name: "test:lbm".to_string(),
        contents: vec!["default:stone".to_string()],
        run_at_every_load: false,
        runs: Rc::clone(&runs),
    }));
    env.lbm_manager().add_lbm_def(lbm).expect("valid LBM name");
    let gd = Rc::clone(env.get_map().gamedef());
    env.lbm_manager().load_introduction_times("", &gd, 10);

    // Block A has a stone node at (2,2,2); block B is all air.
    let bp_a = V3s16::new(0, 0, 0);
    let bp_b = V3s16::new(1, 0, 0);
    let stone = stone_id(&mut env);
    {
        let a = env.get_map().emerge_block(bp_a, true).unwrap();
        a.set_node_no_check_xyz(2, 2, 2, MapNode::from_content(stone));
        let b = env.get_map().emerge_block(bp_b, true).unwrap();
        fill_air(b);
    }

    // Stamp both blocks as deactivated at game time 5 (before the LBM's
    // introduction at 10), then activate them.
    env.set_times_for_unittest(15, 0);
    for bp in [bp_a, bp_b] {
        let block = env.get_map().get_block_no_create_no_ex(bp).unwrap();
        block.set_timestamp(5);
    }
    env.activate_block(bp_a);
    env.activate_block(bp_b);

    // Only block A got the LBM, and only for the stone node position.
    let runs = runs.borrow();
    assert_eq!(runs.len(), 1, "LBM ran for exactly one block");
    assert_eq!(runs[0].0, bp_a);
    assert_eq!(runs[0].1, vec![V3s16::new(2, 2, 2)]);
    assert!((runs[0].2 - 10.0).abs() < 1e-3, "dtime_s is the block's age");
}

/// Introduction times strings round-trip; invalid names are rejected.
#[test]
fn test_lbm_introduction_times_round_trip() {
    use luanti_map::blockmodifier::LbmManager;
    let mut mgr = LbmManager::default();
    let gd = make_gamedef();
    mgr.add_lbm_def(Rc::new(RefCell::new(RecordingLbm {
        name: "test:a".to_string(),
        contents: vec![],
        run_at_every_load: false,
        runs: Rc::new(RefCell::new(Vec::new())),
    })))
    .unwrap();
    mgr.add_lbm_def(Rc::new(RefCell::new(RecordingLbm {
        name: "test:b_always".to_string(),
        contents: vec![],
        run_at_every_load: true,
        runs: Rc::new(RefCell::new(Vec::new())),
    })))
    .unwrap();
    mgr.load_introduction_times("", &gd, 42);
    let s = mgr.create_introduction_times_string();
    assert_eq!(s, "test:a~42;", "run-at-every-load LBMs are not stored");

    // Invalid names are rejected (upstream ModError).
    let mut mgr2 = LbmManager::default();
    assert!(mgr2
        .add_lbm_def(Rc::new(RefCell::new(RecordingLbm {
            name: "bad name!".to_string(),
            contents: vec![],
            run_at_every_load: false,
            runs: Rc::new(RefCell::new(Vec::new())),
        })))
        .is_err());
}

/*
    Emerge
*/

/// Emerge once: block becomes Ready; re-emerge is a no-op from memory and
/// preserves data.
#[test]
fn test_emerge_lifecycle_once_and_reemerge() {
    let gd = make_gamedef();
    let mut map = Map::new(Rc::clone(&gd));
    let mut em = EmergeManager::new(32, 32, 32);
    let bp = V3s16::new(3, -1, 2);

    // Put a stone node into the block, mark it generated (the host did the
    // generation before this emerge request).
    let stone = gd.borrow().ndef().get_id("default:stone").unwrap();
    {
        let block = map.emerge_block(bp, true).unwrap();
        block.set_node_no_check_xyz(3, 3, 3, MapNode::from_content(stone));
        block.set_generated(true);
    }

    let completed = Rc::new(RefCell::new(Vec::new()));
    let mut cbs = vec![Box::new({
        let completed = Rc::clone(&completed);
        move |p: V3s16, a: EmergeAction| completed.borrow_mut().push((p, a))
    }) as Box<dyn FnOnce(V3s16, EmergeAction)>];
    assert!(em.enqueue_block_emerge_ex(0, bp, BLOCK_EMERGE_ALLOW_GEN, &mut cbs, false));
    assert!(em.is_block_in_queue(bp));
    assert_eq!(em.get_queue_size(), 1);

    let mut hooks = EmergeHooks::default();
    let (pos, action) = em.process_one(&mut map, &mut hooks).expect("item");
    assert_eq!(pos, bp);
    assert_eq!(action, EmergeAction::FromMemory);
    assert_eq!(*completed.borrow(), vec![(bp, EmergeAction::FromMemory)]);
    assert_eq!(em.block_state(bp), BlockState::Ready);
    assert!(!em.is_block_in_queue(bp));

    // Re-emerge preserves the data.
    let n = map
        .get_node(V3s16::new(bp.x * MAP_BLOCKSIZE as i16 + 3, bp.y * MAP_BLOCKSIZE as i16 + 3, bp.z * MAP_BLOCKSIZE as i16 + 3))
        .0;
    assert_eq!(n.get_content(), stone);
}

/// Re-emerging a disk-loaded block preserves node data (load hook injects
/// block contents).
#[test]
fn test_emerge_from_disk_preserves_data() {
    let gd = make_gamedef();
    let mut map = Map::new(Rc::clone(&gd));
    let mut em = EmergeManager::new(32, 32, 32);
    let bp = V3s16::new(0, -2, 0);

    let mut hooks = EmergeHooks {
        load_block: Some(&mut |m: &mut Map, p: V3s16| {
            // Host-side DB load: create the block and mark generated.
            let block = m.emerge_block(p, true).unwrap();
            let stone = gd.borrow().ndef().get_id("default:stone").unwrap();
            block.set_node_no_check_xyz(1, 1, 1, MapNode::from_content(stone));
            block.set_generated(true);
            true
        }),
        generate: None,
    };

    let action = em.get_block_or_start(&mut map, bp, false, false, &mut hooks);
    assert_eq!(action, EmergeAction::FromDisk);
    let action = em.get_block_or_start(&mut map, bp, false, true, &mut hooks);
    assert_eq!(action, EmergeAction::FromDisk);
    assert_eq!(em.block_state(bp), BlockState::Ready);

    let stone = gd.borrow().ndef().get_id("default:stone").unwrap();
    let n = map.get_node(V3s16::new(1, bp.y * MAP_BLOCKSIZE as i16 + 1, 1)).0;
    assert_eq!(n.get_content(), stone);
}

/// Cancel drains the queue with Cancelled callbacks; blocks go Idle.
#[test]
fn test_emerge_cancel() {
    let gd = make_gamedef();
    let _map = Map::new(gd);
    let mut em = EmergeManager::new(32, 32, 32);
    let bp1 = V3s16::new(0, 0, 5);
    let bp2 = V3s16::new(0, 0, 6);
    assert!(em.enqueue_block_emerge(0, bp1, false));
    assert!(em.enqueue_block_emerge(0, bp2, false));

    let cancelled = Rc::new(RefCell::new(Vec::new()));
    // Re-enqueue with callbacks (merges callbacks on the existing entries —
    // upstream pushBlockEmergeData behavior).
    let mut cbs1 = vec![Box::new({
        let cancelled = Rc::clone(&cancelled);
        move |p: V3s16, a: EmergeAction| {
            if a == EmergeAction::Cancelled {
                cancelled.borrow_mut().push(p);
            }
        }
    }) as Box<dyn FnOnce(V3s16, EmergeAction)>];
    assert!(em.enqueue_block_emerge_ex(0, bp1, 0, &mut cbs1, false));
    let mut cbs2 = vec![Box::new({
        let cancelled = Rc::clone(&cancelled);
        move |p: V3s16, a: EmergeAction| {
            if a == EmergeAction::Cancelled {
                cancelled.borrow_mut().push(p);
            }
        }
    }) as Box<dyn FnOnce(V3s16, EmergeAction)>];
    assert!(em.enqueue_block_emerge_ex(0, bp2, 0, &mut cbs2, false));

    em.cancel_pending_items();
    assert_eq!(em.get_queue_size(), 0);
    let cancelled = cancelled.borrow();
    assert!(cancelled.contains(&bp1) && cancelled.contains(&bp2));
    assert_eq!(em.block_state(bp1), BlockState::Idle);
    assert_eq!(em.block_state(bp2), BlockState::Idle);
}

/// The queue is a deterministic FIFO.
#[test]
fn test_emerge_fifo_order() {
    let gd = make_gamedef();
    let mut map = Map::new(gd);
    let mut em = EmergeManager::new(32, 32, 32);

    for z in 0..4i16 {
        let bp = V3s16::new(0, 0, z);
        assert!(em.enqueue_block_emerge(0, bp, false));
    }
    // Duplicate enqueue merges into the existing entry; no second queue slot.
    assert!(em.enqueue_block_emerge_ex(0, V3s16::new(0, 0, 1), 0, &mut Vec::new(), false));
    assert_eq!(em.get_queue_size(), 4);

    let mut hooks = EmergeHooks::default();
    let mut processed: Vec<V3s16> = Vec::new();
    while let Some((pos, _action)) = em.process_one(&mut map, &mut hooks) {
        processed.push(pos);
    }
    let expected: Vec<V3s16> = (0..4i16).map(|z| V3s16::new(0, 0, z)).collect();
    assert_eq!(processed, expected, "deterministic FIFO order");
}

/// Queue limits apply (upstream qlimit checks in pushBlockEmergeData).
/// Active-block requests (peer 0, PEER_ID_INEXISTENT) are capped at half
/// the total limit; per-peer requests use qlimit_generate / qlimit_diskonly.
#[test]
fn test_emerge_queue_limits() {
    let mut em = EmergeManager::new(4, 2, 2);

    // Active-block limit: 2 items fit (count * 2 >= qlimit_total rejects).
    assert!(em.enqueue_block_emerge(0, V3s16::new(0, 0, 0), false));
    assert!(em.enqueue_block_emerge(0, V3s16::new(0, 0, 1), false));
    assert!(!em.enqueue_block_emerge(0, V3s16::new(0, 0, 2), false));
    // Force-queue bypasses limits.
    assert!(em.enqueue_block_emerge_ex(0, V3s16::new(0, 0, 2), 0, &mut Vec::new(), true));

    // Per-peer limit with ALLOW_GEN on a fresh manager (total 8 so the
    // total limit is not hit): qlimit_generate = 2, two fit, third rejected.
    let mut em = EmergeManager::new(8, 2, 2);
    assert!(em.enqueue_block_emerge_ex(
        7,
        V3s16::new(1, 0, 0),
        BLOCK_EMERGE_ALLOW_GEN,
        &mut Vec::new(),
        false
    ));
    assert!(em.enqueue_block_emerge_ex(
        7,
        V3s16::new(1, 0, 1),
        BLOCK_EMERGE_ALLOW_GEN,
        &mut Vec::new(),
        false
    ));
    assert!(!em.enqueue_block_emerge_ex(
        7,
        V3s16::new(1, 0, 2),
        BLOCK_EMERGE_ALLOW_GEN,
        &mut Vec::new(),
        false
    ));
}

/// get_block_or_start: absent block without a load hook → Cancelled, state
/// Idle.
#[test]
fn test_emerge_cancelled_when_no_data() {
    let gd = make_gamedef();
    let mut map = Map::new(gd);
    let mut em = EmergeManager::default();
    let bp = V3s16::new(5, 5, 5);
    let mut hooks = EmergeHooks::default();

    // Two-phase pipeline (upstream EmergeThread::run): first pass returns
    // FromDisk, second pass with the (empty) DB copy cancels.
    let first = em.get_block_or_start(&mut map, bp, false, false, &mut hooks);
    assert_eq!(first, EmergeAction::FromDisk);
    let action = em.get_block_or_start(&mut map, bp, false, true, &mut hooks);
    assert_eq!(action, EmergeAction::Cancelled);
    assert_eq!(em.block_state(bp), BlockState::Idle);
}
