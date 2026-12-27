//! MapDatabase (upstream: src/database.{h,cpp}) with the Dummy, Files and
//! SQLite3 backends (upstream: src/database/database-dummy.cpp,
//! database-sqlite3.cpp — the files backend is a LightVela-port adaptation
//! storing blocks in a Settings-style key-sorted file, since upstream has no
//! MapDatabase files backend in this codebase version).

// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2013 celeron55, Perttu Ahola <celeron55@gmail.com>

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use crate::irr_math::V3s16;
use crate::serialization::SerializationError;

/// The position encoding is a bit messed up because negative values were not
/// taken into account. But this also maps 0,0,0 to 0, which is nice, and we
/// mostly need forward encoding in Luanti.
///
/// `MapDatabase::getBlockAsInteger`
pub fn get_block_as_integer(pos: V3s16) -> i64 {
    ((pos.z as i64) << 24) + ((pos.y as i64) << 12) + pos.x as i64
}

/// `MapDatabase::getIntegerAsBlock`
pub fn get_integer_as_block(i: i64) -> V3s16 {
    // Offset so that all negative coordinates become non-negative
    let i = i + 0x800800800;
    // Which is now easier to decode using simple bit masks:
    V3s16::new(
        ((i & 0xFFF) - 0x800) as i16,
        (((i >> 12) & 0xFFF) - 0x800) as i16,
        (((i >> 24) & 0xFFF) - 0x800) as i16,
    )
}

/// `Database` — base database interface.
pub trait Database {
    fn begin_save(&mut self) {}
    fn end_save(&mut self) {}

    /// @return true if database connection is open
    fn initialized(&self) -> bool {
        true
    }

    /// Open and initialize the database if needed
    fn verify_database(&mut self) {}
}

/// `MapDatabase`
pub trait MapDatabase: Database {
    fn save_block(&mut self, pos: V3s16, data: &[u8]) -> bool;
    /// On miss, the output is cleared (upstream semantics).
    fn load_block(&mut self, pos: V3s16, block: &mut Vec<u8>);
    fn delete_block(&mut self, pos: V3s16) -> bool;
    fn list_all_loadable_blocks(&mut self, dst: &mut Vec<V3s16>);

    fn get_block_as_integer(&self, pos: V3s16) -> i64 {
        get_block_as_integer(pos)
    }

    fn get_integer_as_block(&self, i: i64) -> V3s16 {
        get_integer_as_block(i)
    }
}

/*
    Dummy backend
*/

/// `Database_Dummy` (map part only; upstream also carries player/auth/mod
/// storage which live in separate modules in this port).
#[derive(Default)]
pub struct DatabaseDummy {
    m_database: HashMap<i64, Vec<u8>>,
}

impl Database for DatabaseDummy {}

impl MapDatabase for DatabaseDummy {
    fn save_block(&mut self, pos: V3s16, data: &[u8]) -> bool {
        self.m_database.insert(get_block_as_integer(pos), data.to_vec());
        true
    }

    fn load_block(&mut self, pos: V3s16, block: &mut Vec<u8>) {
        let i = get_block_as_integer(pos);
        match self.m_database.get(&i) {
            Some(d) => *block = d.clone(),
            None => block.clear(),
        }
    }

    fn delete_block(&mut self, pos: V3s16) -> bool {
        self.m_database.remove(&get_block_as_integer(pos)).is_some()
    }

    fn list_all_loadable_blocks(&mut self, dst: &mut Vec<V3s16>) {
        for &k in self.m_database.keys() {
            dst.push(get_integer_as_block(k));
        }
    }
}

/*
    Files backend
*/

/// Files map-database backend (LightVela port adaptation). Blocks are stored
/// in a single Settings-style file whose keys (`block_<pos-integer>`) are
/// written in sorted order, values hex-encoded.
pub struct DatabaseFiles {
    path: PathBuf,
    m_database: BTreeMap<i64, Vec<u8>>,
    m_dirty: bool,
}

impl DatabaseFiles {
    pub fn new(savedir: &Path) -> Self {
        let _ = std::fs::create_dir_all(savedir);
        DatabaseFiles {
            path: savedir.join("mapblocks.txt"),
            m_database: BTreeMap::new(),
            m_dirty: false,
        }
    }

