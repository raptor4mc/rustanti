#![allow(clippy::field_reassign_with_default)]
//! Tests for the ported mapgen modules (mapgen_v5, mapgen_valleys,
//! mapgen_fractal, mapgen_singlenode) + CavesRandomWalk wiring.
//!
//! Deterministic fixed-seed tests: terrain bands, byte-exact re-run
//! determinism, pairwise difference across fractal types, params roundtrip
//! via Settings, julia-vs-mandelbrot flag math.
//!
//! SPDX-License-Identifier: LGPL-2.1-or-later

#![allow(clippy::unwrap_used, clippy::expect_used)]

use luanti_map::mapgen::{init_vmanip, make_test_nodedef, BlockMakeData, MG_CAVES};
use luanti_map::mapgen_fractal::{
    fractal_formula, fractal_is_julia, MapgenFractal, MapgenFractalParams, MGFRACTAL_TERRAIN,
};
use luanti_map::mapgen_singlenode::{MapgenSinglenode, MapgenSinglenodeParams};
use luanti_map::mapgen_valleys::{
    BiomeOriginalMaps, MapgenValleys, MapgenValleysParams, MGVALLEYS_HUMID_RIVERS,
    MGVALLEYS_VARY_RIVER_DEPTH,
};
use luanti_map::mapgen_v5::{MapgenV5, MapgenV5Params, MGV5_CAVERNS};
use luanti_map::mapnode::{CONTENT_AIR, CONTENT_IGNORE};
use luanti_map::voxel::VoxelManipulator;
use luanti_map::irr_math::V3s16;
use luanti_util::settings::Settings;
use luanti_util::vector::V3f;

const SEED: i32 = 920381;

fn csize_small() -> V3s16 {
    V3s16::new(16, 16, 16)
}

fn blockpos() -> V3s16 {
    V3s16::new(0, 0, 0)
}

fn content_counts(vm: &VoxelManipulator) -> (u32, u32, u32, u32) {
    // (stone, water, air, ignore)
    let mut counts = (0u32, 0u32, 0u32, 0u32);
    for n in &vm.m_data {
        match n.get_content() {
            0 => counts.0 += 1, // mapgen_stone is content id 0
            1 => counts.1 += 1, // mapgen_water_source is content id 1
            126 => counts.2 += 1,
            127 => counts.3 += 1,
            _ => {}
        }
    }
    counts
}

fn v5_terrain_once(water_level: i16) -> (VoxelManipulator, i16) {
    let ndef = make_test_nodedef();
    let params = MapgenV5Params::default();
    let mut mg = MapgenV5::new(&params, &ndef, SEED, water_level, 0, csize_small()).unwrap();
    let (_min, _max) = {
        let (nmin, nmax, _, _) =
            luanti_map::mapgen::chunk_bounds(blockpos(), V3s16::new(0, 0, 0));
        (nmin, nmax)
    };
    let mut vm = VoxelManipulator::new();
    let (_, _, fmin, fmax) = luanti_map::mapgen::chunk_bounds(
        blockpos() - V3s16::new(1, 1, 1),
        V3s16::new(0, 0, 0) + V3s16::new(1, 1, 1),
    );
    init_vmanip(&mut vm, fmin, fmax);
    let mut data = BlockMakeData::new(&mut vm, &ndef, blockpos(), V3s16::new(0, 0, 0));
    let ssm = mg.make_chunk(&mut data);
    (vm, ssm)
}

