//! Port of `PlayerDatabaseSQLite3` from upstream
//! database/database-sqlite3.cpp (player tables).

// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2016 nerzhul, Loic Blot <loic.blot@unix-experience.fr>

use std::path::{Path, PathBuf};

use rusqlite::Connection;

use crate::irr_math::V3f;
use crate::inventory::ItemStack;
use crate::remoteplayer::{PlayerSao, RemotePlayer};
use crate::metadata::IMetadata;
use crate::serialization::SerializationError;
use crate::wire::Writer;

use super::PlayerDatabase;

/// `PlayerDatabaseSQLite3`
pub struct PlayerDatabaseSqlite3 {
    conn: Option<Connection>,
    savedir: PathBuf,
}

impl PlayerDatabaseSqlite3 {
    /// `PlayerDatabaseSQLite3(savedir, "players")`
    pub fn new(savedir: &Path) -> Result<Self, SerializationError> {
        std::fs::create_dir_all(savedir).map_err(|e| {
            SerializationError::Serialization(format!("Failed to create save dir: {e}"))
        })?;
        let path = savedir.join("players.sqlite");
        let conn = Connection::open(&path).map_err(|e| {
            SerializationError::Serialization(format!("Failed to open database: {e}"))
        })?;
        // `createDatabase`
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS `player` (
                `name` TEXT NOT NULL,
                `pitch` NUMERIC NOT NULL,
                `yaw` NUMERIC NOT NULL,
                `posX` NUMERIC NOT NULL,
                `posY` NUMERIC NOT NULL,
                `posZ` NUMERIC NOT NULL,
                `hp` INT NOT NULL,
                `breath` INT NOT NULL,
                `creation_date` DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
                `modification_date` DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
                PRIMARY KEY (`name`));
            CREATE TABLE IF NOT EXISTS `player_metadata` (
                `player` TEXT NOT NULL,
                `metadata` TEXT NOT NULL,
                `value` TEXT NOT NULL,
                PRIMARY KEY(`player`, `metadata`),
                FOREIGN KEY (`player`) REFERENCES player (`name`) ON DELETE CASCADE );
            CREATE TABLE IF NOT EXISTS `player_inventories` (
                `player` TEXT NOT NULL,
                `inv_id` INT NOT NULL,
                `inv_width` INT NOT NULL,
                `inv_name` TEXT NOT NULL DEFAULT '',
                `inv_size` INT NOT NULL,
                PRIMARY KEY(player, inv_id),
                FOREIGN KEY (`player`) REFERENCES player (`name`) ON DELETE CASCADE );
            CREATE TABLE IF NOT EXISTS `player_inventory_items` (
                `player` TEXT NOT NULL,
                `inv_id` INT NOT NULL,
                `slot_id` INT NOT NULL,
                `item` TEXT NOT NULL DEFAULT '',
                PRIMARY KEY(player, inv_id, slot_id),
                FOREIGN KEY (`player`) REFERENCES player (`name`) ON DELETE CASCADE );
            PRAGMA foreign_keys = ON;",
        )
        .map_err(|e| {
            SerializationError::Serialization(format!("Failed to create database tables: {e}"))
        })?;
        Ok(PlayerDatabaseSqlite3 {
            conn: Some(conn),
            savedir: savedir.to_path_buf(),
        })
    }

    /// Convenience for callers that create the directory lazily (tests).
    pub fn new_in(savedir: &Path) -> Result<Self, SerializationError> {
        PlayerDatabaseSqlite3::new(savedir)
    }

    fn conn(&mut self) -> &mut Connection {
        self.conn
            .as_mut()
            .unwrap_or_else(|| panic!("players database not open"))
    }

    /// `PlayerDatabaseSQLite3::playerDataExists`
    fn player_data_exists(&mut self, name: &str) -> bool {
        self.conn()
            .query_row("SELECT 1 FROM `player` WHERE `name` = ? LIMIT 1", [name], |_| Ok(()))
            .is_ok()
    }
}

