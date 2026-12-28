#![allow(clippy::field_reassign_with_default)]
// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2010-2013 kwolekr, Ryan Kwolek <kwolekr@minetest.net>
// Copyright (C) 2010-2013 celeron55, Perttu Ahola <celeron55@gmail.com>
//
// Port of the relevant parts of src/unittest/test_mapgen.cpp
// (testMapgenEdges) and src/unittest/test_map_settings_manager.cpp
// (testMapSettingsManager, testMapMetaSaveLoad, testMapMetaFailures,
// testChunks), plus fixed-seed determinism tests for the caves, trees and V6
// parameter code.
//
// Upstream notes: there are no test_cavegen.cpp/test_treegen.cpp upstream.
// The BiomeGen part of test_mapgen.cpp is omitted (no biome system in this
// wave). The V5-specific noise assertions of testMapSettingsManager are
// checked through MapSettingsManager::get_noise_params (the same layer-
// precedence path that feeds the virtual readParams), because MapgenV5Params
// belongs to the V7 wave's modules.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use luanti_map::caves_randomwalk::{CavesRandomWalk, CavesV6};
use luanti_map::irr_math::V3s16;
use luanti_map::map_settings_manager::MapSettingsManager;
use luanti_map::mapblock::MAX_MAP_GENERATION_LIMIT;
use luanti_map::mapgen_base::{
    get_containing_chunk, get_mapgen_edges, MapgenParams, MapgenType, MG_CAVES, MG_DUNGEONS,
    MG_LIGHT,
};
use luanti_map::mapgen_v6::{
    get_have_apple_tree, get_tree_amount, MapgenV6Params, MGV6_FREQ_SNOW,
};
use luanti_map::mapnode::{MapNode, CONTENT_AIR};
use luanti_map::nodedef::NodeDefManager;
use luanti_map::voxel::{VoxelArea, VoxelManipulator, VOXELFLAG_NO_DATA};
use luanti_util::noise::{NoiseParams, PseudoRandom, NOISE_FLAG_EASED};
use luanti_util::numeric::MAP_BLOCKSIZE;
use luanti_util::settings::{Settings, SettingsLayer};
use luanti_util::vector::{V2s16, V3f};

/* testMapgenEdges (upstream 1:1) */
#[test]
fn test_mapgen_edges() {
    let (emin, emax) = get_mapgen_edges(31007, V3s16::new(5, 5, 5));
    assert_eq!(emin, V3s16::new(-30912, -30912, -30912));
    assert_eq!(emax, V3s16::new(30927, 30927, 30927));

    let (emin, emax) = get_mapgen_edges(502 * MAP_BLOCKSIZE, V3s16::new(1, 2, 1));
    assert_eq!(emin, V3s16::new(-8016, -8016, -8016));
    assert_eq!(emax, V3s16::new(8031, 8015, 8031));
}

/* testChunks (upstream 1:1) */
#[test]
fn test_chunks() {
    let get = |x| get_containing_chunk(x, V3s16::new(5, 5, 5));
    // origin chunk goes from (-2, -2, -2) -> (3, 3, 3) excl
    assert_eq!(get(V3s16::new(-2, -2, -2)), V3s16::new(-2, -2, -2));
    assert_eq!(get(V3s16::new(0, 0, 0)), V3s16::new(-2, -2, -2));
    assert_eq!(get(V3s16::new(1, 1, 1)), V3s16::new(-2, -2, -2));
    assert_eq!(get(V3s16::new(2, 2, 2)), V3s16::new(-2, -2, -2));
    assert_eq!(get(V3s16::new(2, 3, 2)), V3s16::new(-2, 3, -2));
    assert_eq!(get(V3s16::new(0, -3, 0)), V3s16::new(-2, -7, -2));

    let get = |x| get_containing_chunk(x, V3s16::new(5, 2, 5));
    assert_eq!(get(V3s16::new(0, 0, 0)), V3s16::new(-2, -1, -2));
    assert_eq!(get(V3s16::new(0, 1, 0)), V3s16::new(-2, 1, -2));
    assert_eq!(get(V3s16::new(3, 3, 3)), V3s16::new(3, 3, 3));

    let get = |x| get_containing_chunk(x, V3s16::new(1, 1, 1));
    assert_eq!(get(V3s16::new(1, 2, 3)), V3s16::new(1, 2, 3));
    assert_eq!(get(V3s16::new(-3, -2, -1)), V3s16::new(-3, -2, -1));
}

