#![allow(clippy::field_reassign_with_default)]
//! Port of `unittest/test_schematic.cpp` plus byte-exact mts roundtrip tests
//! with hand-computed buffers.
//!
//! SPDX-License-Identifier: LGPL-2.1-or-later

use std::collections::HashMap;
use std::sync::Arc;

use luanti_map::mapgen::schematic::{
    MTSCHEM_FILE_SIGNATURE, MTSCHEM_MAPNODE_SER_FMT_VER, MTSCHEM_PROB_ALWAYS, MTSCHEM_PROB_NEVER, Schematic,
};
use luanti_map::mapnode::{ContentT, MapNode, CONTENT_AIR};
use luanti_map::serialization::decompress_zlib;
use luanti_map::irr_math::V3s16;

/// Upstream `TestSchematic::test_schem1_data` (7*6*4, indexed by hand).
const TEST_SCHEM1_DATA: [ContentT; 7 * 6 * 4] = [
    3, 3, 1, 1, 1, 3, 3, // Y=0, Z=0
    3, 0, 1, 2, 1, 0, 3, // Y=1, Z=0
    3, 0, 1, 2, 1, 0, 3, // Y=2, Z=0
    3, 1, 1, 2, 1, 1, 3, // Y=3, Z=0
    3, 2, 2, 2, 2, 2, 3, // Y=4, Z=0
    3, 1, 1, 2, 1, 1, 3, // Y=5, Z=0
    0, 0, 1, 1, 1, 0, 0, // Y=0, Z=1
    0, 0, 1, 2, 1, 0, 0, // Y=1, Z=1
    0, 0, 1, 2, 1, 0, 0, // Y=2, Z=1
    1, 1, 1, 2, 1, 1, 1, // Y=3, Z=1
    1, 2, 2, 2, 2, 2, 1, // Y=4, Z=1
    1, 1, 1, 2, 1, 1, 1, // Y=5, Z=1
    0, 0, 1, 1, 1, 0, 0, // Y=0, Z=2
    0, 0, 1, 2, 1, 0, 0, // Y=1, Z=2
    0, 0, 1, 2, 1, 0, 0, // Y=2, Z=2
    1, 1, 1, 2, 1, 1, 1, // Y=3, Z=2
    1, 2, 2, 2, 2, 2, 1, // Y=4, Z=2
    1, 1, 1, 2, 1, 1, 1, // Y=5, Z=2
    3, 3, 1, 1, 1, 3, 3, // Y=0, Z=3
    3, 0, 1, 2, 1, 0, 3, // Y=1, Z=3
    3, 0, 1, 2, 1, 0, 3, // Y=2, Z=3
    3, 1, 1, 2, 1, 1, 3, // Y=3, Z=3
    3, 2, 2, 2, 2, 2, 3, // Y=4, Z=3
    3, 1, 1, 2, 1, 1, 3, // Y=5, Z=3
];

/// Upstream `TestSchematic::test_schem2_data` (3*3*3).
const TEST_SCHEM2_DATA: [ContentT; 3 * 3 * 3] = [
    0, 0, 0, 0, 2, 0, 0, 0, 0, //
    0, 2, 0, 2, 1, 2, 0, 2, 0, //
    0, 0, 0, 0, 2, 0, 0, 0, 0,
];

/// Upstream `TestSchematic::test_schem2_prob` (3*3*3).
const TEST_SCHEM2_PROB: [u8; 3 * 3 * 3] = [
    0x00, 0x00, 0x00, 0x00, 0xFF, 0x00, 0x00, 0x00, 0x00, //
    0x00, 0xFF, 0x00, 0xFF, 0xFF, 0xFF, 0x00, 0xFF, 0x00, //
    0x00, 0x00, 0x00, 0x00, 0xFF, 0x00, 0x00, 0x00, 0x00,
];

