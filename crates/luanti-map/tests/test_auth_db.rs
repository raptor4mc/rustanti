//! Auth database tests: files (auth.txt) and SQLite backends — create /
//! fetch / save / delete, persistence across reopen, list order conventions
//! (files ascending std::map order, SQLite ORDER BY name DESC), legacy and
//! SRP-format password field roundtrips.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::PathBuf;

use luanti_map::auth_db::{AuthDatabase, AuthDatabaseFiles, AuthDatabaseSqlite3, AuthEntry};

fn unique_dir(label: &str) -> PathBuf {
    let base = std::env::temp_dir();
    let dir = base.join(format!(
        "lvm_auth_db_{}_{}_{}",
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

fn entry(name: &str, password: &str, privileges: &[&str], last_login: i64) -> AuthEntry {
    AuthEntry {
        id: 0,
        name: name.to_string(),
        password: password.to_string(),
        privileges: privileges.iter().map(|s| s.to_string()).collect(),
        last_login,
    }
}

fn exercise_crud<T: AuthDatabase>(db: &mut T, list_order_desc: bool) {
    // (privileges order is not guaranteed on read — upstream SQLite has no
    // ORDER BY on the privilege query; compare as sorted sets where needed)
    // create
    let mut e = entry("celeron55", "#5#6#7", &["shout", "interact"], 1600000000);
    assert!(db.create_auth(&mut e));
    // create_auth writes back the id (SQLite autoincrement; files keeps 0/1)
    assert!(e.id != 0 || !list_order_desc, "created entry must get an id");

    let mut e2 = entry("nerzhul", "legacypassword", &["interact"], 1700000000);
    assert!(db.create_auth(&mut e2));

    // fetch
    let got = db.get_auth("celeron55").expect("auth exists");
    assert_eq!(got.name, "celeron55");
    assert_eq!(got.password, "#5#6#7", "SRP verifier string stored verbatim");
    let mut sorted = got.privileges.clone();
    sorted.sort();
    assert_eq!(sorted, vec!["interact".to_string(), "shout".to_string()]);
    assert_eq!(got.last_login, 1600000000);

    // save (update)
    let mut updated = entry("celeron55", "#new#salt#verifier", &["shout"], 1650000000);
    updated.id = got.id;
    assert!(db.save_auth(&updated));
    let got = db.get_auth("celeron55").expect("auth exists");
    assert_eq!(got.password, "#new#salt#verifier");
    assert_eq!(got.privileges, vec!["shout".to_string()]);
    assert_eq!(got.last_login, 1650000000);

    // list order
    let names = db.list_names();
    assert_eq!(names.len(), 2);
    if list_order_desc {
        assert_eq!(names, vec!["nerzhul".to_string(), "celeron55".to_string()]);
    } else {
        assert_eq!(names, vec!["celeron55".to_string(), "nerzhul".to_string()]);
    }

    // delete
    assert!(db.delete_auth("celeron55"));
    assert!(db.get_auth("celeron55").is_none());
    assert!(!db.delete_auth("celeron55"), "double delete must fail");
    assert_eq!(db.list_names(), vec!["nerzhul".to_string()]);
}

/// Files backend CRUD (auth.txt format), including the exact file bytes.
#[test]
fn test_files_backend_crud_and_file_format() {
    let dir = unique_dir("files");
    let mut db = AuthDatabaseFiles::new(&dir);

    exercise_crud(&mut db, false);

    // File bytes: std::map ascending order, colon-separated, one per line.
    // (exercise_crud deleted 'player'; rewrite a known state and check bytes.)
    let dir2 = unique_dir("files_bytes");
    let mut db2 = AuthDatabaseFiles::new(&dir2);
    let mut a = entry("zeta", "#5#6#7", &["shout", "interact"], 1600000000);
    db2.create_auth(&mut a);
    let mut b = entry("alpha", "legacypassword", &[], 1700000000);
    db2.create_auth(&mut b);

    let text = std::fs::read_to_string(dir2.join("auth.txt")).expect("auth.txt");
    assert_eq!(
        text,
        "alpha:legacypassword::1700000000\nzeta:#5#6#7:shout,interact:1600000000\n"
    );
}

/// Files backend: reading a pre-existing auth.txt (legacy + SRP style lines)
/// on construction.
#[test]
fn test_files_backend_read_existing() {
    let dir = unique_dir("files_read");
    std::fs::write(
        dir.join("auth.txt"),
        "legacy:plainhash:interact,shout:42\nsrp:#salt#verifier::0\n\n",
    )
    .expect("write auth.txt");

    let mut db = AuthDatabaseFiles::new(&dir);
    let a = db.get_auth("legacy").expect("exists");
    assert_eq!(a.password, "plainhash");
    assert_eq!(a.privileges, vec!["interact".to_string(), "shout".to_string()]);
    assert_eq!(a.last_login, 42);

    let b = db.get_auth("srp").expect("exists");
    assert_eq!(b.password, "#salt#verifier", "SRP verifier read verbatim");
    assert!(b.privileges.is_empty());

    // empty trailing line tolerated; no empty-name entry
    assert_eq!(db.list_names().len(), 2);
}

/// Files backend: persistence across reopen (reload from disk).
#[test]
fn test_files_backend_persistence_across_reopen() {
    let dir = unique_dir("files_reopen");
    {
        let mut db = AuthDatabaseFiles::new(&dir);
        let mut e = entry("keeper", "#5#6#7", &["shout"], 999);
        db.create_auth(&mut e);
    }
    let mut db2 = AuthDatabaseFiles::new(&dir);
    let got = db2.get_auth("keeper").expect("survives reopen");
    assert_eq!(got.password, "#5#6#7");
    assert_eq!(got.privileges, vec!["shout".to_string()]);
    assert_eq!(got.last_login, 999);

    // reload() re-reads the file: external edits become visible
    std::fs::write(dir.join("auth.txt"), "keeper:#new#hash:shout,privilege:1111\n")
        .expect("rewrite");
    db2.reload();
    let got = db2.get_auth("keeper").expect("after reload");
    assert_eq!(got.password, "#new#hash");
    assert_eq!(got.last_login, 1111);
}

/// SQLite backend CRUD + persistence across reopen.
#[test]
fn test_sqlite_backend_crud_reopen() {
    let dir = unique_dir("sqlite");
    {
        let mut db = AuthDatabaseSqlite3::new(&dir).expect("open");
        exercise_crud(&mut db, true);
    }

    // Reopen: the remaining entry persists with its privileges
    let mut db2 = AuthDatabaseSqlite3::new(&dir).expect("reopen");
    let got = db2.get_auth("nerzhul").expect("persists across reopen");
    assert_eq!(got.password, "legacypassword");
    assert_eq!(got.privileges, vec!["interact".to_string()]);
    assert_eq!(got.last_login, 1700000000);
}

/// SQLite: privileges are keyed by auth id — updating privileges for one user
/// never leaks into another (delete-cascade check).
#[test]
fn test_sqlite_privileges_isolated_and_cascaded() {
    let dir = unique_dir("sqlite_privs");
    let mut db = AuthDatabaseSqlite3::new(&dir).expect("open");

    let mut a = entry("alpha", "p1", &["shout"], 1);
    db.create_auth(&mut a);
    let mut b = entry("beta", "p2", &["interact"], 2);
    db.create_auth(&mut b);
    assert_ne!(a.id, b.id);

    // update alpha's privileges: beta keeps theirs
    let mut a2 = entry("alpha", "p1", &["fast"], 1);
    a2.id = a.id;
    db.save_auth(&a2);

    assert_eq!(
        db.get_auth("alpha").expect("alpha").privileges,
        vec!["fast".to_string()]
    );
    assert_eq!(
        db.get_auth("beta").expect("beta").privileges,
        vec!["interact".to_string()]
    );

    // delete alpha cascades its privileges away
    assert!(db.delete_auth("alpha"));
    assert!(db.get_auth("alpha").is_none());
    assert_eq!(
        db.get_auth("beta").expect("beta").privileges,
        vec!["interact".to_string()]
    );
}
