#![allow(clippy::field_reassign_with_default, dead_code)]
//! Ore placement determinism over fixed seeds (per type), `place_ore`
//! Y-clamp behavior, and decoration density math.
//! (Counterparts of upstream unittest coverage for mg_ore/mg_decoration
//! quirks; upstream has no dedicated test_ore.cpp in this snapshot.)
//!
//! SPDX-License-Identifier: LGPL-2.1-or-later

use luanti_map::irr_math::V3s16;
use luanti_map::mapgen::mg_decoration::{
    Decoration, DecorationBase, DecoSimple, MapgenContext,
};
use luanti_map::mapgen::mg_ore::{
    Ore, OreBlob, OreParams, OreScatter, OreSheet, OreStratum, OreVein, OreManager, OreType,
    OREFLAG_USE_NOISE,
};
use luanti_map::mapnode::{ContentT, MapNode, CONTENT_AIR};
use luanti_map::voxel::{VoxelArea, VoxelManipulator};
use luanti_util::noise::NoiseParams;
use luanti_map::mapgen::mg_decoration::V2s16;

/// Fully stone-filled vmanip (ore `c_wherein` target).
fn make_stone_vm(sx: i16, sy: i16, sz: i16) -> VoxelManipulator {
    let mut vm = VoxelManipulator::new();
    vm.add_area(VoxelArea::new(
        V3s16::new(0, 0, 0),
        V3s16::new(sx - 1, sy - 1, sz - 1),
    ));
    vm.m_data = vec![MapNode::new(1, 0, 0); vm.m_area.get_volume() as usize];
    vm
}

/// Vmanip with a stone (content 1) floor at y=0 and air above.
fn make_vm(sx: i16, sy: i16, sz: i16) -> VoxelManipulator {
    let mut vm = VoxelManipulator::new();
    vm.add_area(VoxelArea::new(
        V3s16::new(0, 0, 0),
        V3s16::new(sx - 1, sy - 1, sz - 1),
    ));
    vm.m_data = vec![MapNode::from_content(CONTENT_AIR); vm.m_area.get_volume() as usize];
    for z in 0..sz {
        for x in 0..sx {
            let i = vm.m_area.index(x, 0, z);
            vm.m_data[i as usize] = MapNode::new(1, 0, 0);
        }
    }
    vm
}

fn count_content(vm: &VoxelManipulator, c: ContentT) -> u32 {
    vm.m_data.iter().filter(|n| n.param0 == c).count() as u32
}

fn ore_params() -> OreParams {
    OreParams {
        c_ore: 9,
        c_wherein: vec![1],
        clust_scarcity: 4,
        clust_num_ores: 8,
        clust_size: 3,
        y_min: 0,
        y_max: 7,
        ore_param2: 3,
        flags: 0,
        nthresh: -1.0, // accept everything where noise runs
        np: NoiseParams::default(),
        biomes: Default::default(),
    }
}

/// Every ore type must produce bit-identical results for a fixed seed.
#[test]
fn test_ore_determinism_per_type() {
    let nmin = V3s16::new(0, 0, 0);
    let nmax = V3s16::new(7, 7, 7);

    macro_rules! determinism {
        ($ctor:expr) => {{
            let mut a = $ctor;
            a.p = ore_params();
            let mut vm_a = make_stone_vm(8, 8, 8);
            a.generate(&mut vm_a, 12345, 42, nmin, nmax, None);

            let mut b = $ctor;
            b.p = ore_params();
            let mut vm_b = make_stone_vm(8, 8, 8);
            b.generate(&mut vm_b, 12345, 42, nmin, nmax, None);

            assert_eq!(vm_a.m_data, vm_b.m_data, "same seed must be bit-identical");
            assert!(count_content(&vm_a, 9) > 0, "ore must have been placed");
        }};
    }

    determinism!(OreScatter::new());
    determinism!(OreSheet {
        p: OreParams::default(),
        column_height_min: 1,
        column_height_max: 3,
        column_midpoint_factor: 0.5,
        noise: None,
    });
    determinism!(OreStratum::new());
}

