//! Port of upstream unittest/test_mapblock.cpp (1:1).
//!
//! SPDX-License-Identifier: LGPL-2.1-or-later

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::cell::RefCell;
use std::rc::Rc;

use luanti_map::irr_math::V3s16;
use luanti_map::inventory::Inventory;
use luanti_map::mapblock::{
    GameDef, MapBlock, MAP_BLOCKSIZE,
};
use luanti_map::mapnode::{MapNode, CONTENT_AIR, CONTENT_IGNORE, CONTENT_UNKNOWN};
use luanti_map::metadata::{IMetadata, InventoryHandle};
use luanti_map::nodedef::NodeDefManager;
use luanti_map::serialization::{compress_zlib, decompress_zlib, decompress_zstd, Writer};
use luanti_util::noise::PcgRandom;

use common::TestGameDef;

fn p(x: i16, y: i16, z: i16) -> V3s16 {
    V3s16::new(x, y, z)
}

/// TestMapBlock::testSaveLoad
fn test_save_load(ver: u8) {
    let gd = common::make_gamedef();
    let max: u32 = {
        let unknown_name = gd.borrow().ndef().get(CONTENT_UNKNOWN).name.clone();
        let mut max = 0u32;
        while gd.borrow().ndef().get(max as u16).name != unknown_name {
            max += 1;
        }
        max
    };
    assert!(max >= 2);
    assert!(max <= CONTENT_UNKNOWN as u32);

    let seed: u64 = 0x207366616e3520;
    let ss;
    {
        let mut block = MapBlock::new(p(0, 0, 0), Rc::clone(&gd));
        // Fill with data
        let mut r = PcgRandom::with_seq(seed, 0xda3e39cb94b95bdb);
        for z in 0..16i16 {
            for y in 0..16i16 {
                for x in 0..16i16 {
                    let rval = r.next();
                    block.set_node_no_check(
                        p(x, y, z),
                        MapNode::new(
                            (rval % max) as u16,
                            ((rval >> 16) & 0xff) as u8,
                            ((rval >> 24) & 0xff) as u8,
                        ),
                    );
                }
            }
        }

        // Serialize
        let mut os = Writer::new();
        block.serialize(&mut os, ver, true, -1).unwrap();
        ss = os.buf;
    }

    {
        let mut block = MapBlock::new(p(0, 0, 0), Rc::clone(&gd));
        // Deserialize
        block.de_serialize(&ss, ver, true).unwrap();

        // Check data
        let mut r = PcgRandom::with_seq(seed, 0xda3e39cb94b95bdb);
        for z in 0..16i16 {
            for y in 0..16i16 {
                for x in 0..16i16 {
                    let rval = r.next();
                    let expect = MapNode::new(
                        (rval % max) as u16,
                        ((rval >> 16) & 0xff) as u8,
                        ((rval >> 24) & 0xff) as u8,
                    );
                    assert_eq!(block.get_node_no_check(p(x, y, z)), expect);
                }
            }
        }
    }
}

/// TestMapBlock::testSaveLoad (SER_FMT_VER_HIGHEST_WRITE = 29)
#[test]
fn test_save_load_highest() {
    test_save_load(29);
}

/// TestMapBlock::testSaveLoadLowest (SER_FMT_VER_LOWEST_WRITE = 24)
#[test]
fn test_save_load_lowest() {
    test_save_load(24);
}

