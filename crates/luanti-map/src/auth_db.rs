//! Port of `AuthDatabaseFiles` (upstream database/database-files.cpp) and
//! `AuthDatabaseSQLite3` (upstream database/database-sqlite3.cpp), plus
//! `AuthEntry` / `AuthDatabase` from database/database.h.
//!
//! Password field conventions: the field is stored verbatim by both backends.
//! Upstream's auth layer either writes the legacy hashed password (a bare
//! token) or the SRP verifier string in the `#<salt>#<verifier>` format; the
//! database layer never interprets it. `listNames` order differs per backend
//! exactly as upstream: files iterates a std::map (ascending), SQLite orders
//! by `name DESC`.

// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2017 nerzhul, Loic Blot <loic.blot@unix-experience.fr>

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use rusqlite::Connection;

use crate::serialization::SerializationError;

/// `AuthEntry` (upstream database.h)
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AuthEntry {
    pub id: u64,
    pub name: String,
    pub password: String,
    pub privileges: Vec<String>,
    pub last_login: i64,
}

/// `AuthDatabase` (upstream database.h)
pub trait AuthDatabase {
    fn get_auth(&mut self, name: &str) -> Option<AuthEntry>;
    fn save_auth(&mut self, auth_entry: &AuthEntry) -> bool;
    fn create_auth(&mut self, auth_entry: &mut AuthEntry) -> bool;
    fn delete_auth(&mut self, name: &str) -> bool;
    fn list_names(&mut self) -> Vec<String>;
    fn reload(&mut self);
}

/// `AuthDatabaseFiles` — `auth.txt` in the world directory.
pub struct AuthDatabaseFiles {
    savedir: PathBuf,
    /// upstream: std::map<std::string, AuthEntry> (ordered)
    m_auth_list: BTreeMap<String, AuthEntry>,
}

fn split_privileges(s: &str) -> Vec<String> {
    if s.is_empty() {
        return Vec::new();
    }
    // str_split(line, ','): upstream keeps empty tokens out (str_split drops
    // them); emulate with filter on empty parts.
    s.split(',').filter(|p| !p.is_empty()).map(|p| p.to_string()).collect()
}

impl AuthDatabaseFiles {
    /// `AuthDatabaseFiles::AuthDatabaseFiles(savedir)` — reads the auth file.
    pub fn new(savedir: &Path) -> Self {
        let mut db = AuthDatabaseFiles {
            savedir: savedir.to_path_buf(),
            m_auth_list: BTreeMap::new(),
        };
        db.read_auth_file();
        db
    }

    /// `AuthDatabaseFiles::readAuthFile`
    fn read_auth_file(&mut self) -> bool {
        let path = self.savedir.join("auth.txt");
        let Ok(text) = std::fs::read_to_string(&path) else {
            return false;
        };
        self.m_auth_list.clear();
        for line in text.lines() {
            let parts: Vec<&str> = line.split(':').collect();
            if parts.len() < 3 {
                // also: empty line at end
                continue;
            }
            let name = parts[0].to_string();
            let password = parts[1].to_string();
            let privileges = split_privileges(parts[2]);
            let last_login = if parts.len() > 3 {
                // atol()
                parts[3]
                    .split(|c: char| !c.is_ascii_digit() && c != '-' && c != '+')
                    .next()
                    .and_then(|s| s.parse::<i64>().ok())
                    .unwrap_or_else(|| {
                        // atol stops at first non-digit; approximate with
                        // leading parse
                        0
                    })
            } else {
                0
            };

            self.m_auth_list.insert(
                name.clone(),
                AuthEntry {
                    id: 1,
                    name,
                    password,
                    privileges,
                    last_login,
                },
            );
        }
        true
    }

    /// `AuthDatabaseFiles::writeAuthFile`
    fn write_auth_file(&self) -> bool {
        let path = self.savedir.join("auth.txt");
        let mut output = String::new();
        for auth_entry in self.m_auth_list.values() {
            output.push_str(&auth_entry.name);
            output.push(':');
            output.push_str(&auth_entry.password);
            output.push(':');
            output.push_str(&auth_entry.privileges.join(","));
            output.push(':');
            output.push_str(&auth_entry.last_login.to_string());
            output.push('\n');
        }
        if std::fs::write(&path, output).is_err() {
            // infostream << "Failed to write " << path
            return false;
        }
        true
    }
}

impl AuthDatabase for AuthDatabaseFiles {
    /// `AuthDatabaseFiles::getAuth`
    fn get_auth(&mut self, name: &str) -> Option<AuthEntry> {
        self.m_auth_list.get(name).cloned()
    }

    /// `AuthDatabaseFiles::saveAuth` — replaces and rewrites the file
    fn save_auth(&mut self, auth_entry: &AuthEntry) -> bool {
        self.m_auth_list
            .insert(auth_entry.name.clone(), auth_entry.clone());

        // save entire file
        self.write_auth_file()
    }

    /// `AuthDatabaseFiles::createAuth`
    fn create_auth(&mut self, auth_entry: &mut AuthEntry) -> bool {
        self.m_auth_list
            .insert(auth_entry.name.clone(), auth_entry.clone());

        // save entire file
        self.write_auth_file()
    }

    /// `AuthDatabaseFiles::deleteAuth`
    fn delete_auth(&mut self, name: &str) -> bool {
        if self.m_auth_list.remove(name).is_none() {
            // did not delete anything -> hadn't existed
            return false;
        }
        self.write_auth_file()
    }

    /// `AuthDatabaseFiles::listNames` — std::map iteration order (ascending)
    fn list_names(&mut self) -> Vec<String> {
        self.m_auth_list.keys().cloned().collect()
    }