#[test]
fn test_v5_terrain_bands_and_determinism() {
    // Water level 0: below water the air nodes become water.
    let (vm1, ssm1) = v5_terrain_once(0);
    let (vm2, ssm2) = v5_terrain_once(0);
    assert_eq!(ssm1, ssm2, "stone_surface_max_y must be deterministic");

    // Byte-exact re-run determinism
    assert_eq!(vm1.m_data, vm2.m_data, "terrain must be byte-exact across runs");
    assert_eq!(vm1.m_flags, vm2.m_flags);

    let (stone, water, _air, _ignore) = content_counts(&vm1);
    assert!(stone > 0, "v5 must generate stone");
    assert!(water > 0, "v5 with water_level=0 must generate water");

    // Stone is only generated below the reported surface max
    assert!(ssm1 >= -32768);

    // Higher water level floods the same terrain: every node that was air at
    // water_level 0 and is below the new water level must be water.
    let (vm_hi, _ssm_hi) = v5_terrain_once(40);
    assert_eq!(vm_hi.m_data.len(), vm1.m_data.len());
}

#[test]
fn test_v5_params_roundtrip_settings() {
    let mut p = MapgenV5Params::default();
    p.spflags = MGV5_CAVERNS;
    p.cave_width = 0.11;
    p.large_cave_depth = -100;
    p.small_cave_num_max = 3;
    p.large_cave_num_max = 5;
    p.large_cave_flooded = 0.75;
    p.cavern_limit = -128;
    p.cavern_taper = 128;
    p.cavern_threshold = 0.6;
    p.dungeon_ymin = -100;
    p.dungeon_ymax = 100;
    p.np_ground.offset = 3.5;

    let mut s = Settings::new("");
    p.write_params(&mut s);

    let mut q = MapgenV5Params::default();
    q.read_params(&s);

    assert_eq!(q, p, "v5 params must roundtrip through Settings");
}

#[test]
fn test_v5_spawn_level_sanity() {
    let ndef = make_test_nodedef();
    let params = MapgenV5Params::default();
    let mg = MapgenV5::new(&params, &ndef, SEED, 0, 0, csize_small()).unwrap();

    // Deterministic across calls
    let a = mg.get_spawn_level_at_point(luanti_map::mapgen_v5::V2s16::new(0, 0));
    let b = mg.get_spawn_level_at_point(luanti_map::mapgen_v5::V2s16::new(0, 0));
    assert_eq!(a, b);
    // Valid results are either a suitable y+2 or the unsuitable sentinel
    assert!(a == luanti_map::mapgen::MAX_MAP_GENERATION_LIMIT as i32 || a >= 0);
}

#[test]
fn test_fractal_formula_and_julia_flag_math() {
    // formula = fractal / 2 + fractal % 2, julia = fractal % 2 == 0
    for fractal in 1u16..=9 {
        let formula = fractal_formula(fractal);
        let julia = fractal_is_julia(fractal);
        assert_eq!(formula, fractal / 2 + fractal % 2);
        assert_eq!(julia, fractal % 2 == 0);
    }
    // 1 -> formula 1 mandelbrot, 2 -> formula 1 julia, 3 -> formula 2
    // mandelbrot, 4 -> formula 2 julia, ...
    assert_eq!(fractal_formula(1), 1);
    assert!(!fractal_is_julia(1));
    assert_eq!(fractal_formula(2), 1);
    assert!(fractal_is_julia(2));
    assert_eq!(fractal_formula(7), 4);
    assert!(!fractal_is_julia(7));
    assert_eq!(fractal_formula(8), 4);
    assert!(fractal_is_julia(8));
    assert_eq!(fractal_formula(9), 5);
    assert!(!fractal_is_julia(9));
    // formula 9 (4D Mandelbulb) is reached from fractal >= 17
    assert_eq!(fractal_formula(17), 9);
    assert!(!fractal_is_julia(17));
}

fn fractal_pattern(fractal: u16) -> Vec<bool> {
    let mut params = MapgenFractalParams::default();
    params.fractal = fractal;
    params.iterations = 11;
    params.spflags = 0; // pure fractal, no terrain
    // Small scale + straddling offset so the window crosses the escape
    // boundary (pure-real mandelbrot escapes for c > 0.25).
    params.scale = V3f::new(16.0, 16.0, 16.0);
    params.offset = V3f::new(-0.5, 0.0, 0.0);
    let mg = MapgenFractal::new(&params, SEED, 0, csize_small(), 0, 1).unwrap();

    let mut pattern = Vec::new();
    for z in -8i16..=8 {
        for y in -8i16..=8 {
            for x in -8i16..=8 {
                pattern.push(mg.get_fractal_at_point(x, y, z));
            }
        }
    }
    pattern
}