/// Vein/Blob/Puff have extra fields; check them explicitly (they also
/// exercise the lazy-noise creation path).
#[test]
fn test_ore_determinism_blob_vein_puff() {
    let nmin = V3s16::new(0, 0, 0);
    let nmax = V3s16::new(7, 7, 7);

    // Blob
    let mut a = OreBlob::new();
    a.p = ore_params();
    let mut vm_a = make_stone_vm(8, 8, 8);
    a.generate(&mut vm_a, 999, 7, nmin, nmax, None);
    let mut b = OreBlob::new();
    b.p = ore_params();
    let mut vm_b = make_stone_vm(8, 8, 8);
    b.generate(&mut vm_b, 999, 7, nmin, nmax, None);
    assert_eq!(vm_a.m_data, vm_b.m_data);
    assert!(count_content(&vm_a, 9) > 0);

    // Vein (exercises the randval = next()/(RANDOM_RANGE/2)-1 quirk)
    let mut a = OreVein::new();
    a.p = ore_params();
    a.random_factor = 1.0;
    let mut vm_a = make_stone_vm(8, 8, 8);
    a.generate(&mut vm_a, 5150, 13, nmin, nmax, None);
    let mut b = OreVein::new();
    b.p = ore_params();
    b.random_factor = 1.0;
    let mut vm_b = make_stone_vm(8, 8, 8);
    b.generate(&mut vm_b, 5150, 13, nmin, nmax, None);
    assert_eq!(vm_a.m_data, vm_b.m_data);
    assert!(count_content(&vm_a, 9) > 0);
}

/// Different seeds must (over a couple of runs) give different placement.
#[test]
fn test_ore_seed_sensitivity() {
    let nmin = V3s16::new(0, 0, 0);
    let nmax = V3s16::new(7, 7, 7);

    let mut a = OreScatter::new();
    a.p = ore_params();
    let mut vm_a = make_stone_vm(8, 8, 8);
    a.generate(&mut vm_a, 1, 1, nmin, nmax, None);

    let mut b = OreScatter::new();
    b.p = ore_params();
    let mut vm_b = make_stone_vm(8, 8, 8);
    b.generate(&mut vm_b, 2, 2, nmin, nmax, None);

    assert_ne!(vm_a.m_data, vm_b.m_data);
}

/// `place_ore` Y-clamp quirks.
#[test]
fn test_place_ore_y_clamp() {
    let mut ore = OreScatter::new();
    ore.p = ore_params();
    ore.p.y_min = 2;
    ore.p.y_max = 5;

    // Fully outside -> not placed
    let mut vm = make_stone_vm(8, 8, 8);
    assert_eq!(
        ore.place_ore(&mut vm, 7, 1, V3s16::new(0, 0, 0), V3s16::new(7, 1, 7), None),
        0
    );

    // clust_size >= height -> not placed (height after clamp = 1)
    assert_eq!(
        ore.place_ore(&mut vm, 7, 1, V3s16::new(0, 2, 0), V3s16::new(7, 2, 7), None),
        0
    );

    // Partial overlap: clamped to [2,5]; placed
    assert_eq!(
        ore.place_ore(&mut vm, 7, 1, V3s16::new(0, 0, 0), V3s16::new(7, 7, 7), None),
        1
    );
}

/// OreManager: place_all_ores increments blockseed per ore and sums counts.
#[test]
fn test_ore_manager_place_all() {
    let mut mgr = OreManager::default();
    for _ in 0..3 {
        let mut ore = OreManager::create(OreType::Scatter);
        ore.params_mut().c_ore = 9;
        ore.params_mut().c_wherein = vec![1];
        ore.params_mut().clust_scarcity = 4;
        ore.params_mut().clust_num_ores = 8;
        ore.params_mut().clust_size = 3;
        ore.params_mut().y_min = 0;
        ore.params_mut().y_max = 7;
        mgr.ores.push(ore);
    }

    let mut vm = make_stone_vm(8, 8, 8);
    let n = mgr.place_all_ores(&mut vm, 77, 42, V3s16::new(0, 0, 0), V3s16::new(7, 7, 7), None);
    assert_eq!(n, 3, "each ore reports 1 when placed");
    assert!(count_content(&vm, 9) > 0);
}