impl PlayerDatabase for PlayerDatabaseSqlite3 {
    /// `PlayerDatabaseSQLite3::savePlayer`
    fn save_player(&mut self, player: &mut RemotePlayer) {
        let sao = player
            .get_player_sao()
            .unwrap_or_else(|| panic!("sanity_check: player has no PlayerSAO"))
            .clone();
        let name = player.get_name().to_string();
        let pos = sao.get_base_position();

        // Begin save in brace is mandatory
        if !self.player_data_exists(&name) {
            let _ = self.conn().execute(
                "INSERT INTO `player` (`name`, `pitch`, `yaw`, `posX`, `posY`, `posZ`, `hp`, `breath`) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
                rusqlite::params![
                    name,
                    sao.get_look_pitch() as f64,
                    sao.get_yaw() as f64,
                    pos.x as f64,
                    pos.y as f64,
                    pos.z as f64,
                    sao.get_hp() as i64,
                    sao.get_breath() as i64,
                ],
            );
        } else {
            let _ = self.conn().execute(
                "UPDATE `player` SET `pitch` = ?, `yaw` = ?, `posX` = ?, `posY` = ?, `posZ` = ?, `hp` = ?, `breath` = ?, `modification_date` = CURRENT_TIMESTAMP WHERE `name` = ?",
                rusqlite::params![
                    sao.get_look_pitch() as f64,
                    sao.get_yaw() as f64,
                    pos.x as f64,
                    pos.y as f64,
                    pos.z as f64,
                    sao.get_hp() as i64,
                    sao.get_breath() as i64,
                    name,
                ],
            );
        }

        // Write player inventories
        let _ = self
            .conn()
            .execute("DELETE FROM `player_inventories` WHERE `player` = ?", [&name]);
        let _ = self.conn().execute(
            "DELETE FROM `player_inventory_items` WHERE `player` = ?",
            [&name],
        );

        let inventory = std::mem::take(&mut player.inventory);
        let mut oss = String::new();
        for (i, list) in inventory.get_lists().iter().enumerate() {
            let i = i as u16;
            let _ = self.conn().execute(
                "INSERT INTO `player_inventories` (`player`, `inv_id`, `inv_width`, `inv_name`, `inv_size`) VALUES (?, ?, ?, ?, ?)",
                rusqlite::params![name, i as i64, list.get_width() as i64, list.get_name(), list.get_size() as i64],
            );

            for j in 0..list.get_size() {
                oss.clear();
                if let Ok(item) = list.get_item(j) {
                    let mut os = Writer::new();
                    item.serialize(&mut os, true);
                    oss.push_str(&String::from_utf8_lossy(&os.into_inner()));

                    let _ = self.conn().execute(
                        "INSERT INTO `player_inventory_items` (`player`, `inv_id`, `slot_id`, `item`) VALUES (?, ?, ?, ?)",
                        rusqlite::params![name, i as i64, j as i64, oss],
                    );
                }
            }
        }
        player.inventory = inventory;

        let _ = self
            .conn()
            .execute("DELETE FROM `player_metadata` WHERE `player` = ?", [&name]);

        let attrs: Vec<(String, String)> = {
            let sao = player
                .get_player_sao()
                .unwrap_or_else(|| panic!("sanity_check: player has no PlayerSAO"));
            sao.meta.get_strings().iter().map(|(k, v)| (k.clone(), v.clone())).collect()
        };
        for (k, v) in attrs {
            let _ = self.conn().execute(
                "INSERT INTO `player_metadata` (`player`, `metadata`, `value`) VALUES (?, ?, ?)",
                rusqlite::params![name, k, v],
            );
        }

        player.on_successful_save();
    }