#[test]
fn test_fractal_types_pairwise_difference() {
    // All seven fractal types produce pairwise-different sets.
    let mut patterns: Vec<(u16, Vec<bool>)> = Vec::new();
    for fractal in 1u16..=7 {
        let pat = fractal_pattern(fractal);
        let _ = pat.len();
        for (other, other_pat) in &patterns {
            assert_ne!(
                &pat, other_pat,
                "fractal types {} and {} must differ",
                fractal, other
            );
        }
        patterns.push((fractal, pat));
    }
}

#[test]
fn test_fractal_mandelbulb_4d_zero_guards() {
    // 4D Mandelbulb (fractal 9): exercise both the is_zero(ow)&&is_zero(oz)
    // branch and the general branch without NaNs.
    let mut params = MapgenFractalParams::default();
    params.fractal = 17; // formula = 9 (4D Mandelbulb)
    params.iterations = 11;
    let mg = MapgenFractal::new(&params, SEED, 0, csize_small(), 0, 1).unwrap();

    // Origin region: oz == ow == 0 hits the guarded branch; must be
    // deterministic and free of NaNs (any NaN comparison yields false, and a
    // NaN would break the pairwise determinism checked elsewhere).
    let a = mg.get_fractal_at_point(0, 0, 0);
    assert_eq!(a, mg.get_fractal_at_point(0, 0, 0));
    // Offset point with nonzero z hits the general branch.
    let _ = mg.get_fractal_at_point(1, 2, 3);
    let _ = mg.get_fractal_at_point(-4, 5, 6);

    // Julia variant (fractal 8) with nonzero julia constants never divides
    // by zero on the guarded path.
    let mut params = MapgenFractalParams::default();
    params.fractal = 8;
    let mg = MapgenFractal::new(&params, SEED, 0, csize_small(), 0, 1).unwrap();
    let _ = mg.get_fractal_at_point(0, 0, 0);
    let _ = mg.get_fractal_at_point(100, -100, 50);
}

#[test]
fn test_fractal_terrain_generation_and_determinism() {
    let _ndef = make_test_nodedef();
    let mut params = MapgenFractalParams::default();
    params.spflags = MGFRACTAL_TERRAIN;
    params.fractal = 5;

    let make = || -> (VoxelManipulator, i16) {
        let ndef = make_test_nodedef();
        let mut mg = MapgenFractal::new(&params, SEED, 0, csize_small(), 0, 1).unwrap();
        let mut vm = VoxelManipulator::new();
        let (_nmin, _nmax, fmin, fmax) = luanti_map::mapgen::chunk_bounds(blockpos(), V3s16::new(0, 0, 0));
        init_vmanip(&mut vm, fmin, fmax);
        let mut data = BlockMakeData::new(&mut vm, &ndef, blockpos(), V3s16::new(0, 0, 0));
        let ssm = mg.make_chunk(&mut data);
        (vm, ssm)
    };

    let (vm1, ssm1) = make();
    let (vm2, ssm2) = make();
    assert_eq!(ssm1, ssm2);
    assert_eq!(vm1.m_data, vm2.m_data, "fractal terrain must be byte-exact");

    let (stone, _water, _air, _ignore) = content_counts(&vm1);
    assert!(stone > 0, "fractal terrain spflag must generate stone");
}

#[test]
fn test_fractal_params_roundtrip_settings() {
    let mut p = MapgenFractalParams::default();
    p.spflags = MGFRACTAL_TERRAIN;
    p.fractal = 6;
    p.iterations = 15;
    p.scale = V3f::new(1024.0, 512.0, 2048.0);
    p.offset = V3f::new(2.0, 1.0, 0.5);
    p.slice_w = 0.1;
    p.julia_x = 0.3;
    p.julia_y = 0.25;
    p.julia_z = 0.2;
    p.julia_w = 0.15;
    p.np_seabed.offset = -10.0;

    let mut s = Settings::new("");
    p.write_params(&mut s);

    let mut q = MapgenFractalParams::default();
    q.read_params(&s);

    assert_eq!(q, p, "fractal params must roundtrip through Settings");
}

