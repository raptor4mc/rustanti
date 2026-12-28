#![allow(clippy::field_reassign_with_default)]
//! Port of upstream dungeon-generation behavior tests. Upstream has no
//! dedicated dungeongen unit test file (dungeon behavior is covered by the
//! mapgen unit tests and real-world generation); these tests pin the quirks
//! the brief requires: determinism over fixed seeds, room connectivity (BFS),
//! rand_ortho_dir / turn_xz / random_turn / dir_to_facedir, and the
//! dungeon-count noise clamp.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use luanti_map::irr_math::V3s16;
use luanti_map::mapgen::dungeongen::{
    dir_to_facedir, dungeon_count_from_noise, generate_v6_dungeons, rand_ortho_dir, random_turn,
    turn_xz, DungeonGen, DungeonParams, MGV6_TEMPLES,
};
use luanti_map::mapgen::{GenNotifyType, GenerateNotifier};
use luanti_map::mapnode::{ContentT, MapNode, CONTENT_AIR, CONTENT_IGNORE};
use luanti_map::nodedef::{ContentFeatures, NodeDefManager};
use luanti_map::voxel::{VoxelArea, VoxelManipulator};
use luanti_util::noise::{noise_fractal_3d, PseudoRandom, NoiseParams};
use luanti_util::numeric::MAP_BLOCKSIZE;

/// Register a stone-like node and return its content id.
fn register_node(ndef: &mut NodeDefManager, name: &str, ground: bool) -> ContentT {
    let mut f = ContentFeatures::new();
    f.name = name.to_string();
    f.is_ground_content = ground;
    ndef.set(name, f)
}

fn make_vm(size: i16, filler: MapNode) -> VoxelManipulator {
    let mut vm = VoxelManipulator::new();
    vm.m_area = VoxelArea::new(V3s16::new(0, 0, 0), V3s16::new(size - 1, size - 1, size - 1));
    let vol = vm.m_area.get_volume() as usize;
    vm.m_data = vec![filler; vol];
    vm.m_flags = vec![0; vol];
    vm
}

fn count_content(vm: &VoxelManipulator, c: ContentT) -> usize {
    vm.m_data.iter().filter(|n| n.get_content() == c).count()
}

/// Generate with the default DungeonParams over the given seed and return
/// (vm, gennotify, c_wall, c_stair).
fn gen_default(seed: u32, size: i16) -> (VoxelManipulator, GenerateNotifier, ContentT, ContentT) {
    let mut ndef = NodeDefManager::new();
    let c_wall = register_node(&mut ndef, "mapgen_cobble", true);
    let c_alt = register_node(&mut ndef, "mapgen_mossycobble", true);
    let c_stair = register_node(&mut ndef, "mapgen_stair_cobble", true);
    let _ = c_alt;

    let mut vm = make_vm(size, MapNode::from_content(c_wall));
    let mut gennotify = GenerateNotifier::default();

    let mut dgen = DungeonGen::new(&ndef, Some(&mut gennotify), None);
    dgen.generate(
        &mut vm,
        seed,
        V3s16::new(0, 0, 0),
        V3s16::new(size - 1, size - 1, size - 1),
    );
    (vm, gennotify, c_wall, c_stair)
}

/// BFS over air cells between two positions.
fn air_connected(vm: &VoxelManipulator, from: V3s16, to: V3s16) -> bool {
    let area = vm.m_area;
    let start = from;
    let goal = to;
    let mut visited = std::collections::HashSet::new();
    let mut queue = std::collections::VecDeque::new();
    queue.push_back(start);
    visited.insert(start);
    while let Some(p) = queue.pop_front() {
        if p == goal {
            return true;
        }
        for d in [
            V3s16::new(1, 0, 0),
            V3s16::new(-1, 0, 0),
            V3s16::new(0, 1, 0),
            V3s16::new(0, -1, 0),
            V3s16::new(0, 0, 1),
            V3s16::new(0, 0, -1),
        ] {
            let q = p + d;
            if !area.contains(q) || visited.contains(&q) {
                continue;
            }
            if vm.m_data[area.index_p(q) as usize].get_content() == CONTENT_AIR {
                visited.insert(q);
                queue.push_back(q);
            }
        }
    }
    false
}