/* Flags round-trip through the settings pipeline */
#[test]
fn test_mapgen_params_flags_roundtrip() {
    let mut params = MapgenParams::default();
    params.flags = MG_LIGHT;
    params.spflags = MG_DUNGEONS;
    params.seed = 0x1234_5678_9abc_def0;

    let mut settings = Settings::new("");
    params.write_params(&mut settings);

    assert_eq!(settings.get("mg_flags").unwrap(), "light");
    assert_eq!(settings.get_u64("seed").unwrap(), params.seed);

    let mut params2 = MapgenParams::default();
    params2.read_params(&settings);
    assert_eq!(params2.flags, params.flags);
    assert_eq!(params2.seed, params.seed);
    assert_eq!(params2.mgtype, MapgenType::V7);
}

/* ---- TestMapSettingsManager ---- */

struct V5HooksStub;
impl luanti_map::map_settings_manager::MapgenParamsHooks for V5HooksStub {
    fn read_params(&self, _params: &mut MapgenParams, _settings: &Settings) {}
    fn write_params(&self, _params: &MapgenParams, _settings: &mut Settings) {}
}

/// Register a params-only factory entry (empty hooks), for mapgens whose
/// params round-trip purely through the base class (e.g. v7 in tests).
fn register_base_only(mgtype: luanti_map::mapgen_base::MapgenType) {
    use luanti_map::map_settings_manager::{with_global_factory, MapgenParamsHooks};
    struct BaseOnlyHooks;
    impl MapgenParamsHooks for BaseOnlyHooks {
        fn read_params(&self, _params: &mut luanti_map::mapgen_base::MapgenParams, _settings: &luanti_util::settings::Settings) {}
        fn write_params(&self, _params: &luanti_map::mapgen_base::MapgenParams, _settings: &mut luanti_util::settings::Settings) {}
    }
    let creator: luanti_map::map_settings_manager::ParamsCreatorFn = match mgtype {
        luanti_map::mapgen_base::MapgenType::V7 => {
            || Some(luanti_map::mapgen_base::MapgenParams { mgtype: luanti_map::mapgen_base::MapgenType::V7, ..luanti_map::mapgen_base::MapgenParams::default() })
        }
        _ => || Some(luanti_map::mapgen_base::MapgenParams::default()),
    };
    with_global_factory(|f| f.register(mgtype, creator, &BaseOnlyHooks));
}

fn register_v5() {
    luanti_map::map_settings_manager::with_global_factory(|f| {
        f.register(
            MapgenType::V5,
            || Some(MapgenParams { mgtype: MapgenType::V5, ..MapgenParams::default() }),
            &V5HooksStub,
        );
    });
}

fn global_settings() -> luanti_util::settings::SharedSettings {
    Settings::get_layer(SettingsLayer::Global)
        .unwrap_or_else(|| Settings::create_layer(SettingsLayer::Global, ""))
}

fn make_user_config() {
    let conf = global_settings();
    let mut conf = conf.borrow_mut();
    conf.set("mg_name", "v7");
    conf.set("seed", "5678");
    conf.set("water_level", "20");
    conf.set("mgv5_np_factor", "0, 12,  (500, 250, 500), 920382, 5, 0.45, 3.0");
    conf.set("mgv5_np_height", "0, 15, (500, 250, 500), 841746,  5, 0.5,  3.0");
    conf.set("mgv5_np_filler_depth", "20, 1, (150, 150, 150), 261, 4, 0.7,  1.0");
    conf.set("mgv5_np_ground", "-43, 40, (80,  80,  80),  983240, 4, 0.55, 2.0");
}

