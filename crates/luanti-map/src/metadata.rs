//! Metadata (upstream: src/metadata.{h,cpp} + nodemetadata.{h,cpp}).
//!
//! `SimpleMetadata` is the in-memory key-value store; `NodeMetadata` adds a
//! private-vars set and an inventory hook (upstream owns an `Inventory`;
//! here the inventory is provided through the [`InventoryHandle`] trait so
//! this crate does not depend on the inventory port).

use crate::irr_math::V3s16;
use crate::serialization::{Reader, SerializationError, Writer};
use std::collections::{BTreeMap, BTreeSet};

/// `StringMap` — upstream uses `std::map`, i.e. ordered, so BTreeMap.
pub type StringMap = BTreeMap<String, String>;

pub const MAP_BLOCKSIZE: i16 = 16;

/// Basic metadata interface (`IMetadata`). The C++ virtual dispatch is
/// modeled as a trait; `SimpleMetadata` provides the in-memory implementation.
pub trait IMetadata {
    fn clear(&mut self);

    /// Key-value related
    fn contains(&self, name: &str) -> bool;

    /// Returns whether the metadata was (potentially) changed.
    fn set_string(&mut self, name: &str, var: &str) -> bool;

    fn remove_string(&mut self, name: &str) -> bool {
        self.set_string(name, "")
    }

    fn get_strings(&self) -> &StringMap;

    fn get_keys(&self) -> Vec<String>;

    /// Returns None to indicate absence of value.
    fn get_string_raw(&self, name: &str) -> Option<&str>;

    /// Simple getters, possible due to in-memory storage.
    /// Upstream `IMetadata::getString` resolves `${...}` variables with at
    /// most one level of recursion (recursion <= 1).
    fn get_string(&self, name: &str) -> String {
        match self.get_string_raw(name) {
            None => String::new(),
            Some(raw) => self.resolve_string(raw, 0, true),
        }
    }

    /// If the entry is present, puts the value in str and returns true;
    /// otherwise just returns false.
    fn get_string_to_ref(&self, name: &str, str_: &mut String) -> bool {
        match self.get_string_raw(name) {
            None => false,
            Some(raw) => {
                *str_ = self.resolve_string(raw, 0, true);
                true
            }
        }
    }

    /// Add support for variable names in values.
    fn resolve_string(&self, str_: &str, recursion: u16, _deprecated: bool) -> String {
        if recursion <= 1
            && str_.starts_with("${")
            && str_.ends_with('}')
            && str_.len() >= 3
        {
            return self.get_string(&str_[2..str_.len() - 1]);
        }
        str_.to_string()
    }
}

/// `operator==` for any two `IMetadata`
pub fn metadata_eq(a: &dyn IMetadata, b: &dyn IMetadata) -> bool {
    let this_map = a.get_strings();
    let other_map = b.get_strings();
    if this_map.len() != other_map.len() {
        return false;
    }
    for (k, v) in this_map {
        if other_map.get(k) != Some(v) {
            return false;
        }
    }
    true
}

/// Simple metadata parent class (in-memory storage)
#[derive(Debug, Clone, Default)]
pub struct SimpleMetadata {
    m_stringvars: StringMap,
    m_modified: bool,
}

impl IMetadata for SimpleMetadata {
    fn clear(&mut self) {
        self.m_stringvars.clear();
        self.m_modified = true;
    }

    fn contains(&self, name: &str) -> bool {
        self.m_stringvars.contains_key(name)
    }

    fn set_string(&mut self, name: &str, var: &str) -> bool {
        if var.is_empty() {
            if self.m_stringvars.remove(name).is_none() {
                return false;
            }
        } else if let Some(existing) = self.m_stringvars.get(name) {
            if existing == var {
                return false;
            }
            self.m_stringvars.insert(name.to_string(), var.to_string());
        } else {
            self.m_stringvars.insert(name.to_string(), var.to_string());
        }
        self.m_modified = true;
        true
    }

    fn get_strings(&self) -> &StringMap {
        &self.m_stringvars
    }