    /// Load the settings-style file (called lazily on first access).
    fn ensure_loaded(&mut self) {
        if self.m_dirty {
            return; // already have in-memory data
        }
        if self.m_database.is_empty() {
            if let Ok(text) = std::fs::read_to_string(&self.path) {
                for line in text.lines() {
                    if let Some(eq) = line.find('=') {
                        let key = line[..eq].trim();
                        let value = line[eq + 1..].trim();
                        if let Some(k) = key.strip_prefix("block_") {
                            if let (Ok(k), Ok(v)) = (k.parse::<i64>(), hex_decode(value)) {
                                self.m_database.insert(k, v);
                            }
                        }
                    }
                }
            }
        }
    }
}

impl Database for DatabaseFiles {
    fn begin_save(&mut self) {}

    fn end_save(&mut self) {
        if !self.m_dirty {
            return;
        }
        // Settings-style output, key-sorted (BTreeMap iteration order).
        let mut out = String::new();
        for (k, v) in &self.m_database {
            out.push_str(&format!("block_{} = {}\n", k, hex_encode(v)));
        }
        if std::fs::write(&self.path, out).is_ok() {
            self.m_dirty = false;
        }
    }
}

impl MapDatabase for DatabaseFiles {
    fn save_block(&mut self, pos: V3s16, data: &[u8]) -> bool {
        self.ensure_loaded();
        self.m_database
            .insert(get_block_as_integer(pos), data.to_vec());
        self.m_dirty = true;
        true
    }

    fn load_block(&mut self, pos: V3s16, block: &mut Vec<u8>) {
        self.ensure_loaded();
        match self.m_database.get(&get_block_as_integer(pos)) {
            Some(d) => *block = d.clone(),
            None => block.clear(),
        }
    }

    fn delete_block(&mut self, pos: V3s16) -> bool {
        self.ensure_loaded();
        let removed = self.m_database.remove(&get_block_as_integer(pos)).is_some();
        if removed {
            self.m_dirty = true;
        }
        removed
    }

    fn list_all_loadable_blocks(&mut self, dst: &mut Vec<V3s16>) {
        self.ensure_loaded();
        for &k in self.m_database.keys() {
            dst.push(get_integer_as_block(k));
        }
    }
}

fn hex_encode(data: &[u8]) -> String {
    let mut s = String::with_capacity(data.len() * 2);
    for b in data {
        s.push_str(&format!("{:02x}", b));
    }
    s
}

fn hex_decode(s: &str) -> Result<Vec<u8>, ()> {
    if s.len() % 2 != 0 {
        return Err(());
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).map_err(|_| ()))
        .collect()
}

/*
    SQLite3 backend
*/

/// `MapDatabaseSQLite3`
pub struct DatabaseSqlite3 {
    conn: Option<rusqlite::Connection>,
    savedir: PathBuf,
    /// false when the legacy `blocks(pos INT, data BLOB)` schema is detected
    m_new_format: bool,
}

impl DatabaseSqlite3 {
    pub fn new(savedir: &Path) -> Self {
        DatabaseSqlite3 {
            conn: None,
            savedir: savedir.to_path_buf(),
            m_new_format: true,
        }
    }

    fn connect(&mut self) -> Result<(), SerializationError> {
        if self.conn.is_some() {
            return Ok(());
        }
        let _ = std::fs::create_dir_all(&self.savedir);
        let path = self.savedir.join("map.sqlite");
        let conn = rusqlite::Connection::open(&path).map_err(|e| {
            SerializationError::Serialization(format!("Failed to open database: {e}"))
        })?;

        // Create the table if needed. Note: before 5.12.0 the format was
        // blocks(pos INT, data BLOB); detect the legacy schema here.
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS `blocks` (
                `x` INTEGER,
                `y` INTEGER,
                `z` INTEGER,
                `data` BLOB NOT NULL,
                PRIMARY KEY (`x`, `z`, `y`)
            );",
        )
        .map_err(|e| {
            SerializationError::Serialization(format!("Failed to create database table: {e}"))
        })?;

        // checkColumn("blocks", "z")
        self.m_new_format = Self::check_column(&conn, "blocks", "z");