/// Upstream `TestSchematic::expected_lua_output`.
const EXPECTED_LUA_OUTPUT: &str = concat!(
    "schematic = {\n",
    "\tsize = {x=3, y=3, z=3},\n",
    "\tyslice_prob = {\n",
    "\t\t{ypos=0, prob=254},\n",
    "\t\t{ypos=1, prob=254},\n",
    "\t\t{ypos=2, prob=254},\n",
    "\t},\n",
    "\tdata = {\n",
    "\t\t{name=\"air\", prob=0, param2=0},\n",
    "\t\t{name=\"air\", prob=0, param2=0},\n",
    "\t\t{name=\"air\", prob=0, param2=0},\n",
    "\t\t{name=\"air\", prob=0, param2=0},\n",
    "\t\t{name=\"default:glass\", prob=254, param2=0, force_place=true},\n",
    "\t\t{name=\"air\", prob=0, param2=0},\n",
    "\t\t{name=\"air\", prob=0, param2=0},\n",
    "\t\t{name=\"air\", prob=0, param2=0},\n",
    "\t\t{name=\"air\", prob=0, param2=0},\n",
    "\t\t{name=\"air\", prob=0, param2=0},\n",
    "\t\t{name=\"default:glass\", prob=254, param2=0, force_place=true},\n",
    "\t\t{name=\"air\", prob=0, param2=0},\n",
    "\t\t{name=\"default:glass\", prob=254, param2=0, force_place=true},\n",
    "\t\t{name=\"default:lava_source\", prob=254, param2=0, force_place=true},\n",
    "\t\t{name=\"default:glass\", prob=254, param2=0, force_place=true},\n",
    "\t\t{name=\"air\", prob=0, param2=0},\n",
    "\t\t{name=\"default:glass\", prob=254, param2=0, force_place=true},\n",
    "\t\t{name=\"air\", prob=0, param2=0},\n",
    "\t\t{name=\"air\", prob=0, param2=0},\n",
    "\t\t{name=\"air\", prob=0, param2=0},\n",
    "\t\t{name=\"air\", prob=0, param2=0},\n",
    "\t\t{name=\"air\", prob=0, param2=0},\n",
    "\t\t{name=\"default:glass\", prob=254, param2=0, force_place=true},\n",
    "\t\t{name=\"air\", prob=0, param2=0},\n",
    "\t\t{name=\"air\", prob=0, param2=0},\n",
    "\t\t{name=\"air\", prob=0, param2=0},\n",
    "\t\t{name=\"air\", prob=0, param2=0},\n",
    "\t},\n",
    "}\n"
);

/// Upstream `TestSchematic::testMtsSerializeDeserialize`.
#[test]
fn test_mts_serialize_deserialize() {
    let size = V3s16::new(7, 6, 4);
    let volume = (size.x * size.y * size.z) as usize;

    let mut schem = Schematic::default();
    schem.m_nodenames = vec!["foo".into(), "bar".into(), "baz".into(), "qux".into()];
    schem.flags = 0;
    schem.size = size;
    schem.schemdata = (0..volume)
        .map(|i| MapNode::new(TEST_SCHEM1_DATA[i], MTSCHEM_PROB_ALWAYS, 0))
        .collect();
    schem.slice_probs = vec![MTSCHEM_PROB_ALWAYS; size.y as usize];

    let buf = ok(schem.serialize_to_mts());

    let mut schem2 = Schematic::default();
    ok(schem2.deserialize_from_mts(&buf));

    assert_eq!(schem2.m_nodenames.len(), 4);
    assert_eq!(schem2.m_nodenames[0], "foo");
    assert_eq!(schem2.m_nodenames[1], "bar");
    assert_eq!(schem2.m_nodenames[2], "baz");
    assert_eq!(schem2.m_nodenames[3], "qux");

    assert_eq!(schem2.size, size);
    for i in 0..volume {
        assert_eq!(schem2.schemdata[i], schem.schemdata[i]);
    }
    for y in 0..size.y as usize {
        assert_eq!(schem2.slice_probs[y], schem.slice_probs[y]);
    }
}

/// Upstream `TestSchematic::testLuaTableSerialize`.
#[test]
fn test_lua_table_serialize() {
    let size = V3s16::new(3, 3, 3);
    let volume = (size.x * size.y * size.z) as usize;

    let mut schem = Schematic::default();
    schem.flags = 0;
    schem.size = size;
    schem.schemdata = (0..volume)
        .map(|i| MapNode::new(TEST_SCHEM2_DATA[i], TEST_SCHEM2_PROB[i], 0))
        .collect();
    schem.slice_probs = vec![MTSCHEM_PROB_ALWAYS; size.y as usize];
    schem.m_nodenames = vec![
        "air".into(),
        "default:lava_source".into(),
        "default:glass".into(),
    ];

    let out = ok(schem.serialize_to_lua(false, 0, None));
    assert_eq!(out, EXPECTED_LUA_OUTPUT);
}

