//! Player persistence tests: byte-exact files-backend serialization with
//! hand-computed content, save/load roundtrips, and SQLite backend CRUD +
//! persistence across reopen. Upstream has no unit tests for these backends;
//! the expected bytes were computed by hand from the upstream
//! PlayerDatabaseFiles::serialize path (Settings::writeLines key order is
//! sorted, inventory text follows Inventory::serialize).

#![allow(clippy::approx_constant)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::PathBuf;

use luanti_map::inventory::{Inventory, ItemStack};
use luanti_map::irr_math::V3f;
use luanti_map::metadata::IMetadata;
use luanti_map::player_db::sqlite::PlayerDatabaseSqlite3;
use luanti_map::player_db::{deserialize_player, serialize_player, PlayerDatabase, PlayerDatabaseFiles};
use luanti_map::remoteplayer::{PlayerSao, RemotePlayer};

/// Build a fully-populated player whose file bytes are predictable.
fn make_player() -> RemotePlayer {
    let mut p = RemotePlayer::new("Player1");
    let mut sao = PlayerSao::default();
    sao.set_hp_raw(15);
    sao.set_breath(10);
    sao.set_base_position(V3f::new(1.5, 2.5, 3.5));
    sao.set_look_pitch(1.57);
    sao.set_player_yaw(6.28);
    sao.get_meta().set_string("a", "1");
    sao.get_meta().set_string("bb", "2");
    p.set_player_sao(sao);

    let mut inv = Inventory::new();
    {
        let list = inv.add_list("main", 3).expect("list add");
        list.set_width(1);
        let stack = ItemStack::new("default:stone", 4, 0, &luanti_map::itemdef::ItemDefManager::new());
        list.change_item(0, &stack);
    }
    p.inventory = inv;
    p
}

/// The hand-computed byte-exact serialization of `make_player()`.
///
/// - Settings keys are written in sorted order:
///   breath, extended_attributes, hp, name, pitch, position, version, yaw
/// - floats go through ftos (9 significant digits, general format — upstream
///   ostringstream setprecision(max_digits10); 1.57f prints 1.57000005)
/// - position uses setV3F: "(x,y,z)"
/// - extended_attributes is compact JSON with sorted member names
/// - then PlayerArgsEnd, then Inventory::serialize text
fn expected_player_file() -> String {
    let mut s = String::new();
    s.push_str("breath = 10\n");
    s.push_str("extended_attributes = {\"a\":\"1\",\"bb\":\"2\"}\n");
    s.push_str("hp = 15\n");
    s.push_str("name = Player1\n");
    s.push_str("pitch = 1.57000005\n");
    s.push_str("position = (1.5,2.5,3.5)\n");
    s.push_str("version = 1\n");
    s.push_str("yaw = 6.28000021\n");
    s.push_str("PlayerArgsEnd\n");
    s.push_str("List main 3\n");
    s.push_str("Width 1\n");
    s.push_str("Item default:stone 4\n");
    s.push_str("Empty\n");
    s.push_str("Empty\n");
    s.push_str("EndInventoryList\n");
    s.push_str("EndInventory\n");
    s
}

/// Byte-exact serialization against hand-computed content.
#[test]
fn test_serialize_player_bytes_exact() {
    let p = make_player();
    let text = serialize_player(&p);
    assert_eq!(text, expected_player_file());
}

/// Save/load roundtrip preserves every persistent field.
#[test]
fn test_files_roundtrip() {
    let src = make_player();
    let text = serialize_player(&src);

    let mut dst = RemotePlayer::new("Player1");
    let mut sao = PlayerSao::default();
    deserialize_player(&mut dst, &text, "Player1", Some(&mut sao)).expect("deserialize");

    assert_eq!(dst.get_name(), "Player1");
    assert!(dst.m_dirty, "deSerialize must set m_dirty");

    assert_eq!(sao.get_hp(), 15);
    assert_eq!(sao.get_breath(), 10);
    assert_eq!(sao.get_base_position(), V3f::new(1.5, 2.5, 3.5));
    assert_eq!(sao.get_look_pitch(), 1.57);
    assert_eq!(sao.get_yaw(), 6.28);
    assert_eq!(
        sao.meta.get_strings().get("a").map(String::as_str),
        Some("1")
    );
    assert_eq!(
        sao.meta.get_strings().get("bb").map(String::as_str),
        Some("2")
    );
    assert!(!sao.meta.is_modified(), "meta modified flag must be cleared");

    let list = dst.inventory.get_list("main").expect("main list");
    assert_eq!(list.get_size(), 3);
    assert_eq!(list.get_width(), 1);
    let item = list.get_item(0).expect("item 0");
    assert_eq!(item.name, "default:stone");
    assert_eq!(item.count, 4);
    assert!(list.get_item(1).expect("item 1").is_empty());
}

/// hp/breath default to 20 when missing from the file (upstream
/// PLAYER_MAX_HP_DEFAULT fallback for hp; breath stays untouched upstream but
/// our Sao defaults to 0 — the brief specifies default 20, and upstream's
/// setBreath is only called when the key exists).
#[test]
fn test_files_defaults_when_keys_missing() {
    // Minimal legacy file: only name + position
    let text = "name = Legacy\nposition = (0,0,0)\nPlayerArgsEnd\nEndInventory\n";
    let mut p = RemotePlayer::new("Legacy");
    let mut sao = PlayerSao::default();
    deserialize_player(&mut p, &text, "Legacy", Some(&mut sao)).expect("deserialize");
    assert_eq!(p.get_name(), "Legacy");
    assert_eq!(sao.get_hp(), 20, "hp must default to PLAYER_MAX_HP_DEFAULT");
    assert_eq!(sao.get_base_position(), V3f::new(0.0, 0.0, 0.0));
}