    fn get_keys(&self) -> Vec<String> {
        self.m_stringvars.keys().cloned().collect()
    }

    fn get_string_raw(&self, name: &str) -> Option<&str> {
        self.m_stringvars.get(name).map(|s| s.as_str())
    }
}

impl SimpleMetadata {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn empty(&self) -> bool {
        self.m_stringvars.is_empty()
    }

    pub fn size(&self) -> usize {
        self.m_stringvars.len()
    }

    pub fn is_modified(&self) -> bool {
        self.m_modified
    }

    pub fn set_modified(&mut self, v: bool) {
        self.m_modified = v;
    }
}

/// Inventory hook for `NodeMetadata` (upstream: `std::unique_ptr<Inventory>`).
/// The inventory port lives elsewhere, so this crate talks to it through a
/// trait object.
pub trait InventoryHandle {
    fn clear(&mut self);
    /// `Inventory::getLists().empty()`
    fn is_empty(&self) -> bool;
    /// `Inventory::serialize(os)`
    fn serialize(&self, os: &mut Writer);
    /// `Inventory::deSerialize(is)`
    fn de_serialize(&mut self, is: &mut Reader<'_>) -> Result<(), SerializationError>;
    /// List-level access for callers that host a concrete `Inventory`
    /// (legacy metadata conversion, tests). Returns None by default.
    fn inventory_mut(&mut self) -> Option<&mut crate::inventory::Inventory> {
        let _ = self;
        None
    }
}

/// `impl InventoryHandle for Inventory` — the concrete port of upstream's
/// owned `Inventory` inside `NodeMetadata`.
impl InventoryHandle for crate::inventory::Inventory {
    fn clear(&mut self) {
        crate::inventory::Inventory::clear(self);
    }

    fn is_empty(&self) -> bool {
        self.get_lists().is_empty()
    }

    fn serialize(&self, os: &mut Writer) {
        // Inventory serializes via the textual wire writer; embed its output.
        let mut w = crate::wire::Writer::new();
        self.serialize(&mut w, false);
        os.buf.extend_from_slice(w.as_slice());
    }

    fn de_serialize(&mut self, is: &mut Reader<'_>) -> Result<(), SerializationError> {
        // Upstream reads text lines until "EndInventory"; consume exactly
        // that part of the binary stream, then unread the rest.
        let start = is.pos();
        let rest = is.take(is.remaining())?;
        let mut used = rest.len();
        for term in [b"EndInventory\n".as_slice(), b"end\n".as_slice()] {
            if let Some(idx) = find_subslice(rest, term) {
                used = idx + term.len();
                break;
            }
        }
        let text = String::from_utf8_lossy(&rest[..used]).into_owned();
        let mut cur = crate::wire::TextCursor::new(text.as_bytes());
        let r = self
            .de_serialize(&mut cur, None)
            .map_err(|e| SerializationError::Serialization(format!("{e}")));
        is.set_pos(start + used);
        r
    }

    fn inventory_mut(&mut self) -> Option<&mut crate::inventory::Inventory> {
        Some(self)
    }
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack
        .windows(needle.len())
        .position(|w| w == needle)
}

/// NodeMetadata stores arbitrary amounts of data for special blocks.
/// Used for furnaces, chests and signs.
pub struct NodeMetadata {
    base: SimpleMetadata,
    inventory: Box<dyn InventoryHandle>,
    privatevars: BTreeSet<String>,
}

impl std::fmt::Debug for NodeMetadata {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NodeMetadata")
            .field("stringvars", &self.base.m_stringvars)
            .field("privatevars", &self.privatevars)
            .finish_non_exhaustive()
    }
}

impl IMetadata for NodeMetadata {
    fn clear(&mut self) {
        self.base.clear();
        self.privatevars.clear();
        self.inventory.clear();
    }

    fn contains(&self, name: &str) -> bool {
        self.base.contains(name)
    }

    fn set_string(&mut self, name: &str, var: &str) -> bool {
        self.base.set_string(name, var)
    }

