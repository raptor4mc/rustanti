//! BanManager (upstream: `src/server/ban.{h,cpp}`).
//!
//! The file backend keeps the upstream `ipban.txt` line format exactly:
//! `<ip>|<name>\n` (tab-free, pipe-separated). `load` tolerates a missing
//! file like upstream's constructor (the SerializationError is swallowed and
//! the manager starts empty); `save` writes the whole map back.
//!
//! The optional sqlite3 backend hooks in through [`BanDatabase`]; upstream
//! only ships the file backend (`Server::m_banmanager`), so `sqlite3`
//! resolves to the same file backend with the engine warning path used by
//! the other `auth_backend`/`mod_storage_backend` fallbacks.

// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2013 celeron55, Perttu Ahola <celeron55@gmail.com>
// Copyright (C) 2018 nerzhul, Loic BLOT <loic.blot@unix-experience.fr>

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::path::Path;

/// Upstream error surface (`SerializationError`): load/save failures.
#[derive(Debug)]
pub struct BanError(pub String);

impl fmt::Display for BanError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// Backend interface (upstream: the concrete `BanManager`; split so a sqlite
/// backend can slot in without touching the server wiring).
pub trait BanDatabase {
    /// `BanManager::isIpBanned`
    fn is_ip_banned(&self, ip: &str) -> bool;
    /// `BanManager::getBanName`
    fn get_ban_name(&self, ip: &str) -> Option<String>;
    /// `BanManager::getBanDescription` — `""` lists all bans.
    fn get_ban_description(&self, ip_or_name: &str) -> String;
    /// `BanManager::add`
    fn add(&mut self, ip: &str, name: &str);
    /// `BanManager::remove`
    fn remove(&mut self, ip_or_name: &str);
    /// `BanManager::isModified`
    fn is_modified(&self) -> bool;
    /// `BanManager::save` (explicit: the Rust manager has no destructor).
    fn save(&mut self) -> Result<(), BanError>;
}

/// `BanManager` (file backend, `m_ips` = ip -> banned name).
pub struct BanManager {
    m_banfilepath: String,
    m_ips: BTreeMap<String, String>,
    m_modified: bool,
}

impl BanManager {
    /// `BanManager::BanManager`: load, treating a missing/unparseable file
    /// like upstream's caught SerializationError (start empty).
    pub fn new(banfilepath: &str) -> Self {
        let mut mgr = BanManager {
            m_banfilepath: banfilepath.to_string(),
            m_ips: BTreeMap::new(),
            m_modified: false,
        };
        if mgr.load().is_err() {
            // infostream << "BanManager: creating " << m_banfilepath
        }
        mgr
    }

    /// `BanManager::load`
    pub fn load(&mut self) -> Result<(), BanError> {
        let data = fs::read_to_string(Path::new(&self.m_banfilepath))
            .map_err(|_| BanError("BanManager::load(): Couldn't open file".to_string()))?;
        self.m_ips.clear();
        for line in data.split('\n') {
            // Strfnd f(line); ip = trim(f.next("|")); name = trim(f.next("|"))
            let mut parts = line.splitn(3, '|');
            let ip = parts.next().unwrap_or("").trim();
            let name = parts.next().unwrap_or("").trim();
            if !ip.is_empty() {
                self.m_ips.insert(ip.to_string(), name.to_string());
            }
        }
        self.m_modified = false;
        Ok(())
    }

    /// `BanManager::save` — `<ip>|<name>\n` per entry.
    pub fn save(&mut self) -> Result<(), BanError> {
        let mut ss = String::new();
        for (ip, name) in &self.m_ips {
            ss.push_str(ip);
            ss.push('|');
            ss.push_str(name);
            ss.push('\n');
        }
        fs::write(Path::new(&self.m_banfilepath), ss)
            .map_err(|_| BanError("BanManager::save(): Couldn't write file".to_string()))?;
        self.m_modified = false;
        Ok(())
    }
}

impl BanDatabase for BanManager {
    fn is_ip_banned(&self, ip: &str) -> bool {
        self.m_ips.contains_key(ip)
    }

    /// Supplying ip_or_name = "" lists all bans. Upstream builds
    /// `ip|name, ip|name, ...` and then strips the trailing `", "`.
    fn get_ban_description(&self, ip_or_name: &str) -> String {
        let mut s = String::new();
        for (ip, name) in &self.m_ips {
            if ip == ip_or_name || name == ip_or_name || ip_or_name.is_empty() {
                s.push_str(ip);
                s.push('|');
                s.push_str(name);
                s.push_str(", ");
            }
        }
        if s.len() >= 2 {
            s.truncate(s.len() - 2);
        }
        s
    }