/// Decorations: density math (fill_ratio, cover mode >= 10, low-density
/// chance) and DecoSimple placement.
#[test]
fn test_deco_density_and_placement() {
    struct TestMg {
        vm: VoxelManipulator,
        events: Vec<(V3s16, usize)>,
    }

    impl MapgenContext for TestMg {
        fn vm(&mut self) -> &mut VoxelManipulator {
            &mut self.vm
        }
        fn seed(&self) -> i32 {
            1234
        }
        fn biomemap(&self) -> Option<&[u16]> {
            None
        }
        fn heightmap(&self) -> Option<&[i16]> {
            None
        }
        fn find_ground_level(&self, _p: V2s16, y_min: i16, _y_max: i16) -> i16 {
            y_min
        }
        fn find_liquid_surface(&self, _p: V2s16, y_min: i16, _y_max: i16) -> i16 {
            y_min
        }
        fn get_surfaces(
            &self,
            _p: V2s16,
            y_min: i16,
            _y_max: i16,
            floors: &mut Vec<i16>,
            _ceilings: &mut Vec<i16>,
        ) {
            floors.push(y_min);
        }
        fn add_decoration_event(&mut self, pos: V3s16, deco_index: usize) {
            self.events.push((pos, deco_index));
        }
    }

    let sidelen = 4i16;

    // Cover mode: nval >= 10.0 -> exactly area decorations attempted, one per
    // cell (sequential sweep, not random).
    let mut deco = DecoSimple::default();
    deco.b = DecorationBase {
        flags: 0,
        sidelen,
        y_min: 0,
        y_max: 7,
        fill_ratio: 10.0,
        c_place_on: vec![1],
        nspawnby: -1,
        ..Default::default()
    };
    deco.c_decos = vec![9];
    deco.deco_height = 1;

    let mut mg = TestMg {
        vm: make_vm(sidelen, 8, sidelen),
        events: Vec::new(),
    };
    deco.place_deco(&mut mg, 100, V3s16::new(0, 0, 0), V3s16::new(sidelen - 1, 7, sidelen - 1));
    let placed = count_content(&mg.vm, 9);
    assert_eq!(placed as i32, (sidelen * sidelen) as i32, "cover mode places one per cell");
    assert_eq!(mg.events.len(), placed as usize);

    // fill_ratio = 1.0 -> area * 1.0 decorations, all random positions but
    // deco_count == area (since >= 1.0).
    let mut deco = DecoSimple::default();
    deco.b = DecorationBase {
        flags: 0,
        sidelen,
        y_min: 0,
        y_max: 7,
        fill_ratio: 1.0,
        c_place_on: vec![1],
        nspawnby: -1,
        ..Default::default()
    };
    deco.c_decos = vec![9];
    deco.deco_height = 1;

    let mut mg = TestMg {
        vm: make_vm(sidelen, 8, sidelen),
        events: Vec::new(),
    };
    deco.place_deco(&mut mg, 100, V3s16::new(0, 0, 0), V3s16::new(sidelen - 1, 7, sidelen - 1));
    assert!(count_content(&mg.vm, 9) > 0);

    // Determinism for the same seed.
    let mut deco2 = deco.clone();
    let mut mg2 = TestMg {
        vm: make_vm(sidelen, 8, sidelen),
        events: Vec::new(),
    };
    deco2.place_deco(&mut mg2, 100, V3s16::new(0, 0, 0), V3s16::new(sidelen - 1, 7, sidelen - 1));
    assert_eq!(mg.vm.m_data, mg2.vm.m_data, "same blockseed must be deterministic");

    // Very low density: deco_count is 0 or 1 (probabilistic), never more.
    let mut deco = DecoSimple::default();
    deco.b = DecorationBase {
        flags: 0,
        sidelen,
        y_min: 0,
        y_max: 7,
        fill_ratio: 0.01,
        c_place_on: vec![1],
        nspawnby: -1,
        ..Default::default()
    };
    deco.c_decos = vec![9];
    deco.deco_height = 1;
    let mut mg = TestMg {
        vm: make_vm(sidelen, 8, sidelen),
        events: Vec::new(),
    };
    deco.place_deco(&mut mg, 100, V3s16::new(0, 0, 0), V3s16::new(sidelen - 1, 7, sidelen - 1));
    assert!(count_content(&mg.vm, 9) <= 1);

    // Square-area restriction: non-square chunk panics (upstream BaseException).
    let mut deco = DecoSimple::default();
    deco.b = DecorationBase {
        flags: 0,
        sidelen,
        y_min: 0,
        y_max: 7,
        fill_ratio: 1.0,
        c_place_on: vec![1],
        nspawnby: -1,
        ..Default::default()
    };
    deco.c_decos = vec![9];
    let mut mg = TestMg {
        vm: make_vm(4, 8, 8),
        events: Vec::new(),
    };
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        deco.place_deco(&mut mg, 100, V3s16::new(0, 0, 0), V3s16::new(3, 7, 7));
    }));
    assert!(result.is_err(), "non-square area must fail like upstream");
}