    fn get_strings(&self) -> &StringMap {
        self.base.get_strings()
    }

    fn get_keys(&self) -> Vec<String> {
        self.base.get_keys()
    }

    fn get_string_raw(&self, name: &str) -> Option<&str> {
        self.base.get_string_raw(name)
    }
}

impl NodeMetadata {
    pub fn new(inventory: Box<dyn InventoryHandle>) -> Self {
        NodeMetadata {
            base: SimpleMetadata::new(),
            inventory,
            privatevars: BTreeSet::new(),
        }
    }

    pub fn get_inventory(&self) -> &dyn InventoryHandle {
        self.inventory.as_ref()
    }

    pub fn get_inventory_mut(&mut self) -> &mut dyn InventoryHandle {
        self.inventory.as_mut()
    }

    pub fn serialize(&self, os: &mut Writer, version: u8, disk: bool) {
        let num_vars = if disk {
            self.base.m_stringvars.len()
        } else {
            self.count_non_private()
        };
        os.write_u32(num_vars as u32);
        for (name, var) in &self.base.m_stringvars {
            let priv_ = self.is_private(name);
            if !disk && priv_ {
                continue;
            }
            os.write_string16(name);
            os.write_string32(var);
            if version >= 2 {
                os.write_u8(if priv_ { 1 } else { 0 });
            }
        }

        self.inventory.serialize(os);
    }

    pub fn de_serialize(&mut self, is: &mut Reader<'_>, version: u8) -> Result<(), SerializationError> {
        self.clear();
        let num_vars = is.read_u32()?;
        for _ in 0..num_vars {
            let name = is.read_string16()?;
            let var = is.read_string32()?;
            self.base.m_stringvars.insert(name.clone(), var);
            if version >= 2 && is.read_u8()? == 1 {
                self.privatevars.insert(name);
            }
        }

        self.inventory.de_serialize(is)?;
        Ok(())
    }

    pub fn empty(&self) -> bool {
        self.base.empty() && self.inventory.is_empty()
    }

    pub fn is_private(&self, name: &str) -> bool {
        self.privatevars.contains(name)
    }

    /// Marks a key as private.
    /// @return metadata modified?
    pub fn mark_private(&mut self, name: &str, set: bool) -> bool {
        if set {
            self.privatevars.insert(name.to_string())
        } else {
            self.privatevars.remove(name)
        }
    }

    fn count_non_private(&self) -> usize {
        // m_privatevars can contain names not actually present
        // DON'T: return m_stringvars.size() - m_privatevars.size();
        self.base
            .m_stringvars
            .keys()
            .filter(|name| !self.is_private(name))
            .count()
    }
}

/// `NodeMetadataMap`
pub type NodeMetadataMap = BTreeMap<V3s16, NodeMetadata>;

/// List of metadata of all the nodes of a block
pub struct NodeMetadataList {
    // (FIXME upstream: owning vs. borrowing pointers depending on a variable)
    m_is_metadata_owner: bool,
    /// placeholder to silence dead-field lint; see new()
    #[allow(dead_code)]
    _owner_note: (),
    m_data: NodeMetadataMap,
}

impl Default for NodeMetadataList {
    fn default() -> Self {
        NodeMetadataList::new(true)
    }
}

impl NodeMetadataList {
    pub fn new(is_metadata_owner: bool) -> Self {
        NodeMetadataList {
            m_is_metadata_owner: is_metadata_owner,
            _owner_note: (),
            m_data: NodeMetadataMap::new(),
        }
    }

