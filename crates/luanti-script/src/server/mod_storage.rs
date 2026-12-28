// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2026 luanti-rs contributors
//
//! Mod storage: port of `src/database/database.h` (`ModStorageDatabase`),
//! `src/database/database-files.cpp` (`ModStorageDatabaseFiles` — the
//! default `mod_storage_backend = "files"` backend) and the `ModStorage`
//! key-value store from `src/content/mods.cpp`.
//!
//! SQLite / PostgreSQL backends plug in via the
//! [`ModStorageDatabase`] trait once `luanti-map` grows them; the Lua
//! surface (`StorageRef` / `core.get_mod_storage`) from
//! `src/script/lua_api/l_storage.cpp` lives in [`crate::server::mods`].

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// Port of `src/database/database.h::ModStorageDatabase`. All names /
/// keys / values are raw strings, exactly like upstream.
pub trait ModStorageDatabase {
    /// `beginSave()`
	fn begin_save(&mut self) {}
    /// `endSave()`: flush pending changes to the backing store.
	fn end_save(&mut self);
    /// `getModEntries(modname, storage)`
	fn get_mod_entries(&mut self, modname: &str, storage: &mut HashMap<String, String>);
    /// `getModKeys(modname, storage)`
	fn get_mod_keys(&mut self, modname: &str, storage: &mut Vec<String>);
    /// `getModEntry(modname, key, value)` — `Ok(true)` + value if present.
	fn get_mod_entry(&mut self, modname: &str, key: &str) -> Option<String>;
    /// `hasModEntry(modname, key)`
	fn has_mod_entry(&mut self, modname: &str, key: &str) -> bool;
    /// `setModEntry(modname, key, value)`
	fn set_mod_entry(&mut self, modname: &str, key: &str, value: &str) -> bool;
    /// `removeModEntry(modname, key)`
	fn remove_mod_entry(&mut self, modname: &str, key: &str) -> bool;
    /// `removeModEntries(modname)`
	fn remove_mod_entries(&mut self, modname: &str) -> bool;
    /// `listMods(res)`
	fn list_mods(&mut self, res: &mut Vec<String>);
}

/// Port of `ModStorageDatabaseFiles`: one JSON object file per mod inside
/// `<savedir>/mod_storage/<modname>` (no extension, like upstream), loaded
/// lazily and written back on [`ModStorageDatabase::end_save`] only for the
/// mods modified since the last save.
pub struct ModStorageDatabaseFiles {
	storage_dir: PathBuf,
    /// `m_mod_storage`: modname -> JSON object (member = key, string member
    /// value = entry value).
	storage: HashMap<String, serde_json::Map<String, serde_json::Value>>,
    /// `m_modified`: mods with pending writes.
	modified: HashSet<String>,
}

impl ModStorageDatabaseFiles {
    /// `ModStorageDatabaseFiles(savedir)`.
	pub fn new(savedir: impl AsRef<Path>) -> Self {
		Self {
			storage_dir: savedir.as_ref().join("mod_storage"),
			storage: HashMap::new(),
			modified: HashSet::new(),
		}
	}

    /// `getOrCreateJson(modname)`: lazily decode
    /// `<storage_dir>/<modname>` into memory, creating an empty object when
    /// the file does not exist.
	fn get_or_create_json(&mut self, modname: &str) -> &mut serde_json::Map<String, serde_json::Value> {
		if !self.storage.contains_key(modname) {
			let mut meta = serde_json::Map::new();
			let path = self.storage_dir.join(modname);
			if path.exists() {
				let bytes = std::fs::read(&path).unwrap_or_default();
				match serde_json::from_slice::<serde_json::Value>(&bytes) {
					Ok(serde_json::Value::Object(obj)) => meta = obj,
					_ => {
						self.log_error(&format!(
							"ModStorageDatabaseFiles[{modname}]: failed to decode data from {}",
							path.display()
						));
					}
				}
			}
			self.storage.insert(modname.to_string(), meta);
		}
		match self.storage.get_mut(modname) {
			Some(meta) => meta,
			None => unreachable!("inserted above"),
		}
	}

