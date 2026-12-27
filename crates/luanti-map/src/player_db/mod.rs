//! Port of the player-persistence half of upstream
//! database/database-files.{h,cpp} (`PlayerDatabaseFiles`) and
//! database/database-sqlite3.cpp (`PlayerDatabaseSQLite3`).
//!
//! Serialization format (files backend) mirrors upstream byte-for-byte:
//! a Settings object with end tag `PlayerArgsEnd` whose keys are written in
//! sorted order, followed by the inventory text. Extended attributes are
//! compact JSON (upstream fastWriteJson: StreamWriterBuilder indentation "").

// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2017 nerzhul, Loic Blot <loic.blot@unix-experience.fr>

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use luanti_util::settings::Settings;

use crate::irr_math::V3f;

/// Convert a `luanti_util::vector::V3f` (settings V3f) to the crate `V3<f32>`.
fn v3f_to_v3(v: luanti_util::vector::V3f) -> V3f {
    V3f::new(v.x, v.y, v.z)
}

/// Convert the crate `V3<f32>` to a `luanti_util::vector::V3f` (settings V3f).
fn v3_to_v3f(v: V3f) -> luanti_util::vector::V3f {
    luanti_util::vector::V3f::new(v.x, v.y, v.z)
}
use crate::inventory::{Inventory, InventoryList, ItemStack};
use crate::metadata::IMetadata;
use crate::remoteplayer::{PlayerSao, RemotePlayer, PLAYER_FILE_ALTERNATE_TRIES, PLAYER_MAX_HP_DEFAULT};
use crate::serialization::SerializationError;
use crate::wire::{TextCursor, Writer};

/// `PlayerDatabase` (upstream database.h)
pub trait PlayerDatabase {
    fn save_player(&mut self, player: &mut RemotePlayer);
    /// On success the player data was loaded into `player` (and `sao` when
    /// attached).
    fn load_player(&mut self, player: &mut RemotePlayer) -> bool;
    fn remove_player(&mut self, name: &str) -> bool;
    fn list_players(&mut self) -> Vec<String>;
}

/// `PlayerDatabaseFiles::serialize(RemotePlayer *p, std::ostream &os)`
pub fn serialize_player(p: &RemotePlayer) -> String {
    // Utilize a Settings object for storing values
    let mut args = Settings::new("PlayerArgsEnd");
    args.set_s32("version", 1);
    args.set("name", &p.name);

    // This should not happen (upstream sanity_check(sao))
    let sao = p.get_player_sao()
        .unwrap_or_else(|| panic!("sanity_check: player has no PlayerSAO"));
    args.set_u16("hp", sao.get_hp());
    args.set_v3f("position", v3_to_v3f(sao.get_base_position()));
    args.set_float("pitch", sao.get_look_pitch());
    args.set_float("yaw", sao.get_yaw());
    args.set_u16("breath", sao.get_breath());

    // serializeExtraAttributes
    let attrs = sao.meta.get_strings();
    let extended_attrs = serde_json::to_string(attrs)
        .unwrap_or_else(|e| panic!("fastWriteJson: {e}"));
    args.set("extended_attributes", &extended_attrs);

    let mut out = args.write_lines(0);

    let mut os = Writer::new();
    p.inventory.serialize(&mut os, false);
    out.push_str(&String::from_utf8_lossy(&os.into_inner()));
    out
}

/// Parse error type mirroring upstream's thrown SerializationError.
pub mod sqlite;

pub type PlayerDeserializeError = SerializationError;

/// Split a player file into its Settings part (including the end-tag line)
/// and the trailing inventory text, mirroring upstream's stream behavior
/// (`Settings::parseConfigLines` stops at the end tag, leaving the stream
/// positioned after it).
fn split_player_args(text: &str) -> Option<(&str, &str)> {
    let mut offset = 0usize;
    for line in text.split_inclusive('\n') {
        let trimmed = line.trim_end_matches(['\n', '\r']);
        if trimmed == "PlayerArgsEnd" {
            let end = offset + line.len();
            return Some((&text[..end], &text[end..]));
        }
        offset += line.len();
    }
    None
}

