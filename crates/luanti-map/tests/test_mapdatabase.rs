//! Port of upstream unittest/test_mapdatabase.cpp (1:1).

// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later

#![allow(clippy::unwrap_used, clippy::expect_used)]

use luanti_map::database::{
    get_block_as_integer, get_integer_as_block, Database, DatabaseDummy, DatabaseFiles, DatabaseSqlite3,
    MapDatabase,
};
use luanti_map::irr_math::V3s16;

/// Per-backend order-sensitive save/load/list/remove run
/// (`runTestsForCurrentDB`).
fn run_tests_for_current_db<D: MapDatabase>(db: &mut D, test_data: &[u8]) {
    // testSave
    {
        db.begin_save();
        assert!(db.save_block(V3s16::new(1, 2, 3), b"wrong wrong wrong"));
        // overwriting is valid too
        assert!(db.save_block(V3s16::new(1, 2, 3), test_data));
        db.end_save();
    }

    // testLoad
    {
        db.begin_save();
        let mut dest: Vec<u8> = vec![];

        // successful load
        db.load_block(V3s16::new(1, 2, 3), &mut dest);
        assert!(!dest.is_empty());
        assert_eq!(dest, test_data);

        // failed load
        let pp = [
            V3s16::new(1, 2, 4),
            V3s16::new(0, 0, 0),
            V3s16::new(-1, -2, -3),
        ];
        for p in pp {
            dest = b"not empty".to_vec();
            db.load_block(p, &mut dest);
            assert!(dest.is_empty());
        }
        db.end_save();
    }

    // testList(1)
    {
        db.begin_save();
        let mut dest: Vec<V3s16> = vec![];
        db.list_all_loadable_blocks(&mut dest);
        assert_eq!(dest.len(), 1);
        assert_eq!(dest[0], V3s16::new(1, 2, 3));
        db.end_save();
    }

    // testRemove
    {
        db.begin_save();
        // successful remove
        assert!(db.delete_block(V3s16::new(1, 2, 3)));
        db.end_save();
    }

    // testList(0)
    {
        db.begin_save();
        let mut dest: Vec<V3s16> = vec![];
        db.list_all_loadable_blocks(&mut dest);
        assert_eq!(dest.len(), 0);
        db.end_save();
    }
}

fn make_test_data() -> Vec<u8> {
    let mut test_data = Vec::new();
    for c in (0..=255u8).rev() {
        test_data.push(c);
    }
    assert!(!test_data.is_empty());
    test_data
}

/// TestMapDatabase::testMapDatabaseDummy
#[test]
fn test_map_database_dummy() {
    let mut db = DatabaseDummy::default();
    let test_data = make_test_data();
    run_tests_for_current_db(&mut db, &test_data);
}

/// TestMapDatabase::testMapDatabaseSQLite3
#[test]
fn test_map_database_sqlite3() {
    let tmp = std::env::temp_dir().join(format!("luanti_test_sqlite3_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let mut db = DatabaseSqlite3::new(&tmp);
    let test_data = make_test_data();
    run_tests_for_current_db(&mut db, &test_data);
    let _ = std::fs::remove_dir_all(&tmp);
}

/// Files backend (LightVela adaptation): same order-sensitive sequence plus
/// persistence across reopen.
#[test]
fn test_map_database_files() {
    let tmp = std::env::temp_dir().join(format!("luanti_test_files_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let test_data = make_test_data();

    {
        let mut db = DatabaseFiles::new(&tmp);
        run_tests_for_current_db(&mut db, &test_data);
        // leave one block for the persistence check
        db.begin_save();
        assert!(db.save_block(V3s16::new(1, 2, 3), &test_data));
        db.end_save();
    }

    // Re-open: data must survive (key-sorted Settings-style file)
    {
        let mut db = DatabaseFiles::new(&tmp);
        let mut dest: Vec<u8> = vec![];
        db.load_block(V3s16::new(1, 2, 3), &mut dest);
        assert_eq!(dest, test_data);
    }

    let _ = std::fs::remove_dir_all(&tmp);
}

/// TestMapDatabase::testPositionEncoding — 20 assertions.
#[test]
fn test_position_encoding() {
    // Unit vectors and extremes
    assert_eq!(get_block_as_integer(V3s16::new(0, 0, 0)), 0);
    assert_eq!(get_block_as_integer(V3s16::new(1, 0, 0)), 1);
    assert_eq!(get_block_as_integer(V3s16::new(0, 1, 0)), 0x1000);
    assert_eq!(get_block_as_integer(V3s16::new(0, 0, 1)), 0x1000000);
    assert_eq!(get_block_as_integer(V3s16::new(-1, 0, 0)), -1);
    assert_eq!(get_block_as_integer(V3s16::new(0, -1, 0)), -0x1000);
    assert_eq!(get_block_as_integer(V3s16::new(0, 0, -1)), -0x1000000);
    assert_eq!(
        get_block_as_integer(V3s16::new(2047, 2047, 2047)),
        0x7FF7FF7FF
    );
    assert_eq!(
        get_block_as_integer(V3s16::new(-2048, -2048, -2048)),
        -0x800800800
    );
    assert_eq!(
        get_block_as_integer(V3s16::new(-123, 456, -789)),
        -0x314e3807b
    );

    assert_eq!(get_integer_as_block(0), V3s16::new(0, 0, 0));
    assert_eq!(get_integer_as_block(1), V3s16::new(1, 0, 0));
    assert_eq!(get_integer_as_block(0x1000), V3s16::new(0, 1, 0));
    assert_eq!(get_integer_as_block(0x1000000), V3s16::new(0, 0, 1));
    assert_eq!(get_integer_as_block(-1), V3s16::new(-1, 0, 0));
    assert_eq!(get_integer_as_block(-0x1000), V3s16::new(0, -1, 0));
    assert_eq!(get_integer_as_block(-0x1000000), V3s16::new(0, 0, -1));
    assert_eq!(
        get_integer_as_block(0x7FF7FF7FF),
        V3s16::new(2047, 2047, 2047)
    );
    assert_eq!(
        get_integer_as_block(-0x800800800),
        V3s16::new(-2048, -2048, -2048)
    );
    assert_eq!(
        get_integer_as_block(-0x314e3807b),
        V3s16::new(-123, 456, -789)
    );
}
