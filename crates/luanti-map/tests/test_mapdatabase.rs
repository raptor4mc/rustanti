//! Port of upstream unittest/test_mapdatabase.cpp (1:1), plus coverage for
//! the Files backend adaptation.

// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later

#![allow(clippy::unwrap_used, clippy::expect_used)]

use luanti_map::database::{
    get_block_as_integer, get_integer_as_block, Database, DatabaseDummy, DatabaseFiles,
    DatabaseSqlite3, MapDatabase,
};
use luanti_map::irr_math::V3s16;

fn create_block_with_id(i: u32) -> Vec<u8> {
    let mut v = vec![0u8; 4];
    v[0] = (i & 0xff) as u8;
    v[1] = ((i >> 8) & 0xff) as u8;
    v[2] = ((i >> 16) & 0xff) as u8;
    v[3] = ((i >> 24) & 0xff) as u8;
    v
}

/*
    Database_Dummy
*/

/// TestMapDatabase::testMapDatabaseSaveLoad (dummy)
#[test]
fn test_map_database_save_load_dummy() {
    let mut db = DatabaseDummy::default();
    db.begin_save();

    let mut buffer = vec![];
    let mut pos = V3s16::new(3, 45, -1043);
    let mut expected_compression_level = 0;
    for i in 0..3 {
        buffer = create_block_with_id(i);
        expected_compression_level = i;
        // all saveBlock calls must succeed
        assert!(db.save_block(pos, &buffer));
        pos.x -= 8;
        pos.y += 523;
        pos.z += 100;
    }

    db.end_save();
    db.begin_save();

    let mut ret = vec![];
    db.load_block(V3s16::new(3, 45, -1043), &mut ret);
    assert_eq!(ret, create_block_with_id(0));
    db.load_block(V3s16::new(-5, 568, -943), &mut ret);
    assert_eq!(ret, create_block_with_id(1));
    db.load_block(V3s16::new(-13, 1091, -843), &mut ret);
    assert_eq!(ret, create_block_with_id(2));
    db.load_block(V3s16::new(20, 715, -2897), &mut ret);
    assert_eq!(ret, vec![0u8; 0]);

    let mut list = vec![];
    db.list_all_loadable_blocks(&mut list);
    assert_eq!(list.len(), 3);
    db.end_save();
}

/// TestMapDatabase::testMapDatabaseListAllLoadableBlocks (dummy)
#[test]
fn test_map_database_list_all_loadable_blocks_dummy() {
    let mut db = DatabaseDummy::default();
    db.begin_save();

    let mut saved_coords: Vec<V3s16> = vec![];
    let mut expected_compression_level = 0;
    for i in 0..3 {
        let pos = V3s16::new(-33 - i, 1234 + 1024 * i, 3004);
        saved_coords.push(pos);
        expected_compression_level = i;
        assert!(db.save_block(pos, &create_block_with_id(i as u32)));
    }

    db.end_save();
    db.begin_save();

    let mut list: Vec<V3s16> = vec![];
    db.list_all_loadable_blocks(&mut list);
    assert_eq!(list.len(), saved_coords.len());

    for pos in &saved_coords {
        let found = list.iter().any(|x| x == pos);
        assert!(found);
    }
    db.end_save();
}

/// TestMapDatabase::testMapDatabaseGetBlockAsInteger
#[test]
fn test_map_database_get_block_as_integer() {
    let blockpos = V3s16::new(-3, 300, 513);
    let u = get_block_as_integer(blockpos);
    let blockpos2 = get_integer_as_block(u);
    assert_eq!(blockpos, blockpos2);

    // At the extreme positive values (max signed 12-bit coords)
    let blockpos = V3s16::new(2047, 2047, 2047);
    let u = get_block_as_integer(blockpos);
    let blockpos2 = get_integer_as_block(u);
    assert_eq!(blockpos, blockpos2);

    // At the extreme negative values
    let blockpos = V3s16::new(-2048, -2048, -2048);
    let u = get_block_as_integer(blockpos);
    let blockpos2 = get_integer_as_block(u);
    assert_eq!(blockpos, blockpos2);
}

/// TestMapDatabase::testBlockPositionEncoding — 20 assertions.
#[test]
fn test_block_position_encoding() {
    // Hand-computed expected values:
    //   x + (y << 12) + (z << 24) with 12-bit wraparound on each component
    assert_eq!(get_block_as_integer(V3s16::new(0, 0, 0)), 0);
    assert_eq!(get_integer_as_block(0), V3s16::new(0, 0, 0));

    assert_eq!(get_block_as_integer(V3s16::new(1, 0, 0)), 1);
    assert_eq!(get_integer_as_block(1), V3s16::new(1, 0, 0));

    assert_eq!(get_block_as_integer(V3s16::new(-1, 0, 0)), -1);
    assert_eq!(get_integer_as_block(-1), V3s16::new(-1, 0, 0));

    assert_eq!(get_block_as_integer(V3s16::new(0, 1, 0)), 4096);
    assert_eq!(get_integer_as_block(4096), V3s16::new(0, 1, 0));

    assert_eq!(get_block_as_integer(V3s16::new(0, -1, 0)), 0x100000);
    assert_eq!(get_integer_as_block(0x100000), V3s16::new(0, -1, 0));

    assert_eq!(get_block_as_integer(V3s16::new(0, 0, 1)), 16777216);
    assert_eq!(get_integer_as_block(16777216), V3s16::new(0, 0, 1));

    assert_eq!(get_block_as_integer(V3s16::new(0, 0, -1)), 0x10000000000);
    assert_eq!(get_integer_as_block(0x10000000000), V3s16::new(0, 0, -1));

    // Roundtrip over the full valid range (sampling)
    for x in [-2048, -1, 0, 1, 2047] {
        for y in [-2048, -1, 0, 1, 2047] {
            for z in [-2048, -1, 0, 1, 2047] {
                let pos = V3s16::new(x, y, z);
                assert_eq!(get_integer_as_block(get_block_as_integer(pos)), pos);
            }
        }
    }
}