/// `PlayerDatabaseFiles::deSerialize(RemotePlayer *p, std::istream &is,
/// const std::string &playername, PlayerSAO *sao)`
pub fn deserialize_player(
    p: &mut RemotePlayer,
    text: &str,
    playername: &str,
    sao: Option<&mut PlayerSao>,
) -> Result<(), PlayerDeserializeError> {
    let (args_text, inv_text) = split_player_args(text).ok_or_else(|| {
        SerializationError::Serialization(format!("PlayerArgsEnd of player {playername} not found!"))
    })?;

    let mut args = Settings::new("PlayerArgsEnd");
    if !args.parse_config_lines(args_text) {
        return Err(SerializationError::Serialization(format!(
            "PlayerArgsEnd of player {playername} not found!"
        )));
    }

    p.m_dirty = true;
    //args.getS32("version"); // Version field value not used
    p.name = args.get("name").map_err(|e| {
        SerializationError::Serialization(format!("{playername}: {e:?}"))
    })?;

    if let Some(sao) = sao {
        // setHPRaw(args.getU16("hp")) or PLAYER_MAX_HP_DEFAULT
        match args.get_u16("hp") {
            Ok(hp) => sao.set_hp_raw(hp),
            Err(_) => sao.set_hp_raw(PLAYER_MAX_HP_DEFAULT),
        }

        // setBasePosition(args.getV3F("position").value_or(v3f()))
        if let Ok(pos) = args.get_v3f("position") {
            sao.set_base_position(pos.map(v3f_to_v3).unwrap_or(V3f::new(0.0, 0.0, 0.0)));
        }

        if let Ok(pitch) = args.get_float("pitch") {
            sao.set_look_pitch(pitch);
        }
        if let Ok(yaw) = args.get_float("yaw") {
            sao.set_player_yaw(yaw);
        }

        if let Ok(breath) = args.get_u16("breath") {
            sao.set_breath(breath);
        }

        if let Ok(extended_attributes) = args.get("extended_attributes") {
            // Json::parseFromStream(...) then set every attribute; a parse
            // failure upstream leaves the meta untouched (no throw).
            if let Ok(serde_json::Value::Object(map)) =
                serde_json::from_str::<serde_json::Value>(&extended_attributes)
            {
                for (k, v) in map {
                    if let Some(s) = v.as_str() {
                        sao.get_meta().set_string(&k, s);
                    }
                }
                sao.get_meta().set_modified(false);
            }
        }
    }

    let mut is = TextCursor::new(inv_text.as_bytes());
    if let Err(e) = p.inventory.de_serialize(&mut is, None) {
        // errorstream << "Failed to deserialize player inventory. ..."
        eprintln!(
            "Failed to deserialize player inventory. player_name={} {}",
            p.get_name(),
            e
        );
    }

    if p.inventory.get_list("craftpreview").is_none()
        && p.inventory.get_list("craftresult").is_some()
    {
        // Convert players without craftpreview
        p.inventory.add_list("craftpreview", 1);

        let mut craftresult_is_preview = true;
        if args.exists("craftresult_is_preview") {
            craftresult_is_preview = args
                .get_bool("craftresult_is_preview")
                .unwrap_or(craftresult_is_preview);
        }
        if craftresult_is_preview {
            // Clear craftresult
            let empty = ItemStack::default();
            if let Some(list) = p.inventory.get_list_mut("craftresult") {
                list.change_item(0, &empty);
            }
        }
    }

    Ok(())
}

/// `PlayerDatabaseFiles` — one file per player in the save directory
/// (`players/<name>`, with `<name><i>` fallbacks for name collisions).
pub struct PlayerDatabaseFiles {
    savedir: PathBuf,
}

impl PlayerDatabaseFiles {
    /// `PlayerDatabaseFiles::PlayerDatabaseFiles(savedir)`
    pub fn new(savedir: &Path) -> Self {
        let _ = std::fs::create_dir_all(savedir);
        PlayerDatabaseFiles {
            savedir: savedir.to_path_buf(),
        }
    }

    fn path_for(&self, name: &str) -> PathBuf {
        self.savedir.join(name)
    }
}