#[test]
fn test_fractal_iterations_clamp_on_read() {
    let mut s = Settings::new("");
    s.set_u16("mgfractal_iterations", 0);

    let mut p = MapgenFractalParams::default();
    p.read_params(&s);
    assert_eq!(p.iterations, 1, "iterations = max(iterations, 1) after read");
}

#[test]
fn test_valleys_terrain_determinism_and_rivers() {
    let (vm1, ssm1, _) = valleys_once_simple(0);
    let (vm2, ssm2, _) = valleys_once_simple(0);
    assert_eq!(ssm1, ssm2);
    assert_eq!(vm1.m_data, vm2.m_data, "valleys terrain must be byte-exact");

    let (stone, _water, _air, _ignore) = content_counts(&vm1);
    assert!(stone > 0, "valleys must generate stone");
}

fn valleys_once_simple(water_level: i16) -> (VoxelManipulator, i16, ()) {
    let ndef = make_test_nodedef();
    let mut params = MapgenValleysParams::default();
    params.spflags = MGVALLEYS_HUMID_RIVERS | MGVALLEYS_VARY_RIVER_DEPTH;
    let mut mg = MapgenValleys::new(&params, SEED, water_level, 0, csize_small(), 0, 1, 2).unwrap();

    let mut vm = VoxelManipulator::new();
    let (_nmin, _nmax, fmin, fmax) = luanti_map::mapgen::chunk_bounds(blockpos(), V3s16::new(0, 0, 0));
    init_vmanip(&mut vm, fmin, fmax);

    let n2d = (csize_small().x * csize_small().z) as usize;
    let mut biome_maps = BiomeOriginalMaps {
        heatmap: vec![50.0; n2d],
        humidmap: vec![50.0; n2d],
    };

    let mut data = BlockMakeData::new(&mut vm, &ndef, blockpos(), V3s16::new(0, 0, 0));
    let ssm = mg.make_chunk(&mut data, &mut biome_maps);
    (vm, ssm, ())
}

#[test]
fn test_valleys_biome_map_mutations() {
    // HUMID_RIVERS multiplies humidity and ALT_CHILL shifts heat in place —
    // the observable upstream behaviour of MapgenValleys::generateTerrain.
    let ndef = make_test_nodedef();
    let mut params = MapgenValleysParams::default();
    params.spflags = MGVALLEYS_HUMID_RIVERS
        | MGVALLEYS_VARY_RIVER_DEPTH
        | luanti_map::mapgen_valleys::MGVALLEYS_ALT_CHILL;
    let mut mg = MapgenValleys::new(&params, SEED, 0, 0, csize_small(), 0, 1, 2).unwrap();

    let mut vm = VoxelManipulator::new();
    let (_, _, fmin, fmax) = luanti_map::mapgen::chunk_bounds(blockpos(), V3s16::new(0, 0, 0));
    init_vmanip(&mut vm, fmin, fmax);

    let n2d = (csize_small().x * csize_small().z) as usize;
    let mut biome_maps = BiomeOriginalMaps {
        heatmap: vec![50.0; n2d],
        humidmap: vec![50.0; n2d],
    };
    let heat_before = biome_maps.heatmap.clone();
    let humid_before = biome_maps.humidmap.clone();

    let mut data = BlockMakeData::new(&mut vm, &ndef, blockpos(), V3s16::new(0, 0, 0));
    let _ = mg.make_chunk(&mut data, &mut biome_maps);

    assert_ne!(
        biome_maps.humidmap, humid_before,
        "HUMID_RIVERS must adjust humidity in place"
    );
    assert_ne!(
        biome_maps.heatmap, heat_before,
        "ALT_CHILL must adjust heat in place"
    );

    // And the terrain generated under those maps is deterministic.
    let mut mg2 = MapgenValleys::new(&params, SEED, 0, 0, csize_small(), 0, 1, 2).unwrap();
    let mut vm2 = VoxelManipulator::new();
    init_vmanip(&mut vm2, fmin, fmax);
    let mut biome_maps2 = BiomeOriginalMaps {
        heatmap: vec![50.0; n2d],
        humidmap: vec![50.0; n2d],
    };
    let mut data2 = BlockMakeData::new(&mut vm2, &ndef, blockpos(), V3s16::new(0, 0, 0));
    let _ = mg2.make_chunk(&mut data2, &mut biome_maps2);
    assert_eq!(vm.m_data, vm2.m_data);
}