	fn log_error(&self, message: &str) {
		eprintln!("ERROR: {message}");
	}

	fn write_mod(&self, modname: &str, json: &serde_json::Map<String, serde_json::Value>) -> bool {
		if let Err(e) = std::fs::create_dir_all(&self.storage_dir) {
			self.log_error(&format!(
				"ModStorageDatabaseFiles: Unable to save. '{}' cannot be created: {e}",
				self.storage_dir.display()
			));
			return false;
		}
		let path = self.storage_dir.join(modname);
		let data = serde_json::Value::Object(json.clone()).to_string();
		// Upstream `fs::safeWriteToFile`: write a temporary file, then rename.
		let tmp = path.with_extension("tmp");
		if let Err(e) = std::fs::write(&tmp, data.as_bytes()) {
			self.log_error(&format!(
				"ModStorageDatabaseFiles[{modname}]: failed to write file: {e}"
			));
			return false;
		}
		if let Err(e) = std::fs::rename(&tmp, &path) {
			self.log_error(&format!(
				"ModStorageDatabaseFiles[{modname}]: failed to rename file: {e}"
			));
			return false;
		}
		true
	}
}

impl ModStorageDatabase for ModStorageDatabaseFiles {
	fn end_save(&mut self) {
		if self.modified.is_empty() {
			return;
		}
		let mods: Vec<String> = self.modified.iter().cloned().collect();
		for modname in mods {
			if let Some(json) = self.storage.get(&modname) {
				if self.write_mod(&modname, json) {
					self.modified.remove(&modname);
				}
			} else {
				self.modified.remove(&modname);
			}
		}
	}

	fn get_mod_entries(&mut self, modname: &str, storage: &mut HashMap<String, String>) {
		let meta = self.get_or_create_json(modname);
		for (k, v) in meta.iter() {
			if let Some(s) = v.as_str() {
				storage.insert(k.clone(), s.to_string());
			}
		}
	}

	fn get_mod_keys(&mut self, modname: &str, storage: &mut Vec<String>) {
		let meta = self.get_or_create_json(modname);
		storage.extend(meta.keys().cloned());
	}

	fn get_mod_entry(&mut self, modname: &str, key: &str) -> Option<String> {
		let meta = self.get_or_create_json(modname);
		meta.get(key).and_then(|v| v.as_str()).map(str::to_string)
	}

	fn has_mod_entry(&mut self, modname: &str, key: &str) -> bool {
		self.get_or_create_json(modname).contains_key(key)
	}

	fn set_mod_entry(&mut self, modname: &str, key: &str, value: &str) -> bool {
		let meta = self.get_or_create_json(modname);
		meta.insert(key.to_string(), serde_json::Value::String(value.to_string()));
		self.modified.insert(modname.to_string());
		true
	}

	fn remove_mod_entry(&mut self, modname: &str, key: &str) -> bool {
		let meta = self.get_or_create_json(modname);
		if meta.remove(key).is_some() {
			self.modified.insert(modname.to_string());
			true
		} else {
			false
		}
	}

	fn remove_mod_entries(&mut self, modname: &str) -> bool {
		let meta = self.get_or_create_json(modname);
		if meta.is_empty() {
			return false;
		}
		meta.clear();
		self.modified.insert(modname.to_string());
		true
	}

	fn list_mods(&mut self, res: &mut Vec<String>) {
		res.extend(self.storage.keys().cloned());
		if let Ok(entries) = std::fs::read_dir(&self.storage_dir) {
			for entry in entries.flatten() {
				let name = entry.file_name().to_string_lossy().to_string();
				if entry.path().is_file() && !self.storage.contains_key(&name) {
					res.push(name);
				}
			}
		}
	}
}

/// Shared handle to a mod storage database (the `gamedef->getModStorageDatabase()`
/// pointer of upstream).
pub type ModStorageDatabaseHandle = Rc<RefCell<dyn ModStorageDatabase>>;