fn make_meta_file(make_corrupt: bool, tag: &str) -> std::path::PathBuf {
    let metafile = std::env::temp_dir().join(format!(
        "mt_test_map_meta_{}_{tag}",
        std::process::id()
    ));

    let mut contents = String::from(
        "mg_name = v5\n\
         seed = 1234\n\
         mg_flags = light\n\
         mgv5_np_filler_depth = 20, 1, (150, 150, 150), 261, 4, 0.7,  1.0\n\
         mgv5_np_height = 20, 10, (250, 250, 250), 84174,  4, 0.5,  1.0\n",
    );
    if !make_corrupt {
        contents.push_str("[end_of_params]\n");
    }
    std::fs::write(&metafile, contents).unwrap();
    metafile
}

fn check_noise_params(np1: &NoiseParams, np2: &NoiseParams) {
    assert_eq!(np1.offset, np2.offset);
    assert_eq!(np1.scale, np2.scale);
    assert_eq!(np1.spread, np2.spread);
    assert_eq!(np1.seed, np2.seed);
    assert_eq!(np1.octaves, np2.octaves);
    assert_eq!(np1.persist, np2.persist);
    assert_eq!(np1.lacunarity, np2.lacunarity);
    assert_eq!(np1.flags, np2.flags);
}

/* testMapSettingsManager (upstream, adapted as documented above) */
#[test]
fn test_map_settings_manager() {
    register_v5();
    make_user_config();

    let test_mapmeta_path = make_meta_file(false, "main");
    let global = global_settings();

    let mut mgr = MapSettingsManager::new(test_mapmeta_path.to_str().unwrap(), Some(&global.borrow()));

    assert_eq!(mgr.get_map_setting("mg_name").unwrap(), "v7");

    // Pretend we're initializing the ServerMap
    assert!(mgr.load_map_meta());

    // Pretend some scripts are requesting mapgen params
    assert_eq!(mgr.get_map_setting("mg_name").unwrap(), "v5");
    assert_eq!(mgr.get_map_setting("seed").unwrap(), "1234");
    assert_eq!(mgr.get_map_setting("water_level").unwrap(), "20");

    // Pretend we have some mapgen settings configured from the scripting
    assert!(mgr.set_map_setting("water_level", "15", false));
    assert!(mgr.set_map_setting("seed", "02468", false));
    assert!(mgr.set_map_setting("mg_flags", "nolight", true));

    let script_np_filler_depth = NoiseParams::new(0.0, 100.0, V3f::new(200.0, 100.0, 200.0), 261, 4, 0.7, 2.0, 0);
    let script_np_factor = NoiseParams::new(0.0, 100.0, V3f::new(50.0, 50.0, 50.0), 920381, 3, 0.45, 2.0, 0);
    let script_np_height = NoiseParams::new(0.0, 100.0, V3f::new(450.0, 450.0, 450.0), 84174, 4, 0.5, 2.0, 0);
    let meta_np_height = NoiseParams::new(20.0, 10.0, V3f::new(250.0, 250.0, 250.0), 84174, 4, 0.5, 1.0, 0);
    let user_np_ground = NoiseParams::new(-43.0, 40.0, V3f::new(80.0, 80.0, 80.0), 983240, 4, 0.55, 2.0, NOISE_FLAG_EASED);

    assert!(mgr.set_map_setting_noise_params("mgv5_np_filler_depth", &script_np_filler_depth, true));
    assert!(mgr.set_map_setting_noise_params("mgv5_np_height", &script_np_height, false));
    assert!(mgr.set_map_setting_noise_params("mgv5_np_factor", &script_np_factor, false));

    {
        let mut dummy = NoiseParams::default();
        assert!(mgr.get_noise_params("mgv5_np_factor", &mut dummy));
        check_noise_params(&dummy, &script_np_factor);
    }

    // The settings manager MUST leave user settings alone
    assert!(mgr.set_map_setting("testname", "1", false));
    assert!(mgr.set_map_setting("testname", "1", true));
    assert!(!global.borrow().exists("testname"));

    // Now make our Params and see if the base values are correctly sourced
    let params = mgr.make_mapgen_params().cloned().unwrap();
    assert_eq!(params.mgtype, MapgenType::V5);
    assert_eq!(params.chunksize, V3s16::new(5, 5, 5));
    assert_eq!(params.water_level, 15);
    assert_eq!(params.seed, 1234);
    assert_eq!(params.flags & MG_LIGHT, 0);

    // The V5 noise params must be sourced from the correct layers
    // (meta overrides scripts for np_height; script overrides meta for the
    // other two; user config provides np_ground).
    let mut np = NoiseParams::default();
    assert!(mgr.get_noise_params("mgv5_np_filler_depth", &mut np));
    check_noise_params(&np, &script_np_filler_depth);
    assert!(mgr.get_noise_params("mgv5_np_factor", &mut np));
    check_noise_params(&np, &script_np_factor);
    assert!(mgr.get_noise_params("mgv5_np_height", &mut np));
    check_noise_params(&np, &meta_np_height);
    // Upstream: MapgenV5Params::np_ground starts with NOISE_FLAG_EASED; the
    // value-string parse only overrides the 8 numeric fields, so flags survive.
    np = NoiseParams::new(0.0, 40.0, V3f::new(80.0, 80.0, 80.0), 983240, 4, 0.55, 2.0, NOISE_FLAG_EASED);
    assert!(mgr.get_noise_params("mgv5_np_ground", &mut np));
    check_noise_params(&np, &user_np_ground);

    assert!(!mgr.set_map_setting("foobar", "25", false));

    // Pretend the ServerMap is shutting down
    assert!(mgr.save_map_meta());

    // Make sure our interface expectations are met
    assert!(mgr.mapgen_params.is_some());
    let params2 = mgr.make_mapgen_params().cloned().unwrap();
    assert_eq!(params2.seed, params.seed);
}