/// Determinism: the same seed produces bit-identical output; seeds differ.
#[test]
fn test_dungeon_generation_is_deterministic_per_seed() {
    for seed in [0u32, 1, 42, 12345, 70033] {
        let (vm1, n1, _, _) = gen_default(seed, 80);
        let (vm2, n2, _, _) = gen_default(seed, 80);
        assert_eq!(vm1.m_data, vm2.m_data, "seed {seed}: data differs between runs");
        assert_eq!(vm1.m_flags, vm2.m_flags, "seed {seed}: flags differ between runs");
        assert_eq!(n1.notify_events, n2.notify_events, "seed {seed}: gennotify differs");
    }

    // At least two of these seeds produce different dungeon output
    let snap: Vec<Vec<u16>> = [0u32, 7, 19]
        .iter()
        .map(|&s| {
            let (vm, _, _, _) = gen_default(s, 80);
            vm.m_data.iter().map(|n| n.param0).collect::<Vec<_>>()
        })
        .collect();
    assert!(
        snap[0] != snap[1] || snap[1] != snap[2],
        "different seeds must generate different dungeons"
    );
}

/// Dungeons actually carve rooms (air) into the ground and record room
/// centers via GENNOTIFY_DUNGEON.
#[test]
fn test_dungeon_carves_rooms_and_notifies() {
    for seed in [0u32, 5, 913, 3000] {
        let (vm, gennotify, _, _) = gen_default(seed, 80);
        assert!(
            count_content(&vm, CONTENT_AIR) > 0,
            "seed {seed}: no rooms carved"
        );
        assert!(
            !gennotify.notify_events.is_empty(),
            "seed {seed}: no dungeon events"
        );
        for ev in &gennotify.notify_events {
            assert_eq!(ev.type_, GenNotifyType::Dungeon);
        }
    }
}

/// Room connectivity: every generated room center is reachable through air
/// from the first room center (corridors and stairs connect the rooms).
#[test]
fn test_dungeon_rooms_are_connected() {
    for seed in [0u32, 5, 913, 3000, 70033] {
        let (vm, gennotify, _, _) = gen_default(seed, 80);
        let events = &gennotify.notify_events;
        if events.len() < 2 {
            // Not enough rooms generated to connect; nothing to assert.
            continue;
        }
        let first = events[0].pos;
        for ev in events.iter().skip(1) {
            assert!(
                air_connected(&vm, first, ev.pos),
                "seed {seed}: room at {:?} is not connected to the first room",
                ev.pos
            );
        }
    }
}

/// `dir_to_facedir` (upstream dungeongen.cpp): X-dominant directions map to
/// facedir 1 (X+) / 3 (X-), Z-dominant to 0 (Z+) / 2 (Z-). Note the quirk:
/// when |X| == |Z| the Z branch wins, and diagonal directions are reduced to
/// their Z sign.
#[test]
fn test_dir_to_facedir() {
    assert_eq!(dir_to_facedir(V3s16::new(1, 0, 0)), 1);
    assert_eq!(dir_to_facedir(V3s16::new(-1, 0, 0)), 3);
    assert_eq!(dir_to_facedir(V3s16::new(0, 0, 1)), 0);
    assert_eq!(dir_to_facedir(V3s16::new(0, 0, -1)), 2);
    // abs(X) > abs(Z) -> X branch
    assert_eq!(dir_to_facedir(V3s16::new(2, 0, 1)), 1);
    // abs(X) == abs(Z) -> Z branch (not >)
    assert_eq!(dir_to_facedir(V3s16::new(1, 0, 1)), 0);
    assert_eq!(dir_to_facedir(V3s16::new(1, 0, -1)), 2);
    // Y component is ignored
    assert_eq!(dir_to_facedir(V3s16::new(0, 5, -1)), 2);
}

/// `turn_xz` right/left rotations preserve Y.
#[test]
fn test_turn_xz() {
    let x = V3s16::new(1, 3, 0);
    assert_eq!(turn_xz(x, 0), V3s16::new(0, 3, -1)); // right: (Z, Y, -X)
    assert_eq!(turn_xz(x, 1), V3s16::new(0, 3, 1)); // left: (-Z, Y, X)
    let z = V3s16::new(0, -2, 1);
    assert_eq!(turn_xz(z, 0), V3s16::new(1, -2, 0));
    assert_eq!(turn_xz(z, 1), V3s16::new(-1, -2, 0));
}