/// TestMapBlock::testSave29
#[test]
fn test_save_29() {
    let gd = common::make_gamedef();
    let stone = gd.borrow().ndef().get_id("default:stone").unwrap();
    let air_name = gd.borrow().ndef().get(CONTENT_AIR).name.clone();
    let stone_name = gd.borrow().ndef().get(stone).name.clone();

    let mut os = Writer::new();
    {
        // Prepare test block
        let mut block = MapBlock::new(p(0, 0, 0), Rc::clone(&gd));
        for z in 0..16i16 {
            for y in 0..16i16 {
                for x in 0..16i16 {
                    block.set_node_no_check(p(x, y, z), MapNode::from_content(CONTENT_AIR));
                }
            }
        }
        block.set_node(p(0, 0, 0), MapNode::from_content(stone)).unwrap();

        block.serialize(&mut os, 29, true, -1).unwrap();
    }

    // Pick it apart a bit:
    let ss2 = decompress_zstd(&os.buf).unwrap();

    let flags = ss2[0];
    assert!(flags & 0x02 != 0); // !is_air == true
    assert!(flags & 0x08 != 0); // !is_generated == true

    // skip lighting_complete & timestamp
    let pos = 1 + 2 + 4;

    // nimap
    let ver = ss2[pos];
    let count = u16::from_be_bytes([ss2[pos + 1], ss2[pos + 2]]);
    assert_eq!(ver as i32, 0);
    // Invariant 1: map only contains nodes that are actually present in the
    // data and no duplicates.
    assert_eq!(count, 2);
    let mut pos = pos + 3;
    let mut nn = [String::new(), String::new()];
    let mut ii = [0u16; 2];
    for i in 0..2 {
        ii[i] = u16::from_be_bytes([ss2[pos], ss2[pos + 1]]);
        let len = u16::from_be_bytes([ss2[pos + 2], ss2[pos + 3]]) as usize;
        nn[i] = String::from_utf8_lossy(&ss2[pos + 4..pos + 4 + len]).into_owned();
        pos += 4 + len;
    }
    // no particular order is guaranteed
    if nn[0] > nn[1] {
        nn.swap(0, 1);
    }
    if ii[0] > ii[1] {
        ii.swap(0, 1);
    }
    assert_eq!(nn[0], air_name);
    assert_eq!(nn[1], stone_name);
    // Invariant 2: IDs must start from zero
    assert_eq!(ii[0], 0x0000);
    assert_eq!(ii[1], 0x0001);

    let content_width = ss2[pos];
    let params_width = ss2[pos + 1];
    assert!(content_width == 2 && params_width == 2);
}

/// TestMapBlock::testLoad29
#[test]
fn test_load_29() {
    assert_eq!(MAP_BLOCKSIZE, 16);
    let buf: &[u8] = &[
        29,40,181,47,253,0,88,77,11,0,2,138,32,38,160,23,36,29,255,255,103,85,85,
        213,136,105,255,110,103,27,53,43,218,89,210,205,184,194,207,24,226,254,135,
        7,16,191,92,232,249,141,144,20,175,126,149,175,29,143,211,164,99,16,206,80,
        28,115,77,190,197,176,52,212,147,14,12,130,34,88,75,42,45,65,21,24,44,215,
        16,102,229,107,199,191,192,232,52,26,47,182,136,216,22,91,108,177,45,182,
        88,44,98,199,127,148,30,253,41,49,36,205,81,120,167,33,197,232,124,108,73,
        14,178,225,1,89,96,74,192,233,226,7,34,0,78,36,138,124,168,193,182,41,40,42,
        148,182,14,48,131,17,74,155,12,99,18,0,113,80,150,98,137,8,98,56,144,8,20,
        33,66,66,136,128,8,8,17,32,225,7,205,42,26,14,52,88,86,216,141,181,243,179,
        3,4,215,245,139,22,83,172,157,47,73,82,216,114,3,60,78,223,0,155,247,80,5,
        12,253,12,187,13,205,139,12,84,48,218,228,35,240,86,70,203,121,239,228,210,
        96,86,116,12,5,10,97,49,111,52,238,79,12,36,119,59,39,118,53,49,89,216,181,
        248,68,147,193,146,59,21,88,196,217,4,120,51,69,7,12,32,80,227,49,80,232,6,
        163,221,171,38,126,130,81,154,216,165,93,120,40,186,136,115,223,1,231,48,
        101,208,254,192,23,23,206,172,130,253,9,225,127,116,192,192,13,149,20,201,
        60,244,151,226,114,71,81,114,126,198,247,177,98,70,70,62,181,18,74,140,239,
        245,248,62,71,1,107,238,209,77,222,10,141,7,71,29,14,62,168,83,126,138,139,
        26,106,
    ];

    // this node is not part of the test gamedef, so we also test handling of
    // unknown nodes here.
    let gd = common::make_gamedef();
    assert!(gd.borrow().ndef().get_id("default:chest").is_none());

    let version = buf[0];
    assert_eq!(version, 29);
    let mut block = MapBlock::new(p(0, 0, 0), Rc::clone(&gd));
    block.de_serialize(&buf[1..], version, true).unwrap();

    let content_chest = gd
        .borrow_mut()
        .ndef_mut()
        .get_id("default:chest")
        .expect("chest should be registered");

    // there are bricks at each corner
    let pl = [
        p(0, 0, 0),
        p(15, 0, 0),
        p(0, 15, 0),
        p(0, 0, 15),
        p(15, 15, 0),
        p(15, 0, 15),
        p(0, 15, 15),
        p(15, 15, 15),
    ];
    let brick = gd.borrow().ndef().get_id("default:brick").unwrap();
    for pv in pl {
        assert_eq!(block.get_node_no_ex(pv).get_content(), brick);
    }

    // and a chest with an item inside
    assert_eq!(
        block.get_node_no_ex(p(0, 1, 0)).get_content(),
        content_chest
    );
    let meta = block.m_node_metadata.get_mut(p(0, 1, 0)).expect("meta");
    let inv = meta.get_inventory_mut();
    let inv = inv.inventory_mut().expect("concrete inventory");
    let ilist = inv.get_list("main").expect("list");
    assert_eq!(ilist.get_size(), 32);
    assert_eq!(ilist.get_item(1).unwrap().name, "default:stone");
}