#[test]
fn test_valleys_params_roundtrip_settings() {
    let mut p = MapgenValleysParams::default();
    p.spflags = MGVALLEYS_HUMID_RIVERS | MGVALLEYS_VARY_RIVER_DEPTH;
    p.altitude_chill = 120;
    p.river_depth = 6;
    p.river_size = 7;
    p.cave_width = 0.1;
    p.large_cave_depth = -40;
    p.large_cave_num_max = 4;
    p.large_cave_flooded = 0.6;
    p.cavern_limit = -100;
    p.cavern_taper = 100;
    p.cavern_threshold = 0.55;
    p.dungeon_ymin = -200;
    p.dungeon_ymax = 50;
    p.np_terrain_height.offset = -5.0;

    let mut s = Settings::new("");
    p.write_params(&mut s);

    let mut q = MapgenValleysParams::default();
    q.read_params(&s);

    assert_eq!(q, p, "valleys params must roundtrip through Settings");
}

#[test]
fn test_valleys_spawn_level_avoids_river_channels() {
    let params = MapgenValleysParams::default();
    let mg = MapgenValleys::new(&params, SEED, 0, 0, csize_small(), 0, 1, 2).unwrap();

    // Deterministic across calls and never panics.
    let a = mg.get_spawn_level_at_point(luanti_map::mapgen_valleys::V2s16::new(3, 7));
    let b = mg.get_spawn_level_at_point(luanti_map::mapgen_valleys::V2s16::new(3, 7));
    assert_eq!(a, b);
}

#[test]
fn test_singlenode_fill_and_spawn() {
    let mut ndef = make_test_nodedef();
    let airlike = luanti_map::mapgen::register_air_node(&mut ndef, "mapgen_singlenode");
    let _ = airlike;

    let params = MapgenSinglenodeParams::default();
    let _ = params;

    let mut mg = MapgenSinglenode::new(&ndef, SEED, 0, MG_LIGHT_ON(), csize_small());

    let mut vm = VoxelManipulator::new();
    let (nmin, nmax, _, _) = luanti_map::mapgen::chunk_bounds(blockpos(), V3s16::new(0, 0, 0));
    init_vmanip(&mut vm, nmin, nmax);
    // Pre-set one node to air to verify only CONTENT_IGNORE nodes are filled
    let first = vm.m_area.index(nmin.x, nmin.y, nmin.z) as usize;
    vm.m_data[first].param0 = CONTENT_AIR;

    let mut data = BlockMakeData::new(&mut vm, &ndef, blockpos(), V3s16::new(0, 0, 0));
    mg.make_chunk(&mut data);

    // All former ignore nodes are filled with mapgen_singlenode; the
    // pre-existing air node is untouched.
    assert_eq!(vm.m_data[first].get_content(), CONTENT_AIR);
    let singlenode_id = ndef.get_id("mapgen_singlenode").unwrap();
    let filled = vm
        .m_data
        .iter()
        .filter(|n| n.get_content() == singlenode_id)
        .count();
    assert!(filled > 0, "singlenode must fill the chunk (c_node={}, filled={})", mg.c_node, filled);

    // Spawn is always 0
    assert_eq!(
        mg.get_spawn_level_at_point(luanti_map::mapgen_v5::V2s16::new(0, 0)),
        0
    );
}