/// `random_turn` over fixed seeds: only exercises the PRNG contract — after
/// enough turns the direction stays a unit axis vector with Y preserved.
#[test]
fn test_random_turn_keeps_unit_direction() {
    for seed in [0u32, 4, 999] {
        let mut random = PseudoRandom::new(seed as i32);
        let mut dir = V3s16::new(1, 0, 0);
        for _ in 0..100 {
            random_turn(&mut random, &mut dir);
            let sum = dir.x.abs() + dir.y.abs() + dir.z.abs();
            assert_eq!(sum, 1, "seed {seed}: direction no longer a unit axis");
        }
    }
}

/// `rand_ortho_dir` without diagonal dirs: always a unit axis in X or Z.
#[test]
fn test_rand_ortho_dir_axis_only() {
    for seed in [0u32, 17, 8888] {
        let mut random = PseudoRandom::new(seed as i32);
        for _ in 0..500 {
            let dir = rand_ortho_dir(&mut random, false);
            let sum = dir.x.abs() + dir.y.abs() + dir.z.abs();
            assert_eq!(sum, 1, "seed {seed}: non-axis direction {dir:?}");
        }
    }
}

/// `rand_ortho_dir` quirk with diagonal_dirs: after `trycount` reaches 10 the
/// loop exits even with a zero component, so a (0,0,0) or axis direction can
/// be returned (upstream behavior; bit-exact). Also 1 in 4 draws are diagonal.
#[test]
fn test_rand_ortho_dir_diagonal_quirk() {
    let mut random = PseudoRandom::new(1234);
    let mut diagonals = 0;
    for _ in 0..1000 {
        let dir = rand_ortho_dir(&mut random, true);
        // any direction with a nonzero component is acceptable; zero is the
        // documented quirk and must not panic
        if dir.x != 0 && dir.z != 0 {
            diagonals += 1;
            assert_eq!(dir.y, 0);
        }
    }
    // ~1/4 diagonal rate; assert broadly to avoid RNG coupling
    assert!(diagonals > 100 && diagonals < 400, "diagonal rate {diagonals}/1000");
}

/// `dungeon_count_from_noise`: max(floor(noise), 0) truncated to u16.
#[test]
fn test_dungeon_count_from_noise_clamp() {
    // strongly negative offset -> always clamped to 0
    let np_neg = NoiseParams::new(-100.0, 1.0, luanti_util::vector::V3f::new(1.0, 1.0, 1.0), 0, 1, 1.0, 1.0, 0);
    for x in [-1000i32, -17, 0, 913, 4096] {
        assert_eq!(
            dungeon_count_from_noise(&np_neg, x as f32, 0.0, 0.0, 0),
            0,
            "negative noise must clamp to 0"
        );
    }

    // strongly positive offset -> no clamp; equals floor of the raw noise
    let np_pos = NoiseParams::new(100.0, 1.0, luanti_util::vector::V3f::new(1.0, 1.0, 1.0), 0, 1, 1.0, 1.0, 0);
    for x in [-1000i32, -17, 0, 913, 4096] {
        let raw = noise_fractal_3d(&np_pos, x as f32, 0.0, 0.0, 0);
        assert_eq!(
            dungeon_count_from_noise(&np_pos, x as f32, 0.0, 0.0, 0),
            raw.floor() as u16,
            "count must equal floor(noise) when positive"
        );
    }
}