/// TestMapBlock::testLoad20
#[test]
fn test_load_20() {
    assert_eq!(MAP_BLOCKSIZE, 16);
    let buf: &[u8] = &[
        20,2,120,156,237,150,91,114,131,48,12,69,197,63,30,88,2,75,242,138,24,47,
        189,230,145,196,186,184,22,170,12,161,33,183,51,105,78,41,182,142,95,48,142,
        33,132,113,250,152,126,17,45,95,95,159,143,43,75,22,30,199,132,89,144,173,
        57,186,253,49,209,29,39,125,98,190,4,254,1,252,3,212,179,97,185,247,242,253,
        156,195,134,197,246,229,36,109,210,234,255,98,169,127,99,125,106,95,105,184,
        132,254,202,161,217,159,115,218,98,128,122,180,220,199,217,54,206,183,106,
        248,149,33,240,39,240,15,224,179,139,203,93,234,252,181,203,79,153,156,191,
        218,23,248,215,206,254,114,176,73,203,223,22,2,255,0,62,74,206,20,91,222,43,
        21,20,44,137,229,208,72,172,126,240,3,37,129,5,127,235,98,189,124,222,241,
        40,187,82,132,13,126,194,139,141,34,31,63,27,66,46,119,26,157,156,204,163,
        250,94,67,112,119,255,111,238,154,206,181,212,186,206,77,233,58,162,149,187,
        132,219,233,219,146,137,95,52,51,11,178,53,105,95,57,174,209,197,236,55,91,
        57,226,190,11,59,135,252,188,149,184,239,150,121,185,206,109,216,9,220,150,
        175,203,122,98,92,58,187,220,143,192,71,207,45,175,183,181,50,140,31,178,
        109,60,8,234,111,26,206,120,93,203,77,220,89,41,187,29,236,56,151,135,7,215,
        151,46,4,245,82,3,140,215,247,48,175,191,117,86,238,74,108,240,143,119,178,
        250,43,113,218,62,219,254,18,175,62,42,182,36,174,45,94,191,153,29,172,93,
        231,138,92,255,96,215,101,94,172,201,140,17,247,137,103,121,203,86,247,14,
        230,139,19,185,230,236,217,99,63,154,213,71,121,253,71,153,33,219,71,201,
        209,220,21,249,220,28,242,98,241,143,114,185,211,232,228,76,47,154,151,90,
        144,103,103,123,26,223,203,255,155,187,134,104,232,135,248,49,101,121,227,
        137,188,254,129,200,251,244,202,131,137,18,62,52,105,95,57,174,210,197,170,
        155,240,179,23,240,247,224,239,193,95,63,26,3,167,161,200,195,134,213,253,
        101,42,40,245,201,253,188,151,184,102,223,57,223,226,191,31,177,58,82,35,15,
        190,34,199,159,158,181,214,35,15,69,94,118,34,99,134,194,112,213,72,226,227,
        193,47,203,186,214,117,243,47,249,30,224,47,250,2,239,110,248,47,7,155,180,
        252,235,198,131,159,204,197,226,50,115,201,217,92,176,45,139,74,234,3,167,
        123,47,50,11,236,213,237,94,62,118,246,222,158,119,60,202,174,20,97,131,159,
        240,98,163,200,199,207,134,144,203,157,70,39,7,253,233,110,67,112,119,255,
        111,238,154,31,244,135,233,2,120,156,99,96,100,96,100,206,102,16,96,232,242,
        201,44,46,81,72,43,77,205,81,48,228,114,205,45,40,169,228,114,205,75,241,
        204,43,75,205,43,201,47,170,4,201,114,129,149,20,23,37,19,80,145,2,196,38,
        48,21,152,36,186,30,100,1,46,3,5,3,5,0,187,133,49,88,0,0,0,0,0,0,210,62,6,
    ];

    // Conversion of minerals does not work if these nodes are not already
    // defined at load time. (Is this a bug? Does anyone even care?)
    let gd = common::make_gamedef();
    gd.borrow_mut()
        .allocate_unknown_node_id("default:stone_with_coal");
    gd.borrow_mut()
        .allocate_unknown_node_id("default:stone_with_iron");

    let version = buf[0];
    assert_eq!(version, 20);
    let mut block = MapBlock::new(p(0, 0, 0), Rc::clone(&gd));
    block.de_serialize(&buf[1..], version, true).unwrap();

    let get_node_name = |x: i16, y: i16, z: i16| -> String {
        let ndef = gd.borrow();
        let n = block.get_node_no_ex(p(x, y, z));
        ndef.ndef().get(n.get_content()).name.clone()
    };

    // These names come from content_mapnode.cpp and are hardcoded in the engine.
    assert_eq!(get_node_name(11, 0, 3), "default:stone");
    assert_eq!(get_node_name(11, 1, 3), "default:stone_with_coal");
    assert_eq!(get_node_name(11, 2, 3), "default:dirt");
    assert_eq!(get_node_name(10, 5, 4), "default:dirt_with_grass");
    assert_eq!(get_node_name(10, 6, 4), "air");
    assert_eq!(get_node_name(11, 6, 3), "default:furnace");

    for z in 0..16i16 {
        for y in 0..16i16 {
            for x in 0..16i16 {
                assert_ne!(
                    block.get_node_no_check(p(x, y, z)).get_content(),
                    CONTENT_IGNORE
                );
            }
        }
    }

    // metadata is also translated
    let meta = block.m_node_metadata.get_mut(p(11, 6, 3)).expect("meta");
    assert!(meta.contains("formspec"));
    let inv = meta.get_inventory_mut();
    let inv = inv.inventory_mut().expect("concrete inventory");
    let ilist = inv.get_list("dst").expect("list");
    assert_eq!(ilist.get_size(), 4);
}