    /// `PlayerDatabaseSQLite3::loadPlayer`
    fn load_player(&mut self, player: &mut RemotePlayer) -> bool {
        let name = player.get_name().to_string();

        let row = self
            .conn()
            .query_row(
                "SELECT `pitch`, `yaw`, `posX`, `posY`, `posZ`, `hp`, `breath` FROM `player` WHERE `name` = ?",
                [&name],
                |row| {
                    Ok((
                        row.get::<_, f64>(0)? as f32,
                        row.get::<_, f64>(1)? as f32,
                        row.get::<_, f64>(2)? as f32,
                        row.get::<_, f64>(3)? as f32,
                        row.get::<_, f64>(4)? as f32,
                        row.get::<_, i64>(5)?,
                        row.get::<_, i64>(6)?,
                    ))
                },
            )
            .ok();

        let (pitch, yaw, px, py, pz, hp, breath) = match row {
            Some(v) => v,
            None => return false,
        };

        // (SAO is owned by the port's RemotePlayer; create it if absent so the
        // persistent fields have somewhere to land — upstream requires a
        // PlayerSAO to be attached before loadPlayer.)
        let mut sao = player.sao.take().unwrap_or_default();
        sao.set_look_pitch(pitch);
        sao.set_player_yaw(yaw);
        sao.set_base_position(V3f::new(px, py, pz));
        sao.set_hp_raw(hp.clamp(0, u16::MAX as i64) as u16);
        sao.set_breath(breath.clamp(0, u16::MAX as i64) as u16);

        // Load inventory
        let mut inventory = std::mem::take(&mut player.inventory);
        let inv_rows: Vec<(i64, i64, String, i64)> = {
            let conn = self.conn();
            let mut stmt = match conn.prepare(
                "SELECT `inv_id`, `inv_width`, `inv_name`, `inv_size` FROM `player_inventories` WHERE `player` = ? ORDER BY inv_id",
            ) {
                Ok(s) => s,
                Err(_) => {
                    player.sao = Some(sao);
                    return false;
                }
            };
            let rows = stmt
                .query_map([&name], |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, i64>(3)?,
                    ))
                })
                .map(|rows| rows.filter_map(|r| r.ok()).collect::<Vec<_>>())
                .unwrap_or_default();
            rows
        };

        for (inv_id, inv_width, inv_name, inv_size) in inv_rows {
            let inv_list =
                inventory.add_list(&inv_name, inv_size.max(0) as u32);
            let list_name = match &inv_list {
                Some(l) => l.get_name().to_string(),
                None => continue,
            };
            {
                let list = inventory
                .get_list_mut(&list_name)
                .unwrap_or_else(|| panic!("list {} just added", list_name));
                list.set_width(inv_width.max(0) as u32);
            }

            let item_rows: Vec<(i64, String)> = {
                let conn = self.conn();
                let mut stmt = match conn.prepare(
                    "SELECT `slot_id`, `item` FROM `player_inventory_items` WHERE `player` = ? AND `inv_id` = ?",
                ) {
                    Ok(s) => s,
                    Err(_) => continue,
                };
                let rows = stmt
                    .query_map(rusqlite::params![name, inv_id], |r| {
                        Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
                    })
                    .map(|rows| rows.filter_map(|r| r.ok()).collect::<Vec<_>>())
                    .unwrap_or_default();
                rows
            };

            for (slot_id, item_str) in item_rows {
                if !item_str.is_empty() {
                    let mut stack = ItemStack::default();
                    let mut cur = crate::wire::TextCursor::new(item_str.as_bytes());
                    // (upstream deSerializes without an itemdef here)
                    if stack.de_serialize(&mut cur, None).is_ok() {
                        let list =
                            inventory
                                .get_list_mut(&list_name)
                                .unwrap_or_else(|| panic!("list {} just added", list_name));
                        list.change_item(slot_id.max(0) as u32, &stack);
                    }
                }
            }
        }
        player.inventory = inventory;

        // Load metadata
        let meta_rows: Vec<(String, String)> = {
            let conn = self.conn();
            let mut stmt = match conn
                .prepare("SELECT `metadata`, `value` FROM `player_metadata` WHERE `player` = ?")
            {
                Ok(s) => s,
                Err(_) => {
                    player.sao = Some(sao);
                    return false;
                }
            };
            let rows = stmt
                .query_map([&name], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                })
                .map(|rows| rows.filter_map(|r| r.ok()).collect::<Vec<_>>())
                .unwrap_or_default();
            rows
        };
        for (k, v) in meta_rows {
            sao.get_meta().set_string(&k, &v);
        }
        sao.get_meta().set_modified(false);
        player.sao = Some(sao);

        true
    }

    /// `PlayerDatabaseSQLite3::removePlayer`
    fn remove_player(&mut self, name: &str) -> bool {
        if !self.player_data_exists(name) {
            return false;
        }
        self.conn()
            .execute("DELETE FROM `player` WHERE `name` = ?", [name])
            .map(|n| n > 0)
            .unwrap_or(false)
    }

    /// `PlayerDatabaseSQLite3::listPlayers`
    fn list_players(&mut self) -> Vec<String> {
        let conn = self.conn();
        let Ok(mut stmt) = conn.prepare("SELECT `name` FROM `player`") else {
            return Vec::new();
        };
        let rows = stmt
            .query_map([], |r| r.get::<_, String>(0))
            .map(|rows| rows.filter_map(|r| r.ok()).collect::<Vec<_>>())
            .unwrap_or_default();
        rows
    }
}

// Silence unused-field lint while the savedir is retained for future
// `Database_SQLite3` parity (upstream opens `<savedir>/players.sqlite`).
#[allow(dead_code)]
impl PlayerDatabaseSqlite3 {
    fn _savedir(&self) -> &Path {
        &self.savedir
    }
}
