//! Static objects (upstream: src/staticobject.{h,cpp}).
//!
//! The upstream `StaticObject(s_obj, pos)` constructor copies data from a
//! `ServerActiveObject`; the Rust port takes type + static data explicitly.

use crate::irr_math::V3f;
use crate::serialization::{clamp_to_f1000, Reader, SerializationError, Writer};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct StaticObject {
    pub r#type: u8,
    pub pos: V3f,
    pub data: String,
}

impl StaticObject {
    pub fn new(object_type: u8, pos: V3f, data: String) -> Self {
        StaticObject {
            r#type: object_type,
            pos,
            data,
        }
    }

    pub fn serialize(&self, os: &mut Writer) {
        // type
        os.write_u8(self.r#type);
        // pos
        os.write_v3f1000(crate::irr_math::V3f::new(
            clamp_to_f1000(self.pos.x),
            clamp_to_f1000(self.pos.y),
            clamp_to_f1000(self.pos.z),
        ));
        // data
        os.write_string16(&self.data);
    }

    pub fn de_serialize(&mut self, is: &mut Reader<'_>, _version: u8) -> Result<(), SerializationError> {
        // type
        self.r#type = is.read_u8()?;
        // pos
        self.pos = is.read_v3f1000()?;
        // data
        self.data = is.read_string16()?;
        Ok(())
    }
}

pub struct StaticObjectList {
    /*
        NOTE: When an object is transformed to active, it is removed
        from m_stored and inserted to m_active.
    */
    m_stored: Vec<StaticObject>,
    m_active: BTreeMap<u16, StaticObject>,
}

impl Default for StaticObjectList {
    fn default() -> Self {
        StaticObjectList {
            m_stored: Vec::new(),
            m_active: BTreeMap::new(),
        }
    }
}

impl StaticObjectList {
    /// Inserts an object to the container.
    /// Id must be unique (active) or 0 (stored).
    pub fn insert(&mut self, id: u16, obj: StaticObject) {
        if id == 0 {
            self.m_stored.push(obj);
        } else {
            if self.m_active.contains_key(&id) {
                eprintln!(
                    "ERROR: StaticObjectList::insert(): id already exists"
                );
                panic!("StaticObjectList::insert()");
            }
            self.set_active(id, obj);
        }
    }

    pub fn remove(&mut self, id: u16) {
        debug_assert!(id != 0); // Pre-condition
        if self.m_active.remove(&id).is_none() {
            eprintln!("StaticObjectList::remove(): id={id} not found");
        }
    }

    pub fn serialize(&mut self, os: &mut Writer) {
        // Check for problems first
        self.m_stored.retain(|obj| {
            if obj.data.len() > u16::MAX as usize {
                eprintln!(
                    "StaticObjectList::serialize(): object has excessive static data ({}), deleting it.",
                    obj.data.len()
                );
                false
            } else {
                true
            }
        });
        self.m_active.retain(|_, obj| {
            if obj.data.len() > u16::MAX as usize {
                eprintln!(
                    "StaticObjectList::serialize(): object has excessive static data ({}), deleting it.",
                    obj.data.len()
                );
                false
            } else {
                true
            }
        });

        // version
        let version: u8 = 0;
        os.write_u8(version);

        // count
        let count = self.m_stored.len() + self.m_active.len();
        // Make sure it fits into u16, else it would get truncated and cause e.g.
        // issue #2610 (Invalid block data in database: unsupported NameIdMapping version).
        if count > u16::MAX as usize {
            eprintln!(
                "StaticObjectList::serialize(): too many objects ({count}) in list, not writing them to disk."
            );
            os.write_u16(0); // count = 0
            return;
        }
        os.write_u16(count as u16);

        for s_obj in &self.m_stored {
            s_obj.serialize(os);
        }

        for s_obj in self.m_active.values() {
            s_obj.serialize(os);
        }
    }

    pub fn de_serialize(&mut self, is: &mut Reader<'_>) -> Result<(), SerializationError> {
        if !self.m_active.is_empty() {
            eprintln!(
                "StaticObjectList::deSerialize(): deserializing objects while {} active objects already exist (not cleared). {} stored objects _were_ cleared",
                self.m_active.len(),
                self.m_stored.len()
            );
        }
        self.m_stored.clear();

        // version
        let version = is.read_u8()?;
        // count
        let count = is.read_u16()?;
        for _ in 0..count {
            let mut s_obj = StaticObject::default();
            s_obj.de_serialize(is, version)?;
            self.m_stored.push(s_obj);
        }
        Ok(())
    }

    pub fn store_active_object(&mut self, id: u16) -> bool {
        match self.m_active.remove(&id) {
            Some(obj) => {
                self.m_stored.push(obj);
                true
            }
            None => false,
        }
    }

    pub fn get_all_stored(&self) -> &[StaticObject] {
        &self.m_stored
    }

    pub fn get_all_actives(&self) -> &BTreeMap<u16, StaticObject> {
        &self.m_active
    }

    pub fn set_active(&mut self, id: u16, obj: StaticObject) {
        self.m_active.insert(id, obj);
    }

    pub fn get_active_size(&self) -> usize {
        self.m_active.len()
    }

    pub fn get_stored_size(&self) -> usize {
        self.m_stored.len()
    }

    pub fn clear_stored(&mut self) {
        self.m_stored.clear();
    }

    pub fn push_stored(&mut self, obj: StaticObject) {
        self.m_stored.push(obj);
    }

    pub fn clear(&mut self) {
        self.m_active.clear();
        self.m_stored.clear();
    }

    pub fn size(&self) -> usize {
        self.m_active.len() + self.m_stored.len()
    }
}