/// TestMapBlock::testLoadNonStd
#[test]
fn test_load_non_std() {
    let buf: &[u8] = &[
        27,0,255,255,1,2,120,218,237,208,177,13,130,64,0,0,192,127,21,5,31,176,182,
        182,34,177,103,3,18,6,176,115,20,72,76,156,137,45,88,199,222,26,38,128,228,
        110,132,139,113,233,179,18,0,0,0,0,0,0,0,128,205,75,227,235,59,63,223,237,
        227,222,76,67,247,235,243,99,125,169,138,243,33,102,101,186,93,195,201,16,0,
        0,0,236,223,31,36,149,14,142,120,218,99,0,0,0,1,0,1,0,0,0,255,255,255,255,0,
        0,3,0,0,0,3,97,105,114,0,1,0,8,116,101,115,116,58,111,110,101,8,0,0,8,116,
        101,115,116,58,116,119,111,10,0,0,
    ];

    let gd = common::make_gamedef();
    let version = buf[0];
    assert!(version > 24);
    let mut block = MapBlock::new(p(0, 0, 0), Rc::clone(&gd));
    block.de_serialize(&buf[1..], version, true).unwrap();

    let ndef = gd.borrow();
    assert_eq!(
        block.get_node_no_ex(p(0, 0, 0)).get_content(),
        ndef.ndef().get_id("test:one").unwrap()
    );
    assert_eq!(
        block.get_node_no_ex(p(0, 1, 0)).get_content(),
        ndef.ndef().get_id("test:two").unwrap()
    );

    // Check that param2 was handled correctly
    let data_lo: [u8; 16] = [8, 3, 14, 7, 13, 9, 6, 2, 1, 5, 12, 11, 15, 10, 0, 4];
    let data_hi: [u8; 16] = [11, 125, 85, 131, 204, 44, 92, 55, 35, 25, 41, 181, 124, 70, 245, 73];
    for i in 0..16i16 {
        assert_eq!(block.get_node_no_ex(p(i, 0, 0)).get_param2(), data_hi[i as usize]);
    }
    for i in 0..16i16 {
        assert_eq!(block.get_node_no_ex(p(i, 1, 0)).get_param2(), data_lo[i as usize]);
    }
}