/// Port of `src/content/mods.cpp::ModStorage` — the per-mod namespaced
/// view over a [`ModStorageDatabase`].
pub struct ModStorage {
	mod_name: String,
	database: ModStorageDatabaseHandle,
}

impl ModStorage {
	pub fn new(mod_name: impl Into<String>, database: ModStorageDatabaseHandle) -> Self {
		Self { mod_name: mod_name.into(), database }
	}

	pub fn get_mod_name(&self) -> &str {
		&self.mod_name
	}

    /// `ModStorage::clear()`
	pub fn clear(&mut self) {
		self.database.borrow_mut().remove_mod_entries(&self.mod_name);
	}

    /// `ModStorage::contains()`
	pub fn contains(&self, name: &str) -> bool {
		self.database.borrow_mut().has_mod_entry(&self.mod_name, name)
	}

    /// `ModStorage::setString()`: an empty value removes the entry.
	pub fn set_string(&mut self, name: &str, var: &str) -> bool {
		if var.is_empty() {
			self.database.borrow_mut().remove_mod_entry(&self.mod_name, name)
		} else {
			self.database.borrow_mut().set_mod_entry(&self.mod_name, name, var)
		}
	}

    /// `ModStorage::getStrings()`
	pub fn get_strings(&self, place: &mut HashMap<String, String>) {
		self.database.borrow_mut().get_mod_entries(&self.mod_name, place);
	}

    /// `ModStorage::getKeys()`
	pub fn get_keys(&self, place: &mut Vec<String>) {
		self.database.borrow_mut().get_mod_keys(&self.mod_name, place);
	}

    /// `ModStorage::getStringRaw()`
	pub fn get_string_raw(&self, name: &str) -> Option<String> {
		self.database.borrow_mut().get_mod_entry(&self.mod_name, name)
	}
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
	use super::*;

	fn temp_dir(name: &str) -> PathBuf {
		let dir = std::env::temp_dir().join(format!(
			"luanti_rs_mod_storage_test_{name}_{}_{}",
			std::process::id(),
			std::time::Instant::now().elapsed().as_nanos()
		));
		std::fs::create_dir_all(&dir).unwrap();
		dir
	}

	#[test]
	fn test_round_trip_and_persistence() {
		let dir = temp_dir("roundtrip");
		let db = ModStorageDatabaseFiles::new(&dir);
		let handle: ModStorageDatabaseHandle = Rc::new(RefCell::new(db));

		let mut storage = ModStorage::new("mymod", handle.clone());
		assert!(!storage.contains("visits"));
		storage.set_string("visits", "12");
		storage.set_string("greeting", "hello world");
		handle.borrow_mut().end_save();

		// Fresh database over the same world dir sees the persisted values.
		let db2 = ModStorageDatabaseFiles::new(&dir);
		let storage2 = ModStorage::new("mymod", Rc::new(RefCell::new(db2)));
		assert_eq!(storage2.get_string_raw("visits").as_deref(), Some("12"));
		let mut entries = HashMap::new();
		storage2.get_strings(&mut entries);
		assert_eq!(entries.len(), 2);
		assert_eq!(entries.get("greeting").map(String::as_str), Some("hello world"));
		let mut keys = Vec::new();
		storage2.get_keys(&mut keys);
		keys.sort();
		assert_eq!(keys, vec!["greeting", "visits"]);
	}

	#[test]
	fn test_empty_value_removes_and_clear() {
		let dir = temp_dir("remove");
		let handle: ModStorageDatabaseHandle =
			Rc::new(RefCell::new(ModStorageDatabaseFiles::new(&dir)));
		let mut storage = ModStorage::new("othermod", handle.clone());
		storage.set_string("a", "1");
		storage.set_string("b", "2");
		assert!(storage.set_string("a", ""));
		assert!(!storage.contains("a"));
		assert!(storage.contains("b"));
		storage.clear();
		assert!(!storage.contains("b"));
	}

}