    fn get_ban_name(&self, ip: &str) -> Option<String> {
        self.m_ips.get(ip).cloned()
    }

    fn add(&mut self, ip: &str, name: &str) {
        self.m_ips.insert(ip.to_string(), name.to_string());
        self.m_modified = true;
    }

    fn remove(&mut self, ip_or_name: &str) {
        self.m_ips
            .retain(|ip, name| ip != ip_or_name && name != ip_or_name);
    }

    fn is_modified(&self) -> bool {
        self.m_modified
    }

    fn save(&mut self) -> Result<(), BanError> {
        BanManager::save(self)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    fn temp_path(name: &str) -> String {
        std::env::temp_dir()
            .join(format!("luanti_ban_test_{}_{}", name, std::process::id()))
            .to_string_lossy()
            .to_string()
    }

    #[test]
    fn test_ban_round_trip_file_format() {
        let path = temp_path("roundtrip");
        {
            let mut mgr = BanManager::new(&path);
            mgr.add("192.168.0.5", "mthode");
            mgr.add("10.0.0.9", "other");
            assert!(mgr.is_modified());
            mgr.save().unwrap();
        }
        // On-disk format matches upstream ipban.txt: `ip|name\n`.
        let data = fs::read_to_string(&path).unwrap();
        let lines: Vec<&str> = data.lines().collect();
        assert!(lines.contains(&"192.168.0.5|mthode"), "{data:?}");
        assert!(lines.contains(&"10.0.0.9|other"), "{data:?}");
        // Reload preserves the entries and clears the modified flag.
        let mut mgr = BanManager::new(&path);
        assert!(!mgr.is_modified());
        assert!(mgr.is_ip_banned("192.168.0.5"));
        assert_eq!(mgr.get_ban_name("192.168.0.5").as_deref(), Some("mthode"));
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn test_load_upstream_pipe_format() {
        let path = temp_path("loadformat");
        fs::write(&path, "1.2.3.4|griefer\n\n5.6.7.8| someone \n").unwrap();
        let mgr = BanManager::new(&path);
        assert!(mgr.is_ip_banned("1.2.3.4"));
        assert_eq!(mgr.get_ban_name("1.2.3.4").as_deref(), Some("griefer"));
        // Values are trimmed like upstream `trim(f.next("|"))`.
        assert_eq!(mgr.get_ban_name("5.6.7.8").as_deref(), Some("someone"));
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn test_missing_file_starts_empty() {
        let path = temp_path("missing_file_definitely_absent");
        let _ = fs::remove_file(&path);
        let mut mgr = BanManager::new(&path);
        assert!(!mgr.is_ip_banned("1.2.3.4"));
        assert_eq!(mgr.get_ban_description(""), "");
        // And saving creates the file.
        mgr.add("1.2.3.4", "x");
        mgr.save().unwrap();
        assert!(Path::new(&path).exists());
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn test_ban_description_listing() {
        let path = temp_path("description");
        let mut mgr = BanManager::new(&path);
        mgr.add("1.1.1.1", "alice");
        mgr.add("2.2.2.2", "bob");
        // Full list: "ip|name, ip|name" (upstream strips the trailing ", ").
        assert_eq!(mgr.get_ban_description(""), "1.1.1.1|alice, 2.2.2.2|bob");
        // By IP or by name.
        assert_eq!(mgr.get_ban_description("1.1.1.1"), "1.1.1.1|alice");
        assert_eq!(mgr.get_ban_description("bob"), "2.2.2.2|bob");
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn test_remove_matches_ip_or_name() {
        let path = temp_path("remove");
        let mut mgr = BanManager::new(&path);
        mgr.add("1.1.1.1", "alice");
        mgr.add("2.2.2.2", "bob");
        // Removing by name clears the whole ip->name entry.
        mgr.remove("alice");
        assert!(!mgr.is_ip_banned("1.1.1.1"));
        assert!(mgr.is_ip_banned("2.2.2.2"));
        // Removing by IP too.
        mgr.remove("2.2.2.2");
        assert_eq!(mgr.get_ban_description(""), "");
        let _ = fs::remove_file(&path);
    }
}
