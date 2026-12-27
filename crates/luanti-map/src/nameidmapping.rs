//! Name <-> id mapping (upstream: src/nameidmapping.{h,cpp}).
//!
//! The C++ code uses unordered_maps; iteration order of the serialized form
//! therefore is unspecified upstream too, so a HashMap is used here as well.

use crate::serialization::{Reader, SerializationError, Writer};
use std::collections::HashMap;

pub type IdToNameMap = HashMap<u16, String>;
pub type NameToIdMap = HashMap<String, u16>;

pub struct NameIdMapping {
    id_to_name: IdToNameMap,
    name_to_id: NameToIdMap,
}

impl Default for NameIdMapping {
    fn default() -> Self {
        Self::new()
    }
}

impl NameIdMapping {
    pub fn new() -> Self {
        NameIdMapping {
            id_to_name: IdToNameMap::new(),
            name_to_id: NameToIdMap::new(),
        }
    }

    pub fn serialize(&self, os: &mut Writer) {
        os.write_u8(0); // version
        os.write_u16(self.id_to_name.len() as u16);
        for (id, name) in &self.id_to_name {
            os.write_u16(*id);
            os.write_string16(name);
        }
    }

    pub fn de_serialize(&mut self, is: &mut Reader<'_>) -> Result<(), SerializationError> {
        let version = is.read_u8()?;
        if version != 0 {
            return Err(SerializationError::Serialization(
                "unsupported NameIdMapping version".into(),
            ));
        }
        let count = is.read_u16()?;
        if std::env::var("DBG_DECOMP").is_ok() {
            eprintln!("DBG nimap count={}", count);
        }
        self.id_to_name.clear();
        self.name_to_id.clear();
        for _ in 0..count {
            let id = is.read_u16()?;
            let name = is.read_string16()?;
            if std::env::var("DBG_DECOMP").is_ok() {
                eprintln!("DBG nimap entry id={} name={:?} pos={}", id, name, is.pos());
            }
            self.id_to_name.insert(id, name.clone());
            self.name_to_id.insert(name, id);
        }
        Ok(())
    }

    pub fn clear(&mut self) {
        self.id_to_name.clear();
        self.name_to_id.clear();
    }

    /// Panics upstream on empty name (assert); here we mirror the assert
    /// semantics only in debug builds.
    pub fn set(&mut self, id: u16, name: &str) {
        debug_assert!(!name.is_empty());
        self.id_to_name.insert(id, name.to_string());
        self.name_to_id.insert(name.to_string(), id);
    }

    pub fn remove_id(&mut self, id: u16) {
        let Some(name) = self.get_name(id) else {
            return;
        };
        self.id_to_name.remove(&id);
        self.name_to_id.remove(&name);
    }

    pub fn erase_name(&mut self, name: &str) {
        let Some(id) = self.get_id(name) else {
            return;
        };
        self.id_to_name.remove(&id);
        self.name_to_id.remove(name);
    }

    pub fn get_name(&self, id: u16) -> Option<String> {
        self.id_to_name.get(&id).cloned()
    }

    pub fn get_id(&self, name: &str) -> Option<u16> {
        self.name_to_id.get(name).copied()
    }

    pub fn size(&self) -> usize {
        self.id_to_name.len()
    }
}