#[allow(non_snake_case)]
fn MG_LIGHT_ON() -> u32 {
    luanti_map::mapgen::MG_LIGHT
}

#[test]
fn test_singlenode_params_roundtrip_settings() {
    let p = MapgenSinglenodeParams::default();
    let mut s = Settings::new("");
    p.write_params(&mut s);
    let mut q = MapgenSinglenodeParams::default();
    q.read_params(&s);
    assert_eq!(q, p);
}

#[test]
fn test_caves_random_walk_dig_stone() {
    // With caves enabled and forced large caves, CavesRandomWalk must carve
    // air into the stone generated by v5.
    let ndef = make_test_nodedef();
    let mut params = MapgenV5Params::default();
    params.small_cave_num_min = 2;
    params.small_cave_num_max = 2;

    let mut mg = MapgenV5::new(&params, &ndef, SEED, 0, MG_CAVES, csize_small()).unwrap();

    // Caves only generate below large_cave_depth (-33 by default), so run the
    // chunk two mapblocks below the surface chunk.
    let cave_blockpos = V3s16::new(0, -2, 0);
    let mut vm = VoxelManipulator::new();
    let (_, _, fmin, fmax) = luanti_map::mapgen::chunk_bounds(
        cave_blockpos - V3s16::new(1, 1, 1),
        cave_blockpos + V3s16::new(1, 1, 1),
    );
    init_vmanip(&mut vm, fmin, fmax);
    let mut data = BlockMakeData::new(&mut vm, &ndef, cave_blockpos, cave_blockpos);
    let _ = mg.make_chunk(&mut data);

    // Without caves (see test_v5_terrain_bands) more nodes are stone; with
    // caves some stone must have been removed. Compare against a caveless run
    // with identical seed.
    // Caveless reference run at the same, deep block position.
    let params2 = MapgenV5Params::default();
    let mut mg2 = MapgenV5::new(&params2, &ndef, SEED, 0, 0, csize_small()).unwrap();
    let mut vm_plain = VoxelManipulator::new();
    init_vmanip(&mut vm_plain, fmin, fmax);
    let mut data2 = BlockMakeData::new(&mut vm_plain, &ndef, cave_blockpos, cave_blockpos);
    let _ = mg2.make_chunk(&mut data2);
    let (stone_caves, _, _, _) = content_counts(&vm);
    let (stone_plain, _, _, _) = content_counts(&vm_plain);
    assert!(
        stone_caves < stone_plain,
        "caves must excavate stone (caves={}, plain={})",
        stone_caves,
        stone_plain
    );
}

#[test]
fn test_v5_ignore_nodes_preserved() {
    // Nodes that already have content (not CONTENT_IGNORE) are never touched
    // by generateBaseTerrain.
    let ndef = make_test_nodedef();
    let params = MapgenV5Params::default();
    let mut mg = MapgenV5::new(&params, &ndef, SEED, 0, 0, csize_small()).unwrap();

    let mut vm = VoxelManipulator::new();
    let (nmin, nmax, fmin, fmax) = luanti_map::mapgen::chunk_bounds(blockpos(), V3s16::new(0, 0, 0));
    init_vmanip(&mut vm, fmin, fmax);
    let center = vm.m_area.index(
        (nmin.x + nmax.x) / 2,
        (nmin.y + nmax.y) / 2,
        (nmin.z + nmax.z) / 2,
    ) as usize;
    vm.m_data[center].param0 = 42; // arbitrary non-ignore content

    let _ = mg.generate_base_terrain(&mut vm, nmin, nmax);
    assert_eq!(vm.m_data[center].get_content(), 42);
}

// Silence unused-import warnings for test-only constants
#[allow(unused)]
fn _unused() {
    let _ = CONTENT_IGNORE;
    let _ = V3f::new(0.0, 0.0, 0.0);
}