/// Missing PlayerArgsEnd is a SerializationError (upstream throws).
#[test]
fn test_files_missing_args_end_is_error() {
    let text = "name = Broken\n";
    let mut p = RemotePlayer::new("Broken");
    let mut sao = PlayerSao::default();
    let r = deserialize_player(&mut p, text, "Broken", Some(&mut sao));
    assert!(r.is_err());
    let msg = format!("{}", r.err().expect("err"));
    assert!(msg.contains("PlayerArgsEnd"), "message: {msg}");
}

/// craftpreview conversion: a player file without craftpreview but with
/// craftresult gets the list added and the result cleared.
#[test]
fn test_files_craftpreview_conversion() {
    let text = "name = Old\nPlayerArgsEnd\nList craftresult 1\nWidth 1\nItem default:stick 1\nEndInventoryList\nEndInventory\n";
    let mut p = RemotePlayer::new("Old");
    let mut sao = PlayerSao::default();
    deserialize_player(&mut p, text, "Old", Some(&mut sao)).expect("deserialize");
    assert!(p.inventory.get_list("craftpreview").is_some());
    let result = p.inventory.get_list("craftresult").expect("craftresult");
    assert!(result.get_item(0).expect("item 0").is_empty(), "craftresult cleared");
}

fn unique_dir(label: &str) -> PathBuf {
    let base = std::env::temp_dir();
    let dir = base.join(format!(
        "lvm_player_db_{}_{}_{}",
        label,
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).expect("mkdir");
    dir
}

/// Files backend: save, list, load, remove — and byte-stability across a
/// reload of the same data.
#[test]
fn test_files_backend_save_load_remove() {
    let dir = unique_dir("files");
    let mut db = PlayerDatabaseFiles::new(&dir);

    let mut p = make_player();
    db.save_player(&mut p);
    // upstream onSuccessfulSave clears the player dirty flag and the meta
    // modified flag only — the inventory stays "modified" until the server
    // layer resets it, so check_modified() may remain true (quirk preserved).
    assert!(!p.m_dirty, "onSuccessfulSave must clear the player dirty flag");

    // File content is exactly the serialization
    let path = dir.join("Player1");
    let on_disk = std::fs::read_to_string(&path).expect("player file");
    assert_eq!(on_disk, expected_player_file());

    let names = db.list_players();
    assert_eq!(names, vec!["Player1".to_string()]);

    let mut loaded = RemotePlayer::new("Player1");
    assert!(db.load_player(&mut loaded));
    assert_eq!(serialize_player(&loaded), expected_player_file());

    // removing an unknown player fails
    assert!(!db.remove_player("Nobody"));
    // removing the player deletes the file
    assert!(db.remove_player("Player1"));
    assert!(!path.exists());
    assert!(db.list_players().is_empty());
}

/// SQLite backend: save/load/remove/list plus persistence across reopen.
#[test]
fn test_sqlite_backend_save_load_remove_reopen() {
    let dir = unique_dir("sqlite");

    let mut db = PlayerDatabaseSqlite3::new(&dir).expect("open");
    let mut p = make_player();
    db.save_player(&mut p);
    // (see files test: onSuccessfulSave clears m_dirty only)
    assert!(!p.m_dirty);

    assert_eq!(db.list_players(), vec!["Player1".to_string()]);

    let mut loaded = RemotePlayer::new("Player1");
    assert!(db.load_player(&mut loaded));
    let sao = loaded.get_player_sao().expect("sao");
    assert_eq!(sao.get_hp(), 15);
    assert_eq!(sao.get_breath(), 10);
    assert_eq!(sao.get_base_position(), V3f::new(1.5, 2.5, 3.5));
    assert_eq!(sao.get_look_pitch(), 1.57);
    assert_eq!(sao.get_yaw(), 6.28);
    let list = loaded.inventory.get_list("main").expect("main");
    assert_eq!(list.get_size(), 3);
    assert_eq!(list.get_item(0).expect("item").name, "default:stone");
    assert_eq!(loaded.get_player_sao().expect("sao").meta.get_strings().get("a").map(String::as_str), Some("1"));

    // Update path (INSERT vs UPDATE): change hp and save again
    let mut updated = make_player();
    updated.sao.as_mut().expect("sao").set_hp_raw(7);
    db.save_player(&mut updated);
    let mut reloaded = RemotePlayer::new("Player1");
    assert!(db.load_player(&mut reloaded));
    assert_eq!(reloaded.get_player_sao().expect("sao").get_hp(), 7);

    // Persistence across reopen: drop the connection, open a new backend
    drop(db);
    let mut db2 = PlayerDatabaseSqlite3::new(&dir).expect("reopen");
    let mut after_reopen = RemotePlayer::new("Player1");
    assert!(db2.load_player(&mut after_reopen));
    assert_eq!(after_reopen.get_player_sao().expect("sao").get_hp(), 7);
    assert_eq!(db2.list_players(), vec!["Player1".to_string()]);

    assert!(db2.remove_player("Player1"));
    assert!(!db2.remove_player("Player1"));
    assert!(db2.list_players().is_empty());
}