/* testMapMetaSaveLoad (upstream 1:1) */
#[test]
fn test_map_meta_save_load() {
    register_base_only(luanti_map::mapgen_base::MapgenType::V7);
    let path = std::env::temp_dir().join(format!(
        "mt_test_map_meta_dir_{}/map_meta.txt",
        std::process::id()
    ));

    make_user_config();
    let global = global_settings();

    // Create a set of mapgen params and save them to map meta
    {
        global.borrow_mut().set("seed", "12345");
        global.borrow_mut().set("water_level", "5");
        let mut mgr = MapSettingsManager::new(path.to_str().unwrap(), Some(&global.borrow()));
        let params = mgr.make_mapgen_params().cloned().unwrap();
        assert_eq!(params.seed, 12345);
        assert_eq!(params.water_level, 5);
        assert!(mgr.save_map_meta());
    }

    // Now try loading the map meta to mapgen params
    {
        global.borrow_mut().set("seed", "67890");
        global.borrow_mut().set("water_level", "32");
        let mut mgr = MapSettingsManager::new(path.to_str().unwrap(), Some(&global.borrow()));
        assert!(mgr.load_map_meta());
        let params = mgr.make_mapgen_params().cloned().unwrap();
        assert_eq!(params.seed, 12345);
        assert_eq!(params.water_level, 5);
    }
}

/* testMapMetaFailures (upstream 1:1) */
#[test]
fn test_map_meta_failures() {
    // Check to see if it'll fail on a non-existent map meta file
    {
        let path = std::env::temp_dir().join("woobawooba/fgdfg/map_meta.txt");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
        assert!(!path.exists());
        let mut mgr = MapSettingsManager::new(path.to_str().unwrap(), None);
        assert!(!mgr.load_map_meta());
    }

    // Check to see if it'll fail on a corrupt map meta file
    {
        let path = make_meta_file(true, "corrupt");
        assert!(path.exists());
        let mut mgr = MapSettingsManager::new(path.to_str().unwrap(), None);
        assert!(!mgr.load_map_meta());
    }
}