/// TestMapBlock::testMonoblock
#[test]
fn test_monoblock() {
    let gd = common::make_gamedef();
    let mut block = MapBlock::new(p(0, 0, 0), Rc::clone(&gd));
    assert!(!block.m_is_mono_block());

    // make sure the array is expanded
    block.expand_nodes_if_needed();
    assert!(block
        .data()
        .iter()
        .all(|n| *n == MapNode::from_content(CONTENT_IGNORE)));

    // convert to monoblock
    block.try_shrink_nodes();
    assert!(block.m_is_mono_block());
    assert_eq!(block.data_mut()[0].get_content(), CONTENT_IGNORE);

    block.data_mut()[0] = MapNode::from_content(CONTENT_AIR);
    assert!(block.m_is_mono_block());
    assert_eq!(block.data_mut()[0].get_content(), CONTENT_AIR);

    block.expand_nodes_if_needed();
    assert!(!block.m_is_mono_block());
    assert!(block
        .data()
        .iter()
        .all(|n| *n == MapNode::from_content(CONTENT_AIR)));

    // convert back to mono block
    block.try_shrink_nodes();
    assert!(block.m_is_mono_block());

    // deconvert explicitly
    block.expand_nodes_if_needed();
    assert!(!block.m_is_mono_block());

    // convert back to mono block
    block.try_shrink_nodes();
    assert!(block.m_is_mono_block());

    // set a node, should deconvert the block
    block.set_node(p(5, 5, 5), MapNode::from_content(42)).unwrap();
    assert!(!block.m_is_mono_block());

    // cannot convert to mono block
    block.try_shrink_nodes();
    assert!(!block.m_is_mono_block());

    // set all nodes to 42
    for i in 0..block.data().len() {
        block.data_mut()[i] = MapNode::from_content(42);
    }

    // can convert to mono block
    block.try_shrink_nodes();
    assert!(block.m_is_mono_block());
    assert_eq!(block.data_mut()[0].get_content(), 42);

    let mut vmm = luanti_map::voxel::VoxelManipulator::new();
    let data_size = p(MAP_BLOCKSIZE as i16, MAP_BLOCKSIZE as i16, MAP_BLOCKSIZE as i16);
    let pos_rel = block.get_pos_relative();
    vmm.add_area(luanti_map::voxel::VoxelArea::new(
        pos_rel,
        p(pos_rel.x + data_size.x + 1, pos_rel.y + data_size.y + 1, pos_rel.z + data_size.z + 1),
    ));
    block.copy_to(&mut vmm);
    assert!(block.m_is_mono_block());
    assert_eq!(vmm.get_node(p(5, 5, 5)).unwrap().get_content(), 42);

    block.set_node(p(5, 5, 5), MapNode::from_content(23)).unwrap();

    block.copy_from(&vmm);
    assert!(block.m_is_mono_block());
    assert_eq!(block.data_mut()[0].get_content(), 42);

    vmm.set_node(p(5, 5, 5), MapNode::from_content(23));
    block.copy_from(&vmm);
    assert!(!block.m_is_mono_block());

    vmm.set_node(p(5, 5, 5), MapNode::new(42, 1, 0));
    block.copy_from(&vmm);
    assert!(!block.m_is_mono_block());

    vmm.set_node(p(5, 5, 5), MapNode::new(42, 0, 1));
    block.copy_from(&vmm);
    assert!(!block.m_is_mono_block());

    vmm.set_node(p(5, 5, 5), MapNode::from_content(42));
    block.copy_from(&vmm);
    assert!(block.m_is_mono_block());

    block.set_node(p(5, 5, 5), MapNode::from_content(23)).unwrap();
    block.try_shrink_nodes();
    assert!(!block.m_is_mono_block());

    block.set_node(p(5, 5, 5), MapNode::new(42, 1, 0)).unwrap();
    block.try_shrink_nodes();
    assert!(!block.m_is_mono_block());

    block.set_node(p(5, 5, 5), MapNode::new(42, 0, 1)).unwrap();
    block.try_shrink_nodes();
    assert!(!block.m_is_mono_block());

    block.set_node(p(5, 5, 5), MapNode::from_content(42)).unwrap();
    block.try_shrink_nodes();
    assert!(block.m_is_mono_block());
}

/// Extra: byte-exact zlib roundtrip check for the pre-29 path (compression
/// level clamp quirk: -1 becomes default level 6).
#[test]
fn test_zlib_roundtrip_quirk() {
    let data = b"hello world hello world hello world";
    let compressed = compress_zlib(data, -1).unwrap();
    let decompressed = decompress_zlib(&compressed).unwrap().0;
    assert_eq!(decompressed, data);
}