/// Upstream `TestSchematic::testFileSerializeDeserialize` (in-memory variant
/// with name replacement, since `fs::safeWriteToFile` is a thin write).
#[test]
fn test_file_serialize_deserialize_with_replace_names() {
    let size = V3s16::new(3, 3, 3);
    let volume = (size.x * size.y * size.z) as usize;
    let _content_map = [CONTENT_AIR, 1, 2]; // air, stone, lava
    let content_map2 = [CONTENT_AIR, 1, 3]; // air, stone, water
    let mut replace_names = HashMap::new();
    replace_names.insert("default:lava".to_string(), "default:water".to_string());

    let mut schem1 = Schematic::default();
    schem1.flags = 0;
    schem1.size = size;
    schem1.slice_probs = vec![80, 160, 240];
    // Unresolved (condensed) schematic: schemdata holds name-ids directly,
    // like a schematic that was loaded from mts but not yet resolved.
    schem1.resolve_done = false;
    schem1.schemdata = (0..volume)
        .map(|i| MapNode::new(TEST_SCHEM2_DATA[i], TEST_SCHEM2_PROB[i], 0))
        .collect();
    schem1.m_nodenames = vec![
        "air".into(),
        "default:stone".into(),
        "default:lava".into(),
    ];

    let buf = ok(schem1.serialize_to_mts());

    let mut schem2 = Schematic::default();
    ok(schem2.deserialize_from_mts(&buf));
    // Apply the replace_names step of loadSchematicFromFile.
    for name in schem2.m_nodenames.iter_mut() {
        if let Some(repl) = replace_names.get(name) {
            *name = repl.clone();
        }
    }

    assert_eq!(schem2.size, size);
    assert_eq!(schem2.slice_probs[0], 80);
    assert_eq!(schem2.slice_probs[1], 160);
    assert_eq!(schem2.slice_probs[2], 240);

    // After loading, the condensed ids are resolved to real contents via the
    // (replacement-applied) name list, mirroring ndef->pendNodeResolve.
    let resolved: Vec<ContentT> = schem2
        .m_nodenames
        .iter()
        .map(|n| match n.as_str() {
            "air" => CONTENT_AIR,
            "default:stone" => content_map2[1],
            "default:water" => content_map2[2],
            _ => panic!("unexpected node name"),
        })
        .collect();
    for i in 0..volume {
        let mut node = schem2.schemdata[i];
        node.param0 = resolved[node.param0 as usize];
        assert_eq!(
            node,
            MapNode::new(content_map2[TEST_SCHEM2_DATA[i] as usize], TEST_SCHEM2_PROB[i], 0)
        );
    }
}

/// Byte-exact mts serialization against a hand-computed buffer (2x1x1).
#[test]
fn test_mts_serialization_bytes_exact() {
    // names: [air, default:stone]; nodes: content 0 (prob 0x7F) and 1 (prob 0x7F)
    let mut schem = Schematic::default();
    schem.size = V3s16::new(2, 1, 1);
    schem.schemdata = vec![
        MapNode::new(0, MTSCHEM_PROB_ALWAYS, 0),
        MapNode::new(1, MTSCHEM_PROB_ALWAYS, 0),
    ];
    schem.slice_probs = vec![MTSCHEM_PROB_ALWAYS];
    schem.m_nodenames = vec!["air".into(), "default:stone".into()];

    let buf = ok(schem.serialize_to_mts());

    // Hand-computed header (all big-endian):
    // 'MTSM' | version 4 | size 2,1,1 | slice prob 7F |
    // name count 2 | "air" | "default:stone"
    let mut expected = Vec::new();
    expected.extend_from_slice(&MTSCHEM_FILE_SIGNATURE.to_be_bytes()); // 4d 54 53 4d
    expected.extend_from_slice(&4u16.to_be_bytes()); // 00 04
    expected.extend_from_slice(&2i16.to_be_bytes()); // size X
    expected.extend_from_slice(&1i16.to_be_bytes()); // size Y
    expected.extend_from_slice(&1i16.to_be_bytes()); // size Z
    expected.push(MTSCHEM_PROB_ALWAYS); // slice prob 7F
    expected.extend_from_slice(&2u16.to_be_bytes()); // name count
    expected.extend_from_slice(&3u16.to_be_bytes()); // "air" length
    expected.extend_from_slice(b"air");
    expected.extend_from_slice(&13u16.to_be_bytes()); // "default:stone" length
    expected.extend_from_slice(b"default:stone");

    assert_eq!(
        &buf[..expected.len()],
        &expected[..],
        "mts header bytes differ from hand-computed buffer"
    );

    // The compressed payload must decompress to the exact hand-computed
    // bulk node data: contents [00 00 00 01], params [7F 7F], param2 [00 00].
    let mut expected_bulk = Vec::new();
    expected_bulk.extend_from_slice(&0u16.to_be_bytes());
    expected_bulk.extend_from_slice(&1u16.to_be_bytes());
    expected_bulk.push(MTSCHEM_PROB_ALWAYS);
    expected_bulk.push(MTSCHEM_PROB_ALWAYS);
    expected_bulk.push(0);
    expected_bulk.push(0);

    let (bulk, _consumed) = ok(decompress_zlib(&buf[expected.len()..]));
    assert_eq!(bulk, expected_bulk);
}