impl PlayerDatabase for PlayerDatabaseFiles {
    /// `PlayerDatabaseFiles::savePlayer`
    fn save_player(&mut self, player: &mut RemotePlayer) {
        let _ = std::fs::create_dir_all(&self.savedir);

        let mut path = self.path_for(player.get_name());
        let mut path_found = false;
        let mut testplayer = RemotePlayer::new("");

        for i in 0..PLAYER_FILE_ALTERNATE_TRIES {
            if path_found {
                break;
            }
            if !path.exists() {
                path_found = true;
                break;
            }

            // Open and deserialize file to check player name
            let Ok(text) = std::fs::read_to_string(&path) else {
                return;
            };
            match deserialize_player(&mut testplayer, &text, &path.to_string_lossy(), None) {
                Ok(()) => {}
                Err(_) => return,
            }
            if testplayer.get_name() == player.get_name() {
                path_found = true;
                break;
            }

            path = self.savedir.join(format!("{}{}", player.get_name(), i));
        }

        if !path_found {
            eprintln!("Didn't find free file for player {}", player.get_name());
            return;
        }

        // Open and serialize file
        let text = serialize_player(player);
        if std::fs::write(&path, text).is_err() {
            // infostream << "Failed to write " << path
        }

        player.on_successful_save();
    }

    /// `PlayerDatabaseFiles::removePlayer`
    fn remove_player(&mut self, name: &str) -> bool {
        let players_path = self.savedir.clone();
        let mut path = players_path.join(name);

        let mut temp_player = RemotePlayer::new("");
        for i in 0..PLAYER_FILE_ALTERNATE_TRIES {
            // Open file and deserialize
            let Ok(text) = std::fs::read_to_string(&path) else {
                path = players_path.join(format!("{name}{i}"));
                continue;
            };

            if deserialize_player(&mut temp_player, &text, "", None).is_err() {
                path = players_path.join(format!("{name}{i}"));
                continue;
            }

            if temp_player.get_name() == name {
                if std::fs::remove_file(&path).is_ok() {
                    return true;
                }
                return false;
            }

            path = players_path.join(format!("{name}{i}"));
        }

        false
    }

    /// `PlayerDatabaseFiles::loadPlayer`
    fn load_player(&mut self, player: &mut RemotePlayer) -> bool {
        let players_path = self.savedir.clone();
        let mut path = players_path.join(player.get_name());

        let player_to_load = player.get_name().to_string();
        for i in 0..PLAYER_FILE_ALTERNATE_TRIES {
            // Open file and deserialize
            let Ok(text) = std::fs::read_to_string(&path) else {
                path = players_path.join(format!("{player_to_load}{i}"));
                continue;
            };

            // (upstream passes the attached SAO through; our RemotePlayer owns it)
            let mut sao_copy = player.sao.clone().unwrap_or_default();
            let ok = deserialize_player(player, &text, &path.to_string_lossy(), Some(&mut sao_copy));
            player.sao = Some(sao_copy);
            if let Err(e) = ok {
                eprintln!("loadPlayer: {e}");
            }

            if player.get_name() == player_to_load {
                return true;
            }

            path = players_path.join(format!("{player_to_load}{i}"));
        }

        // infostream << "Player file for player ... not found"
        false
    }

    /// `PlayerDatabaseFiles::listPlayers`
    fn list_players(&mut self) -> Vec<String> {
        let mut res = Vec::new();
        let Ok(entries) = std::fs::read_dir(&self.savedir) else {
            return res;
        };
        for entry in entries.flatten() {
            // Ignore directories
            if entry.path().is_dir() {
                continue;
            }

            let filename = entry.file_name().to_string_lossy().to_string();
            let full_path = self.savedir.join(&filename);
            let Ok(text) = std::fs::read_to_string(&full_path) else {
                continue;
            };

            let mut player = RemotePlayer::new(&filename);
            let mut player_sao = PlayerSao::default();
            // (upstream: dummy PlayerSAO with peer id 15789, null env)
            if deserialize_player(&mut player, &text, "", Some(&mut player_sao)).is_err() {
                continue;
            }

            res.push(player.get_name().to_string());
        }
        res
    }
}

/// Keep `InventoryList` referenced for API parity with upstream includes.
#[allow(unused)]
fn _marker(_l: &InventoryList) {}