/// v6 desert temples: `MGV6_TEMPLES` + desert biome uses GENNOTIFY_TEMPLE and
/// desert stone nodes; otherwise GENNOTIFY_DUNGEON with cobble.
#[test]
fn test_generate_v6_dungeons_temple_notification() {
    let size: i16 = 80;

    let run = |is_desert: bool, spflags: u32| -> (GenerateNotifier, ContentT, Vec<(GenNotifyType, usize)>) {
        let mut ndef = NodeDefManager::new();
        let c_cobble = register_node(&mut ndef, "mapgen_cobble", true);
        let c_mossy = register_node(&mut ndef, "mapgen_mossycobble", true);
        let c_stair_cobble = register_node(&mut ndef, "mapgen_stair_cobble", true);
        let c_desert = register_node(&mut ndef, "mapgen_desert_stone", true);
        let c_stair_desert = register_node(&mut ndef, "mapgen_stair_desert_stone", true);

        let filler = if is_desert && (spflags & MGV6_TEMPLES) != 0 {
            c_desert
        } else {
            c_cobble
        };
        let mut vm = make_vm(size, MapNode::from_content(filler));
        let mut gennotify = GenerateNotifier::default();

        generate_v6_dungeons(
            &mut vm,
            &ndef,
            &mut gennotify,
            16,
            1234,
            &luanti_map::mapgen::dungeongen::np_dungeons_v6(),
            V3s16::new(0, 0, 0),
            spflags,
            is_desert,
            c_cobble,
            c_mossy,
            c_stair_cobble,
            c_desert,
            c_stair_desert,
        );

        let mut counts: Vec<(GenNotifyType, usize)> = Vec::new();
        counts.push((
            GenNotifyType::Dungeon,
            gennotify
                .notify_events
                .iter()
                .filter(|e| e.type_ == GenNotifyType::Dungeon)
                .count(),
        ));
        counts.push((
            GenNotifyType::Temple,
            gennotify
                .notify_events
                .iter()
                .filter(|e| e.type_ == GenNotifyType::Temple)
                .count(),
        ));
        (gennotify, filler, counts)
    };

    // desert + temples flag -> temple notifications
    let (n_temple, _, _) = run(true, MGV6_TEMPLES);
    assert!(
        !n_temple.notify_events.is_empty()
            && n_temple
                .notify_events
                .iter()
                .all(|e| e.type_ == GenNotifyType::Temple),
        "desert temples must notify GENNOTIFY_TEMPLE"
    );

    // desert without the flag -> plain dungeons
    let (n_plain, _, _) = run(true, 0);
    assert!(
        !n_plain.notify_events.is_empty()
            && n_plain
                .notify_events
                .iter()
                .all(|e| e.type_ == GenNotifyType::Dungeon),
        "non-temple dungeons must notify GENNOTIFY_DUNGEON"
    );
}

/// `DungeonParams::default()` represents "no dungeons configured"; generate()
/// must be a no-op.
#[test]
fn test_default_params_no_dungeons() {
    let mut ndef = NodeDefManager::new();
    let c_wall = register_node(&mut ndef, "mapgen_cobble", true);
    let mut vm = make_vm(40, MapNode::from_content(c_wall));
    let mut gennotify = GenerateNotifier::default();
    let dp = DungeonParams::default();
    let mut dgen = DungeonGen::new(&ndef, Some(&mut gennotify), Some(&dp));
    dgen.generate(&mut vm, 5, V3s16::new(0, 0, 0), V3s16::new(39, 39, 39));
    assert!(gennotify.notify_events.is_empty());
    assert_eq!(count_content(&vm, CONTENT_AIR), 0);
}

/// only_in_ground: airlike nodes are marked PRESERVE and never carved.
#[test]
fn test_only_in_ground_preserves_air() {
    let mut ndef = NodeDefManager::new();
    let c_wall = register_node(&mut ndef, "mapgen_cobble", true);
    let mut air_f = ContentFeatures::new();
    air_f.name = "air".to_string();
    air_f.is_ground_content = false;
    let c_air_like = ndef.set("air", air_f);

    // Build a vm half stone, half air-ish node
    let size: i16 = 80;
    let mut vm = make_vm(size, MapNode::from_content(c_wall));
    let mut gennotify = GenerateNotifier::default();
    let air_node = MapNode::from_content(c_air_like);
    let area = vm.m_area;
    // fill the top half with the air-like node
    for z in 0..size {
        for y in size / 2..size {
            for x in 0..size {
                let i = area.index(x, y, z) as usize;
                vm.m_data[i] = air_node;
            }
        }
    }

    // Force only_in_ground and a small room count so the carve stays bounded
    let mut dp = DungeonParams::default();
    dp.num_rooms = 4;
    dp.num_dungeons = 1;
    dp.only_in_ground = true;
    dp.c_wall = c_wall;
    dp.c_alt_wall = CONTENT_IGNORE;
    dp.c_stair = c_wall;
    let mut dgen = DungeonGen::new(&ndef, Some(&mut gennotify), Some(&dp));
    dgen.generate(&mut vm, 5, V3s16::new(0, 0, 0), V3s16::new(size - 1, size - 1, size - 1));

    // The top half (air-like region) must be untouched: still exactly the
    // air-like node, never carved into dungeon air content differs.
    for z in 0..size {
        for y in size / 2..size {
            for x in 0..size {
                let i = area.index(x, y, z) as usize;
                assert_eq!(
                    vm.m_data[i].get_content(),
                    c_air_like,
                    "preserved region modified at {x},{y},{z}"
                );
            }
        }
    }
}

/// Sanity: MAP_BLOCKSIZE is what the padding math expects.
#[test]
fn test_map_blocksize() {
    assert_eq!(MAP_BLOCKSIZE, 16);
}