/// DecoSimple::generate honors y bounds, can_place_on, and force_placement.
#[test]
fn test_deco_simple_generate() {
    let mut vm = make_vm(4, 6, 4);
    // Column floor: stone at y=3, air above.
    {
        let i = vm.m_area.index(1, 3, 1);
        vm.m_data[i as usize] = MapNode::new(1, 0, 0);
    }

    let mut deco = DecoSimple::default();
    deco.b = DecorationBase {
        flags: 0,
        c_place_on: vec![1],
        nspawnby: -1,
        ..Default::default()
    };
    deco.c_decos = vec![9];
    deco.deco_height = 2;

    let mut pr = luanti_util::PcgRandom::new(12345);
    let n = deco.generate(&mut vm, &mut pr, V3s16::new(1, 3, 1), false);
    assert_eq!(n, 1);
    // two air nodes above the floor became ore
    let i4 = vm.m_area.index(1, 4, 1);
    let i5 = vm.m_area.index(1, 5, 1);
    assert_eq!(vm.m_data[i4 as usize].param0, 9);
    assert_eq!(vm.m_data[i5 as usize].param0, 9);

    // can_place_decoration: wrong place_on content is rejected
    let n = deco.generate(&mut vm, &mut pr, V3s16::new(1, 5, 1), false);
    assert_eq!(n, 0, "decoration cannot grow from an ore node (not in c_place_on)");
}

/// OREFLAG_USE_NOISE path of OreScatter filters clusters through 3D noise.
#[test]
fn test_ore_scatter_noise_filter() {
    let nmin = V3s16::new(0, 0, 0);
    let nmax = V3s16::new(7, 7, 7);

    let mut a = OreScatter::new();
    a.p = ore_params();
    a.p.flags |= OREFLAG_USE_NOISE;
    a.p.nthresh = 0.5; // high threshold: fewer clusters pass
    let mut vm_a = make_vm(8, 8, 8);
    a.generate(&mut vm_a, 42, 42, nmin, nmax, None);

    let mut b = OreScatter::new();
    b.p = ore_params();
    let mut vm_b = make_vm(8, 8, 8);
    b.generate(&mut vm_b, 42, 42, nmin, nmax, None);

    // noise-filtered variant must place a different (and typically smaller)
    // set of nodes than the unfiltered one
    assert_ne!(vm_a.m_data, vm_b.m_data);
}

/// Test helper: unwrap a Result without `unwrap`/`expect` (denied lints).
#[track_caller]
fn ok<T, E: std::fmt::Debug>(r: Result<T, E>) -> T {
    match r {
        Ok(v) => v,
        Err(e) => panic!("{e:?}"),
    }
}