        self.conn = Some(conn);
        Ok(())
    }

    fn check_column(conn: &rusqlite::Connection, table: &str, column: &str) -> bool {
        let Ok(mut stmt) = conn.prepare(&format!("PRAGMA table_info(`{table}`)")) else {
            return false;
        };
        let Ok(rows) = stmt.query_map([], |row| row.get::<_, String>(1)) else {
            return false;
        };
        for row in rows {
            if let Ok(name) = row {
                if name == column {
                    return true;
                }
            }
        }
        false
    }
}

impl Database for DatabaseSqlite3 {
    fn verify_database(&mut self) {
        let _ = self.connect();
    }
}

impl MapDatabase for DatabaseSqlite3 {
    fn save_block(&mut self, pos: V3s16, data: &[u8]) -> bool {
        if self.connect().is_err() {
            return false;
        }
        let conn = self.conn.as_ref().unwrap_or_else(|| unreachable!());
        conn.execute(
            "REPLACE INTO `blocks` (`x`, `y`, `z`, `data`) VALUES (?, ?, ?, ?)",
            rusqlite::params![pos.x as i64, pos.y as i64, pos.z as i64, data],
        )
        .is_ok()
    }

    fn load_block(&mut self, pos: V3s16, block: &mut Vec<u8>) {
        block.clear();
        if self.connect().is_err() {
            return;
        }
        let conn = self.conn.as_ref().unwrap_or_else(|| unreachable!());
        if self.m_new_format {
            let Ok(mut stmt) = conn.prepare(
                "SELECT `data` FROM `blocks` WHERE `x` = ? AND `y` = ? AND `z` = ? LIMIT 1",
            ) else {
                return;
            };
            let Ok(mut rows) =
                stmt.query(rusqlite::params![pos.x as i64, pos.y as i64, pos.z as i64])
            else {
                return;
            };
            if let Ok(Some(row)) = rows.next() {
                if let Ok(data) = row.get::<_, Vec<u8>>(0) {
                    *block = data;
                }
            }
        } else {
            let Ok(mut stmt) =
                conn.prepare("SELECT `data` FROM `blocks` WHERE `pos` = ? LIMIT 1")
            else {
                return;
            };
            let Ok(mut rows) = stmt.query(rusqlite::params![get_block_as_integer(pos)]) else {
                return;
            };
            if let Ok(Some(row)) = rows.next() {
                if let Ok(data) = row.get::<_, Vec<u8>>(0) {
                    *block = data;
                }
            }
        }
    }

    fn delete_block(&mut self, pos: V3s16) -> bool {
        if self.connect().is_err() {
            return false;
        }
        let conn = self.conn.as_ref().unwrap_or_else(|| unreachable!());
        if self.m_new_format {
            conn.execute(
                "DELETE FROM `blocks` WHERE `x` = ? AND `y` = ? AND `z` = ?",
                rusqlite::params![pos.x as i64, pos.y as i64, pos.z as i64],
            )
            .is_ok()
        } else {
            conn.execute(
                "DELETE FROM `blocks` WHERE `pos` = ?",
                rusqlite::params![get_block_as_integer(pos)],
            )
            .is_ok()
        }
    }

    fn list_all_loadable_blocks(&mut self, dst: &mut Vec<V3s16>) {
        if self.connect().is_err() {
            return;
        }
        let conn = self.conn.as_ref().unwrap_or_else(|| unreachable!());
        if self.m_new_format {
            let Ok(mut stmt) = conn.prepare("SELECT `x`, `y`, `z` FROM `blocks`") else {
                return;
            };
            let Ok(rows) = stmt.query_map([], |row| {
                Ok(V3s16::new(
                    row.get::<_, i64>(0)? as i16,
                    row.get::<_, i64>(1)? as i16,
                    row.get::<_, i64>(2)? as i16,
                ))
            }) else {
                return;
            };
            for row in rows {
                if let Ok(p) = row {
                    dst.push(p);
                }
            }
        } else {
            let Ok(mut stmt) = conn.prepare("SELECT `pos` FROM `blocks`") else {
                return;
            };
            let Ok(rows) = stmt.query_map([], |row| row.get::<_, i64>(0)) else {
                return;
            };
            for row in rows {
                if let Ok(pos) = row {
                    dst.push(get_integer_as_block(pos));
                }
            }
        }
    }
}