/* ---- Fixed-seed determinism tests ---- */

fn test_ndef() -> &'static NodeDefManager {
    static NDEF: std::sync::OnceLock<&'static NodeDefManager> = std::sync::OnceLock::new();
    NDEF.get_or_init(|| {
        // In the real game, mapgen_stone comes from the scripting layer with
        // is_ground_content=true; the caves only carve such nodes, so register it.
        let mut ndef = NodeDefManager::default();
        let mut f = luanti_map::nodedef::ContentFeatures::new();
        f.name = "mapgen_stone".to_string();
        f.is_ground_content = true;
        ndef.set("mapgen_stone", f);
        Box::leak(Box::new(ndef))
    })
}

/// The content id of the registered stone in `test_ndef`.
fn test_stone() -> u16 {
    test_ndef().get_id("mapgen_stone").expect("stone registered")
}

fn make_vmanip(nmin: V3s16, nmax: V3s16) -> VoxelManipulator {
    let mut vm = VoxelManipulator::new();
    let a = VoxelArea::new(nmin, nmax);
    vm.add_area(a);
    for i in 0..vm.m_data.len() {
        vm.m_data[i] = MapNode::from_content(test_stone());
        vm.m_flags[i] &= !VOXELFLAG_NO_DATA;
    }
    vm
}

fn content_snapshot(vm: &VoxelManipulator) -> Vec<u16> {
    vm.m_data.iter().map(|n| n.get_content()).collect()
}

#[test]
fn test_caves_randomwalk_deterministic() {
    let ndef = test_ndef();
    let nmin = V3s16::new(-32, -32, -32);
    let nmax = V3s16::new(31, 31, 31);

    // Flat surface at y=40 so the cave is not "above ground"
    let hm = vec![40i16; 64 * 64];
    let run = || {
        let mut vm = make_vmanip(nmin, nmax);
        let mut cave =
            CavesRandomWalk::new(ndef, None, 92743, 1, CONTENT_AIR, CONTENT_AIR, 0.0, None);
        let mut ps = PseudoRandom::new(3245);
        cave.make_cave(&mut vm, nmin, nmax, &mut ps, false, 40, Some(&hm));
        content_snapshot(&vm)
    };

    let a = run();
    let b = run();
    assert_eq!(a, b);
    // The cave must actually have carved something
    assert!(a.contains(&CONTENT_AIR));
}

#[test]
fn test_caves_v6_deterministic() {
    let ndef = test_ndef();
    let nmin = V3s16::new(-32, -32, -32);
    let nmax = V3s16::new(31, 31, 31);

    let run = || {
        let mut vm = make_vmanip(nmin, nmax);
        let hm = vec![40i16; 64 * 64];
        let mut cave = CavesV6::new(ndef, None, 1, CONTENT_AIR, CONTENT_AIR);
        let mut ps = PseudoRandom::new(3245);
        let mut ps2 = PseudoRandom::new(92743);
        cave.make_cave(&mut vm, nmin, nmax, &mut ps, &mut ps2, false, 40, Some(&hm));
        content_snapshot(&vm)
    };

    let a = run();
    let b = run();
    assert_eq!(a, b);
    assert!(a.contains(&CONTENT_AIR));
}