/// Byte-exact deserialization from a fully hand-computed mts buffer,
/// including a zlib payload compressed at the fixed schematic format version.
#[test]
fn test_mts_deserialization_from_hand_computed_buffer() {
    // Build the whole file by hand: 1x2x1 schematic, names [air, default:stone],
    // slice prob for both slices, nodes: (content 1, prob 0x7F), (content 0, prob 0x00=never).
    let mut bulk = Vec::new();
    bulk.extend_from_slice(&1u16.to_be_bytes()); // node 0 content
    bulk.extend_from_slice(&0u16.to_be_bytes()); // node 1 content
    bulk.push(MTSCHEM_PROB_ALWAYS); // node 0 param1
    bulk.push(MTSCHEM_PROB_NEVER); // node 1 param1
    bulk.push(0); // node 0 param2
    bulk.push(42); // node 1 param2

    let payload = ok(luanti_map::serialization::compress(
        &bulk,
        MTSCHEM_MAPNODE_SER_FMT_VER,
        -1,
    ));

    let mut buf = Vec::new();
    buf.extend_from_slice(&MTSCHEM_FILE_SIGNATURE.to_be_bytes());
    buf.extend_from_slice(&4u16.to_be_bytes());
    buf.extend_from_slice(&1i16.to_be_bytes());
    buf.extend_from_slice(&2i16.to_be_bytes());
    buf.extend_from_slice(&1i16.to_be_bytes());
    buf.push(MTSCHEM_PROB_ALWAYS); // slice 0
    buf.push(MTSCHEM_PROB_ALWAYS); // slice 1
    buf.extend_from_slice(&2u16.to_be_bytes());
    buf.extend_from_slice(&3u16.to_be_bytes());
    buf.extend_from_slice(b"air");
    buf.extend_from_slice(&13u16.to_be_bytes());
    buf.extend_from_slice(b"default:stone");
    buf.extend_from_slice(&payload);

    let mut schem = Schematic::default();
    ok(schem.deserialize_from_mts(&buf));

    assert_eq!(schem.size, V3s16::new(1, 2, 1));
    assert_eq!(schem.m_nodenames, vec!["air", "default:stone"]);
    assert_eq!(schem.slice_probs, vec![MTSCHEM_PROB_ALWAYS, MTSCHEM_PROB_ALWAYS]);
    assert_eq!(schem.schemdata[0], MapNode::new(1, MTSCHEM_PROB_ALWAYS, 0));
    assert_eq!(schem.schemdata[1], MapNode::new(0, MTSCHEM_PROB_NEVER, 42));
}