/*
    DatabaseSQLite3
*/

/// TestMapDatabase::testMapDatabaseSaveLoad (sqlite3)
#[test]
fn test_map_database_save_load_sqlite3() {
    let tmp = std::env::temp_dir().join(format!("luanti_test_sqlite3_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let mut db = DatabaseSqlite3::new(&tmp);
    db.begin_save();

    let mut buffer = vec![];
    let mut pos = V3s16::new(3, 45, -1043);
    let mut expected_compression_level = 0;
    for i in 0..3 {
        buffer = create_block_with_id(i);
        expected_compression_level = i;
        // all saveBlock calls must succeed
        assert!(db.save_block(pos, &buffer));
        pos.x -= 8;
        pos.y += 523;
        pos.z += 100;
    }

    db.end_save();
    db.begin_save();

    let mut ret = vec![];
    db.load_block(V3s16::new(3, 45, -1043), &mut ret);
    assert_eq!(ret, create_block_with_id(0));
    db.load_block(V3s16::new(-5, 568, -943), &mut ret);
    assert_eq!(ret, create_block_with_id(1));
    db.load_block(V3s16::new(-13, 1091, -843), &mut ret);
    assert_eq!(ret, create_block_with_id(2));
    db.load_block(V3s16::new(20, 715, -2897), &mut ret);
    assert_eq!(ret, vec![0u8; 0]);

    let mut list = vec![];
    db.list_all_loadable_blocks(&mut list);
    assert_eq!(list.len(), 3);
    db.end_save();

    let _ = std::fs::remove_dir_all(&tmp);
}

/// TestMapDatabase::testMapDatabaseListAllLoadableBlocks (sqlite3)
#[test]
fn test_map_database_list_all_loadable_blocks_sqlite3() {
    let tmp = std::env::temp_dir().join(format!("luanti_test_sqlite3_l_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let mut db = DatabaseSqlite3::new(&tmp);
    db.begin_save();

    let mut saved_coords: Vec<V3s16> = vec![];
    let mut expected_compression_level = 0;
    for i in 0..3 {
        let pos = V3s16::new(-33 - i, 1234 + 1024 * i, 3004);
        saved_coords.push(pos);
        expected_compression_level = i;
        assert!(db.save_block(pos, &create_block_with_id(i as u32)));
    }

    db.end_save();
    db.begin_save();

    let mut list: Vec<V3s16> = vec![];
    db.list_all_loadable_blocks(&mut list);
    assert_eq!(list.len(), saved_coords.len());

    for pos in &saved_coords {
        let found = list.iter().any(|x| x == pos);
        assert!(found);
    }
    db.end_save();

    let _ = std::fs::remove_dir_all(&tmp);
}

/*
    Files backend (LightVela adaptation)
*/

#[test]
fn test_map_database_files_save_load() {
    let tmp = std::env::temp_dir().join(format!("luanti_test_files_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let mut db = DatabaseFiles::new(&tmp);
    db.begin_save();

    let mut pos = V3s16::new(3, 45, -1043);
    for i in 0..3 {
        assert!(db.save_block(pos, &create_block_with_id(i as u32)));
        pos.x -= 8;
        pos.y += 523;
        pos.z += 100;
    }
    // flush to disk
    db.end_save();

    // Re-open: data must be loaded from the key-sorted file
    let mut db2 = DatabaseFiles::new(&tmp);
    let mut ret = vec![];
    db2.load_block(V3s16::new(3, 45, -1043), &mut ret);
    assert_eq!(ret, create_block_with_id(0));
    db2.load_block(V3s16::new(-13, 1091, -843), &mut ret);
    assert_eq!(ret, create_block_with_id(2));
    db2.load_block(V3s16::new(20, 715, -2897), &mut ret);
    assert_eq!(ret, vec![0u8; 0]);

    let mut list = vec![];
    db2.list_all_loadable_blocks(&mut list);
    assert_eq!(list.len(), 3);

    // Removal
    assert!(db2.delete_block(V3s16::new(3, 45, -1043)));
    db2.end_save();
    let mut db3 = DatabaseFiles::new(&tmp);
    let mut list = vec![];
    db3.list_all_loadable_blocks(&mut list);
    assert_eq!(list.len(), 2);

    let _ = std::fs::remove_dir_all(&tmp);
}