#[test]
fn test_different_seeds_differ() {
    let ndef = test_ndef();
    let nmin = V3s16::new(-32, -32, -32);
    let nmax = V3s16::new(31, 31, 31);

    let hm = vec![40i16; 64 * 64];
    let run = |seed: i32| {
        let mut vm = make_vmanip(nmin, nmax);
        let mut cave =
            CavesRandomWalk::new(ndef, None, seed, 1, CONTENT_AIR, CONTENT_AIR, 0.0, None);
        // All cave randomness flows through the PseudoRandom, so a
        // different seed means a different ps seed (mirrors makeChunk).
        let mut ps = PseudoRandom::new(seed * 1000 + 3245);
        cave.make_cave(&mut vm, nmin, nmax, &mut ps, false, 40, Some(&hm));
        content_snapshot(&vm)
    };

    assert_ne!(run(1), run(2));
}

#[test]
fn test_treegen_deterministic() {
    let ndef = test_ndef();
    let nmin = V3s16::new(-16, 0, -16);
    let nmax = V3s16::new(15, 31, 15);

    let run = |seed: i32| {
        let mut vmanip = luanti_map::mapgen_base::MmVManip::new();
        vmanip.vm.add_area(VoxelArea::new(nmin, nmax));
        luanti_map::treegen::make_tree(&mut vmanip, V3s16::new(0, 8, 0), true, ndef, seed);
        vmanip
            .vm
            .m_data
            .iter()
            .enumerate()
            .map(|(i, n)| (i as u32, n.get_content()))
            .collect::<Vec<_>>()
    };

    let a = run(4321);
    let b = run(4321);
    assert_eq!(a, b);
    assert_ne!(a, run(4322));
    // The tree must place trunks
    let tree = MapNode::from_content(ndef.get_id_or_ignore("mapgen_tree")).get_content();
    assert!(a.iter().any(|&(_, c)| c == tree));
}

/* V6 helpers: exact quirk behavior over seeds */
#[test]
fn test_v6_tree_amount_and_apple_band() {
    let np_trees = NoiseParams::new(0.0, 1.0, V3f::new(250.0, 250.0, 250.0), 84211, 2, 0.45, 2.0, 0);
    let np_apple = NoiseParams::new(0.0, 1.0, V3f::new(100.0, 100.0, 100.0), 342902, 3, 0.45, 2.0, 0);

    // zeroval quirk: some seeds yield no trees at all
    let any_zero = (0..200).any(|i| get_tree_amount(V2s16::new(i * 7, i * 13), 777, &np_trees) == 0.0);
    assert!(any_zero);
    // deterministic over fixed seed
    assert_eq!(
        get_tree_amount(V2s16::new(123, -456), 777, &np_trees),
        get_tree_amount(V2s16::new(123, -456), 777, &np_trees)
    );
    // apple band: > 0.2 threshold is deterministic
    assert_eq!(
        get_have_apple_tree(V2s16::new(12, 34), 999, &np_apple),
        get_have_apple_tree(V2s16::new(12, 34), 999, &np_apple)
    );
}

#[test]
fn test_v6_params_roundtrip() {
    let params = MapgenV6Params::from_base(&MapgenParams {
        mgtype: MapgenType::V6,
        seed: 0xdead_beef,
        flags: MG_CAVES | MG_DUNGEONS | MG_LIGHT,
        ..MapgenParams::default()
    });
    assert_eq!(params.base.mgtype, MapgenType::V6);
    assert_eq!(params.base.flags, MG_CAVES | MG_DUNGEONS | MG_LIGHT);

    // Upstream pipeline (writeMapgenParams): base params first, then the
    // virtual V6 override (which does not repeat the base fields).
    let mut settings = Settings::new("");
    params.base.write_params(&mut settings);
    params.write_params(&mut settings);
    let mut params2 = MapgenV6Params::from_base(&MapgenParams::default());
    params2.base.read_params(&settings);
    params2.read_params(&settings);
    assert_eq!(settings.get_u64("seed").unwrap(), 0xdead_beef);
    assert_eq!(params2.base.spflags, params.base.spflags);
    // MGV6_FREQ_SNOW and friends must be preserved (compile-time constants)
    assert_eq!(MGV6_FREQ_SNOW, -0.4f32);
    let _ = MAX_MAP_GENERATION_LIMIT;
}

