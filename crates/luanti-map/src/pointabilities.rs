//! Pointabilities (upstream: src/util/pointabilities.{h,cpp}).

use crate::itemgroup::{itemgroup_get, ItemGroupList};
use crate::serialization::{Reader, SerializationError, Writer};
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(u8)]
pub enum PointabilityType {
    /// Can be pointed through.
    /// Note: This MUST be the 0-th item in the enum for backwards compat.
    /// Older Luanti versions send "pointable=false" as "0".
    PointableNot = 0,
    /// Is pointable.
    /// Note: This MUST be the 1-th item in the enum for backwards compat:
    /// Older Luanti versions send "pointable=true" as "1".
    Pointable = 1,
    /// Note: Since (u8) 2 is truthy, older clients will understand this as
    /// "pointable=true", which is a reasonable fallback.
    PointableBlocking = 2,
}

/// An object to store overridden pointable properties
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Pointabilities {
    /// Nodes
    pub nodes: HashMap<String, PointabilityType>,
    pub node_groups: HashMap<String, PointabilityType>,
    /// Objects
    pub objects: HashMap<String, PointabilityType>,
    pub object_groups: HashMap<String, PointabilityType>, // armor_groups
}

impl Pointabilities {
    /// Match functions return fitting pointability, otherwise the default
    /// pointability should be used.
    pub fn match_node(
        &self,
        name: &str,
        groups: &ItemGroupList,
    ) -> Option<PointabilityType> {
        self.nodes
            .get(name)
            .copied()
            .or_else(|| Self::match_groups(groups, &self.node_groups))
    }

    pub fn match_object(
        &self,
        name: &str,
        groups: &ItemGroupList,
    ) -> Option<PointabilityType> {
        self.objects
            .get(name)
            .copied()
            .or_else(|| Self::match_groups(groups, &self.object_groups))
    }

    /// For players only armor groups will work
    pub fn match_player(&self, groups: &ItemGroupList) -> Option<PointabilityType> {
        Self::match_groups(groups, &self.object_groups)
    }

    pub fn serialize(&self, os: &mut Writer) {
        os.write_u8(0); // version
        Self::serialize_type_map(os, &self.nodes);
        Self::serialize_type_map(os, &self.node_groups);
        Self::serialize_type_map(os, &self.objects);
        Self::serialize_type_map(os, &self.object_groups);
    }

    pub fn de_serialize(&mut self, is: &mut Reader<'_>) -> Result<(), SerializationError> {
        let version = is.read_u8()?;
        if version != 0 {
            return Err(SerializationError::Serialization(
                "unsupported Pointabilities version".into(),
            ));
        }
        Self::de_serialize_type_map(is, &mut self.nodes)?;
        Self::de_serialize_type_map(is, &mut self.node_groups)?;
        Self::de_serialize_type_map(is, &mut self.objects)?;
        Self::de_serialize_type_map(is, &mut self.object_groups)?;
        Ok(())
    }

    /// For a safe enum conversion.
    pub fn de_serialize_pointability_type(
        is: &mut Reader<'_>,
    ) -> Result<PointabilityType, SerializationError> {
        let pointable_type = is.read_u8()?;
        Ok(match pointable_type {
            0 => PointabilityType::PointableNot,
            1 => PointabilityType::Pointable,
            2 => PointabilityType::PointableBlocking,
            // Default to POINTABLE in case of unknown PointabilityType type.
            _ => PointabilityType::Pointable,
        })
    }

    pub fn serialize_pointability_type(os: &mut Writer, pointable_type: PointabilityType) {
        os.write_u8(pointable_type as u8);
    }

    pub fn to_string_pointability_type(pointable_type: PointabilityType) -> String {
        match pointable_type {
            PointabilityType::Pointable => "true".to_string(),
            PointabilityType::PointableNot => "false".to_string(),
            PointabilityType::PointableBlocking => "\"blocking\"".to_string(),
        }
    }

    fn match_groups(
        groups: &ItemGroupList,
        pointable_groups: &HashMap<String, PointabilityType>,
    ) -> Option<PointabilityType> {
        // prefers POINTABLE over POINTABLE_NOT over POINTABLE_BLOCKING
        let mut blocking = false;
        let mut not_pointable = false;
        for (name, ability) in pointable_groups {
            if itemgroup_get(groups, name) > 0 {
                match ability {
                    PointabilityType::Pointable => return Some(PointabilityType::Pointable),
                    PointabilityType::PointableNot => not_pointable = true,
                    PointabilityType::PointableBlocking => blocking = true,
                }
            }
        }
        if not_pointable {
            return Some(PointabilityType::PointableNot);
        }
        if blocking {
            return Some(PointabilityType::PointableBlocking);
        }
        None
    }

    fn serialize_type_map(os: &mut Writer, map: &HashMap<String, PointabilityType>) {
        os.write_u32(map.len() as u32);
        for (name, ty) in map {
            os.write_string16(name);
            os.write_u8(*ty as u8);
        }
    }

    fn de_serialize_type_map(
        is: &mut Reader<'_>,
        map: &mut HashMap<String, PointabilityType>,
    ) -> Result<(), SerializationError> {
        map.clear();
        let size = is.read_u32()?;
        for _ in 0..size {
            let name = is.read_string16()?;
            let ty = Self::de_serialize_pointability_type(is)?;
            map.insert(name, ty);
        }
        Ok(())
    }
}