    pub fn serialize(&self, os: &mut Writer, blockver: u8, disk: bool, absolute_pos: bool, include_empty: bool) {
        /*
            Version 0 is a placeholder for "nothing to see here; go away."
        */
        let count = if include_empty {
            self.m_data.len()
        } else {
            self.count_non_empty()
        };
        if count == 0 {
            os.write_u8(0); // version
            return;
        }

        let version: u8 = if blockver > 27 { 2 } else { 1 };
        os.write_u8(version);
        os.write_u16(count as u16);

        for (p, data) in &self.m_data {
            if !include_empty && data.empty() {
                continue;
            }

            if absolute_pos {
                os.write_s16(p.x);
                os.write_s16(p.y);
                os.write_s16(p.z);
            } else {
                // Serialize positions within a mapblock
                let p16: u16 = ((p.z as u16 * MAP_BLOCKSIZE as u16) + p.y as u16)
                    * MAP_BLOCKSIZE as u16
                    + p.x as u16;
                os.write_u16(p16);
            }
            data.serialize(os, version, disk);
        }
    }

    /// The caller supplies an inventory factory so new `NodeMetadata`s can be
    /// created during deserialization (upstream passes `IItemDefManager`).
    pub fn de_serialize(
        &mut self,
        is: &mut Reader<'_>,
        inventory_factory: &dyn Fn() -> Box<dyn InventoryHandle>,
        absolute_pos: bool,
    ) -> Result<(), SerializationError> {
        self.clear();

        let version = is.read_u8()?;

        if version == 0 {
            // Nothing
            return Ok(());
        }

        if version > 2 {
            return Err(SerializationError::Serialization(format!(
                "NodeMetadataList::deSerialize: version {version} not supported"
            )));
        }

        let count = is.read_u16()?;

        for _ in 0..count {
            let p: V3s16;
            if absolute_pos {
                p = V3s16::new(is.read_s16()?, is.read_s16()?, is.read_s16()?);
            } else {
                let mut p16 = is.read_u16()?;
                let x = p16 & (MAP_BLOCKSIZE as u16 - 1);
                p16 /= MAP_BLOCKSIZE as u16;
                let y = p16 & (MAP_BLOCKSIZE as u16 - 1);
                p16 /= MAP_BLOCKSIZE as u16;
                let z = p16;
                p = V3s16::new(x as i16, y as i16, z as i16);
            }
            if self.m_data.contains_key(&p) {
                eprintln!(
                    "NodeMetadataList::deSerialize(): already set data at position ({},{},{}): Ignoring.",
                    p.x, p.y, p.z
                );
                continue;
            }

            let mut data = NodeMetadata::new(inventory_factory());
            data.de_serialize(is, version)?;
            self.m_data.insert(p, data);
        }
        Ok(())
    }

    /// Return all keys
    pub fn get_all_keys(&self) -> Vec<V3s16> {
        self.m_data.keys().copied().collect()
    }

    /// Get pointer to data
    pub fn get(&self, p: V3s16) -> Option<&NodeMetadata> {
        self.m_data.get(&p)
    }

    pub fn get_mut(&mut self, p: V3s16) -> Option<&mut NodeMetadata> {
        self.m_data.get_mut(&p)
    }

    /// @brief Deletes data. Returns the old data (if it was owned).
    pub fn remove(&mut self, p: V3s16) -> Option<NodeMetadata> {
        let olddata = self.m_data.get_mut(&p)?;
        if self.m_is_metadata_owner {
            // clearing can throw an exception due to the invlist resize
            // lock, which we don't want to happen in the noexcept
            // destructor => call clear first (upstream comment)
            olddata.clear();
        }
        self.m_data.remove(&p)
    }

    /// @brief Deletes old data and sets a new one.
    /// @return the old data (if it was owned)
    pub fn set(&mut self, p: V3s16, d: NodeMetadata) -> Option<NodeMetadata> {
        let ret = self.remove(p);
        self.m_data.insert(p, d);
        ret
    }

    /// @brief Deletes all entries
    /// @warning Make sure no pointers are still in use!
    pub fn clear(&mut self) {
        self.m_data.clear();
    }

    pub fn size(&self) -> usize {
        self.m_data.len()
    }

    pub fn iter(&self) -> impl Iterator<Item = (&V3s16, &NodeMetadata)> {
        self.m_data.iter()
    }

    fn count_non_empty(&self) -> usize {
        self.m_data.values().filter(|d| !d.empty()).count()
    }
}