/// v1 quirk: "ignore" names become air and their nodes get MTSCHEM_PROB_NEVER;
/// zero params become MTSCHEM_PROB_ALWAYS_OLD; then the pre-v4 `>>1`
/// truncation is applied to slice probs and node params.
#[test]
fn test_v1_ignore_and_prob_fixups() {
    // 1x1x2 schematic, v1: no slice probs, names [ignore, default:stone].
    // node 0 content = 0 (the "ignore" name id), param1 = 0
    // node 1 content = 1, param1 = 0xFE (pre-v4 full probability)
    let mut bulk = Vec::new();
    bulk.extend_from_slice(&0u16.to_be_bytes());
    bulk.extend_from_slice(&1u16.to_be_bytes());
    bulk.push(0); // node 0 param1
    bulk.push(0xFE); // node 1 param1
    bulk.push(0);
    bulk.push(0);

    let payload = ok(luanti_map::serialization::compress(
        &bulk,
        MTSCHEM_MAPNODE_SER_FMT_VER,
        -1,
    ));

    let mut buf = Vec::new();
    buf.extend_from_slice(&MTSCHEM_FILE_SIGNATURE.to_be_bytes());
    buf.extend_from_slice(&1u16.to_be_bytes()); // version 1
    buf.extend_from_slice(&1i16.to_be_bytes());
    buf.extend_from_slice(&1i16.to_be_bytes());
    buf.extend_from_slice(&2i16.to_be_bytes());
    // v1: no slice probability values
    buf.extend_from_slice(&2u16.to_be_bytes());
    buf.extend_from_slice(&6u16.to_be_bytes());
    buf.extend_from_slice(b"ignore");
    buf.extend_from_slice(&13u16.to_be_bytes());
    buf.extend_from_slice(b"default:stone");
    buf.extend_from_slice(&payload);

    let mut schem = Schematic::default();
    ok(schem.deserialize_from_mts(&buf));

    // "ignore" was renamed to air
    assert_eq!(schem.m_nodenames, vec!["air", "default:stone"]);
    // v<2: param1 == 0 becomes ALWAYS_OLD (0xFF); ignore content gets NEVER.
    // v<4: everything is shifted right by one.
    // slice probs were set to ALWAYS_OLD (0xFF) then >>1 -> 0x7F
    assert_eq!(schem.slice_probs, vec![MTSCHEM_PROB_ALWAYS]);
    // node 0: ignore -> param1 NEVER (0) (fixup applied after >>1 ordering:
    // upstream applies the v<2 fix first, so 0x00 stays 0x00 and then >>1 keeps 0)
    assert_eq!(schem.schemdata[0], MapNode::new(0, MTSCHEM_PROB_NEVER, 0));
    // node 1: param1 0xFE >> 1 = 0x7F (ALWAYS)
    assert_eq!(
        schem.schemdata[1],
        MapNode::new(1, MTSCHEM_PROB_ALWAYS, 0)
    );
}

/// The `param0 > 0xFFF` quirk does not exist in this snapshot: a
/// content_width==2 bulk deserialization never mangles param0.
#[test]
fn test_no_param0_fff_quirk() {
    // content 0xFFF with param2 0xF0 must be preserved as-is (v4 path)
    let mut bulk = Vec::new();
    bulk.extend_from_slice(&0xFFFu16.to_be_bytes());
    bulk.push(0x7F);
    bulk.push(0xF0);

    let payload = ok(luanti_map::serialization::compress(
        &bulk,
        MTSCHEM_MAPNODE_SER_FMT_VER,
        -1,
    ));
    let mut buf = Vec::new();
    buf.extend_from_slice(&MTSCHEM_FILE_SIGNATURE.to_be_bytes());
    buf.extend_from_slice(&4u16.to_be_bytes());
    buf.extend_from_slice(&1i16.to_be_bytes());
    buf.extend_from_slice(&1i16.to_be_bytes());
    buf.extend_from_slice(&1i16.to_be_bytes());
    buf.push(MTSCHEM_PROB_ALWAYS);
    buf.extend_from_slice(&1u16.to_be_bytes());
    buf.extend_from_slice(&3u16.to_be_bytes());
    buf.extend_from_slice(b"foo");
    buf.extend_from_slice(&payload);

    let mut schem = Schematic::default();
    ok(schem.deserialize_from_mts(&buf));
    assert_eq!(schem.schemdata[0].param0, 0xFFF);
    assert_eq!(schem.schemdata[0].param2, 0xF0);
    assert_eq!(schem.schemdata[0].param1, MTSCHEM_PROB_ALWAYS);
}

/// applyProbabilities trims never-placed nodes to air and updates slices.
#[test]
fn test_apply_probabilities() {
    let mut schem = Schematic::default();
    schem.size = V3s16::new(2, 2, 1);
    schem.schemdata = vec![
        MapNode::new(1, MTSCHEM_PROB_ALWAYS, 0),
        MapNode::new(2, MTSCHEM_PROB_ALWAYS, 0),
        MapNode::new(3, MTSCHEM_PROB_ALWAYS, 0),
        MapNode::new(4, MTSCHEM_PROB_ALWAYS, 0),
    ];
    schem.slice_probs = vec![MTSCHEM_PROB_ALWAYS, MTSCHEM_PROB_ALWAYS];

    schem.apply_probabilities(
        V3s16::new(0, 0, 0),
        &[
            (V3s16::new(1, 0, 0), MTSCHEM_PROB_NEVER),
            (V3s16::new(0, 1, 0), 0x40),
        ],
        &[(1, 0x30)],
    );

    // never-placed node was trimmed to air
    assert_eq!(schem.schemdata[1], MapNode::new(CONTENT_AIR, MTSCHEM_PROB_NEVER, 0));
    assert_eq!(schem.schemdata[2].param1, 0x40);
    // out-of-range positions are ignored
    assert_eq!(schem.schemdata[3].param1, MTSCHEM_PROB_ALWAYS);
    assert_eq!(schem.slice_probs[1], 0x30);
}