    /// `AuthDatabaseFiles::reload`
    fn reload(&mut self) {
        self.read_auth_file();
    }
}

/// `AuthDatabaseSQLite3`
pub struct AuthDatabaseSqlite3 {
    conn: Option<Connection>,
}

impl AuthDatabaseSqlite3 {
    /// `AuthDatabaseSQLite3(savedir, "auth")` — auth.sqlite in the world dir
    pub fn new(savedir: &Path) -> Result<Self, SerializationError> {
        std::fs::create_dir_all(savedir).map_err(|e| {
            SerializationError::Serialization(format!("Failed to create save dir: {e}"))
        })?;
        let conn = Connection::open(savedir.join("auth.sqlite")).map_err(|e| {
            SerializationError::Serialization(format!("Failed to open database: {e}"))
        })?;
        // `createDatabase`
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS `auth` (
                `id` INTEGER PRIMARY KEY AUTOINCREMENT,
                `name` TEXT UNIQUE NOT NULL,
                `password` TEXT NOT NULL,
                `last_login` INTEGER NOT NULL DEFAULT 0
            );
            CREATE TABLE IF NOT EXISTS `user_privileges` (
                `id` INTEGER,
                `privilege` TEXT,
                PRIMARY KEY (id, privilege)
                CONSTRAINT fk_id FOREIGN KEY (id) REFERENCES auth (id) ON DELETE CASCADE
            );
            PRAGMA foreign_keys = ON;",
        )
        .map_err(|e| {
            SerializationError::Serialization(format!("Failed to create auth tables: {e}"))
        })?;
        Ok(AuthDatabaseSqlite3 { conn: Some(conn) })
    }

    fn conn(&mut self) -> &mut Connection {
        self.conn.as_mut().unwrap_or_else(|| panic!("auth database not open"))
    }

    /// `AuthDatabaseSQLite3::writePrivileges`
    fn write_privileges(&mut self, auth_entry: &AuthEntry) {
        let _ = self
            .conn()
            .execute("DELETE FROM `user_privileges` WHERE `id` = ?", [auth_entry.id as i64]);
        for privilege in &auth_entry.privileges {
            let _ = self.conn().execute(
                "INSERT OR IGNORE INTO `user_privileges` (id, privilege) VALUES (?, ?)",
                rusqlite::params![auth_entry.id as i64, privilege],
            );
        }
    }
}

impl AuthDatabase for AuthDatabaseSqlite3 {
    /// `AuthDatabaseSQLite3::getAuth`
    fn get_auth(&mut self, name: &str) -> Option<AuthEntry> {
        let row: (i64, String, String, i64) = self
            .conn()
            .query_row(
                "SELECT id, name, password, last_login FROM auth WHERE name = ?",
                [name],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .ok()?;

        let mut res = AuthEntry {
            id: row.0 as u64,
            name: row.1,
            password: row.2,
            last_login: row.3,
            privileges: Vec::new(),
        };

        let conn = self.conn();
        if let Ok(mut stmt) =
            conn.prepare("SELECT privilege FROM user_privileges WHERE id = ?")
        {
            if let Ok(rows) = stmt.query_map([res.id as i64], |r| r.get::<_, String>(0)) {
                for privilege in rows.flatten() {
                    res.privileges.push(privilege);
                }
            }
        }

        Some(res)
    }

    /// `AuthDatabaseSQLite3::saveAuth` — UPDATE by id
    fn save_auth(&mut self, auth_entry: &AuthEntry) -> bool {
        let ok = self
            .conn()
            .execute(
                "UPDATE auth set name = ?, password = ?, last_login = ? WHERE id = ?",
                rusqlite::params![
                    auth_entry.name,
                    auth_entry.password,
                    auth_entry.last_login,
                    auth_entry.id as i64
                ],
            )
            .is_ok();

        self.write_privileges(auth_entry);
        ok
    }

    /// `AuthDatabaseSQLite3::createAuth` — id autoincrements and is written
    /// back into the original entry
    fn create_auth(&mut self, auth_entry: &mut AuthEntry) -> bool {
        let ok = self
            .conn()
            .execute(
                "INSERT INTO auth (name, password, last_login) VALUES (?, ?, ?)",
                rusqlite::params![auth_entry.name, auth_entry.password, auth_entry.last_login],
            )
            .is_ok();

        // obtain id and write back to original authEntry
        auth_entry.id = self
            .conn()
            .query_row("SELECT last_insert_rowid()", [], |r| r.get::<_, i64>(0))
            .map(|v| v as u64)
            .unwrap_or(0);

        self.write_privileges(auth_entry);
        ok
    }

    /// `AuthDatabaseSQLite3::deleteAuth` — privileges deleted by the foreign
    /// key on delete cascade
    fn delete_auth(&mut self, name: &str) -> bool {
        self.conn()
            .execute("DELETE FROM auth WHERE name = ?", [name])
            .map(|changes| changes > 0)
            .unwrap_or(false)
    }

    /// `AuthDatabaseSQLite3::listNames` — ORDER BY name DESC
    fn list_names(&mut self) -> Vec<String> {
        let Ok(mut stmt) = self.conn().prepare("SELECT name FROM auth ORDER BY name DESC")
        else {
            return Vec::new();
        };
        stmt.query_map([], |r| r.get::<_, String>(0))
            .map(|rows| rows.filter_map(|r| r.ok()).collect())
            .unwrap_or_default()
    }

    /// `AuthDatabaseSQLite3::reload` — SQLite auth is read live; upstream
    /// implements this as a no-op.
    fn reload(&mut self) {}
}