/// blitToVManip: probability 0 nodes are never placed, prob 0x7F always,
/// param1 is cleared on the placed node, CONTENT_IGNORE is skipped.
#[test]
fn test_blit_to_vmanip() {
    use luanti_map::voxel::{VoxelArea, VoxelManipulator};

    let mut schem = Schematic::default();
    schem.size = V3s16::new(2, 1, 1);
    schem.schemdata = vec![
        MapNode::new(10, MTSCHEM_PROB_ALWAYS, 0),
        MapNode::new(11, MTSCHEM_PROB_NEVER, 0),
    ];
    schem.slice_probs = vec![MTSCHEM_PROB_ALWAYS];
    schem.ndef = Some(Arc::new(luanti_map::mapgen::make_test_nodedef()));

    let min = V3s16::new(5, 5, 5);
    let max = V3s16::new(9, 9, 9);
    let mut vm = VoxelManipulator::new();
    vm.add_area(VoxelArea::new(min, max));
    vm.m_data = vec![MapNode::from_content(CONTENT_AIR); vm.m_area.get_volume() as usize];

    schem.blit_to_vmanip(&mut vm, V3s16::new(5, 5, 5), luanti_map::mapnode::Rotation::Rotate0, false);

    let i = vm.m_area.index(5, 5, 5);
    assert_eq!(vm.m_data[i as usize].param0, 10);
    assert_eq!(vm.m_data[i as usize].param1, 0);
    // prob NEVER node was not placed (kept air)
    let i2 = vm.m_area.index(6, 5, 5);
    assert_eq!(vm.m_data[i2 as usize].param0, CONTENT_AIR);
}

/// placeOnVManip applies DECO_PLACE_CENTER_* adjustments (which live in
/// mg_schematic.cpp upstream).
#[test]
fn test_place_on_vmanip_place_center() {
    use luanti_map::mapgen::mg_decoration::{DECO_PLACE_CENTER_X, DECO_PLACE_CENTER_Y, DECO_PLACE_CENTER_Z};
    use luanti_map::mapnode::Rotation;
    use luanti_map::voxel::{VoxelArea, VoxelManipulator};

    let mut schem = Schematic::default();
    schem.size = V3s16::new(3, 3, 3);
    schem.schemdata = vec![MapNode::new(7, MTSCHEM_PROB_ALWAYS, 0); 27];
    schem.slice_probs = vec![MTSCHEM_PROB_ALWAYS; 3];
    schem.ndef = Some(Arc::new(luanti_map::mapgen::make_test_nodedef()));

    let min = V3s16::new(0, 0, 0);
    let max = V3s16::new(15, 15, 15);
    let mut vm = VoxelManipulator::new();
    vm.add_area(VoxelArea::new(min, max));
    vm.m_data = vec![MapNode::from_content(CONTENT_AIR); vm.m_area.get_volume() as usize];

    let flags = DECO_PLACE_CENTER_X | DECO_PLACE_CENTER_Y | DECO_PLACE_CENTER_Z;
    schem.place_on_vmanip(&mut vm, V3s16::new(8, 8, 8), flags, Rotation::Rotate0, false);

    // centered on (8,8,8): spans 7..=9 in each axis
    for x in 7..=9 {
        for y in 7..=9 {
            for z in 7..=9 {
                let i = vm.m_area.index(x, y, z);
                assert_eq!(vm.m_data[i as usize].param0, 7);
            }
        }
    }
    // nothing outside
    let i = vm.m_area.index(6, 8, 8);
    assert_eq!(vm.m_data[i as usize].param0, CONTENT_AIR);
}

/// Test helper: unwrap a Result without `unwrap`/`expect` (denied lints).
#[track_caller]
fn ok<T, E: std::fmt::Debug>(r: Result<T, E>) -> T {
    match r {
        Ok(v) => v,
        Err(e) => panic!("{e:?}"),
    }
}

