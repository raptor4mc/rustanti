//! MapNode (upstream: src/mapnode.{h,cpp}).
//!
//! All wire formats are bit-exact. C++ UB paths use wrapping arithmetic.
//! `deSerialize_pre22` returns an error instead of calling into the legacy
//! translation tables on its own — see `mapnode_translate_to_internal`.

use crate::irr_math::{Aabb3f, V3f, V3s16};
use crate::light::blend_light;
use crate::nodedef::{
    NodeDefManager, CPT2_4DIR,
    CPT2_COLORED_4DIR, CPT2_COLORED_FACEDIR, CPT2_COLORED_WALLMOUNTED, CPT2_DEGROTATE,
    CPT2_FACEDIR, CPT2_FLOWINGLIQUID, CPT2_LEVELED, CPT2_WALLMOUNTED, LIQUID_FLOWING,
    LIQUID_SOURCE, NDT_NODEBOX, NODEBOX_CONNECTED, NODEBOX_FIXED, NODEBOX_LEVELED,
    NODEBOX_REGULAR, NODEBOX_WALLMOUNTED,
};
use crate::content_mapnode::mapnode_translate_to_internal;
use crate::serialization::{
    ser_ver_supported_read, ser_ver_supported_write, Reader, SerializationError,
};

/// content_t denotes the content of a node
pub type ContentT = u16;
pub const CONTENT_MAX: ContentT = u16::MAX;

/// The maximum node ID that can be registered by mods.
pub const MAX_REGISTERED_CONTENT: ContentT = CONTENT_MAX - CONTENT_MAX / 10;

/// A solid walkable node with the texture unknown_node.png.
pub const CONTENT_UNKNOWN: ContentT = 125;
/// The common material through which the player can walk.
pub const CONTENT_AIR: ContentT = 126;
/// Ignored node.
pub const CONTENT_IGNORE: ContentT = 127;

/// Masks for MapNode.param2 of flowing liquids
pub const LIQUID_LEVEL_MASK: u8 = 0x07;
pub const LIQUID_FLOW_DOWN_MASK: u8 = 0x08;
/// maximum amount of liquid in a block
pub const LIQUID_LEVEL_MAX: u8 = LIQUID_LEVEL_MASK;
pub const LIQUID_LEVEL_SOURCE: u8 = LIQUID_LEVEL_MAX + 1;
pub const LIQUID_INFINITY_MASK: u8 = 0x80;
/// mask for leveled nodebox param2
pub const LEVELED_MASK: u8 = 0x7F;
pub const LEVELED_MAX: u8 = LEVELED_MASK;

/// Content lighting information that fits into a single byte.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ContentLightingFlags {
    pub light_source: u8, // 4 bits
    pub has_light: bool,
    pub light_propagates: bool,
    pub sunlight_propagates: bool,
}

impl ContentLightingFlags {
    pub fn to_u8(self) -> u8 {
        (self.light_source & 0x0f)
            | ((self.has_light as u8) << 4)
            | ((self.light_propagates as u8) << 5)
            | ((self.sunlight_propagates as u8) << 6)
    }
    pub fn from_u8(b: u8) -> Self {
        ContentLightingFlags {
            light_source: b & 0x0f,
            has_light: (b >> 4) & 1 != 0,
            light_propagates: (b >> 5) & 1 != 0,
            sunlight_propagates: (b >> 6) & 1 != 0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LightBank {
    Day,
    Night,
}

/// Simple rotation enum.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Rotation {
    Rotate0 = 0,
    Rotate90 = 1,
    Rotate180 = 2,
    Rotate270 = 3,
    RotateRand = 4,
}

/// This is the stuff what the whole world consists of.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MapNode {
    /// Main content
    pub param0: u16,
    /// Misc parameter. Initialized to 0. Light is stored here (day in low
    /// nibble, night in high nibble) for nodes with has_light.
    pub param1: u8,
    /// The second parameter. Initialized to 0.
    pub param2: u8,
}

impl MapNode {
    pub const fn new(content: ContentT, param1: u8, param2: u8) -> Self {
        MapNode {
            param0: content,
            param1,
            param2,
        }
    }
    pub const fn from_content(content: ContentT) -> Self {
        MapNode::new(content, 0, 0)
    }

    pub fn get_content(&self) -> ContentT {
        self.param0
    }
    pub fn set_content(&mut self, c: ContentT) {
        self.param0 = c;
    }
    pub fn get_param1(&self) -> u8 {
        self.param1
    }
    pub fn set_param1(&mut self, p: u8) {
        self.param1 = p;
    }
    pub fn get_param2(&self) -> u8 {
        self.param2
    }
    pub fn set_param2(&mut self, p: u8) {
        self.param2 = p;
    }

    pub fn set_light(&mut self, bank: LightBank, a_light: u8, f: ContentLightingFlags) {
        // If node doesn't contain light data, ignore this
        if !f.has_light {
            return;
        }
        if bank == LightBank::Day {
            self.param1 &= 0xf0;
            self.param1 |= a_light & 0x0f;
        } else {
            self.param1 &= 0x0f;
            self.param1 |= (a_light & 0x0f) << 4;
        }
    }

    /// Check if the light value for night differs from the light value for day.
    pub fn is_light_day_night_eq(&self, f: ContentLightingFlags) -> bool {
        !f.has_light || self.get_light(LightBank::Day, f) == self.get_light(LightBank::Night, f)
    }

    pub fn get_light(&self, bank: LightBank, f: ContentLightingFlags) -> u8 {
        let raw_light = self.get_light_raw(bank, f);
        f.light_source.max(raw_light)
    }

    /// Returns the node's light level from param1. If the node emits light,
    /// it is ignored.
    pub fn get_light_raw(&self, bank: LightBank, f: ContentLightingFlags) -> u8 {
        if f.has_light {
            if bank == LightBank::Day {
                self.param1 & 0x0f
            } else {
                (self.param1 >> 4) & 0x0f
            }
        } else {
            0
        }
    }

    /// 0 <= daylight_factor <= 1000, 0 <= return value <= LIGHT_SUN
    pub fn get_light_blend(&self, daylight_factor: u32, f: ContentLightingFlags) -> u8 {
        let lightday = self.get_light(LightBank::Day, f);
        let lightnight = self.get_light(LightBank::Night, f);
        blend_light(daylight_factor, lightday, lightnight)
    }

    pub fn get_face_dir(&self, nodemgr: &NodeDefManager, allow_wallmounted: bool) -> u8 {
        let f = nodemgr.get(self.get_content());
        if f.param_type_2 == CPT2_FACEDIR || f.param_type_2 == CPT2_COLORED_FACEDIR {
            return (self.get_param2() & 0x1F) % 24;
        }
        if f.param_type_2 == CPT2_4DIR || f.param_type_2 == CPT2_COLORED_4DIR {
            return self.get_param2() & 0x03;
        }
        if allow_wallmounted
            && (f.param_type_2 == CPT2_WALLMOUNTED || f.param_type_2 == CPT2_COLORED_WALLMOUNTED)
        {
            let wmountface = (self.get_param2() & 0x07).min(crate::directiontables::DWM_COUNT as u8 - 1);
            return crate::directiontables::WALLMOUNTED_TO_FACEDIR[wmountface as usize];
        }
        0
    }

    pub fn get_wall_mounted(&self, nodemgr: &NodeDefManager) -> u8 {
        let f = nodemgr.get(self.get_content());
        if f.param_type_2 == CPT2_WALLMOUNTED || f.param_type_2 == CPT2_COLORED_WALLMOUNTED {
            (self.get_param2() & 0x07).min(crate::directiontables::DWM_COUNT as u8 - 1)
        } else if f.drawtype == crate::nodedef::NDT_SIGNLIKE
            || f.drawtype == crate::nodedef::NDT_TORCHLIKE
            || f.drawtype == crate::nodedef::NDT_PLANTLIKE
            || f.drawtype == crate::nodedef::NDT_PLANTLIKE_ROOTED
        {
            1
        } else {
            0
        }
    }

    pub fn get_wall_mounted_dir(&self, nodemgr: &NodeDefManager) -> V3s16 {
        match self.get_wall_mounted(nodemgr) {
            2 => V3s16::new(1, 0, 0),
            3 => V3s16::new(-1, 0, 0),
            4 => V3s16::new(0, 0, 1),
            5 => V3s16::new(0, 0, -1),
            6 => V3s16::new(0, 1, 0),
            7 => V3s16::new(0, -1, 0),
            // 0, 1 and default
            _ => V3s16::new(0, 1, 0),
        }
    }

    /// @returns Rotation in range 0–239 (in 1.5° steps)
    pub fn get_deg_rotate(&self, nodemgr: &NodeDefManager) -> u8 {
        let f = nodemgr.get(self.get_content());
        if f.param_type_2 == crate::nodedef::CPT2_DEGROTATE {
            return self.get_param2() % 240;
        }
        if f.param_type_2 == crate::nodedef::CPT2_COLORED_DEGROTATE {
            return 10 * ((self.get_param2() & 0x1F) % 24);
        }
        0
    }

    pub fn rotate_along_y_axis(&mut self, nodemgr: &NodeDefManager, rot: Rotation) {
        let cpt2 = nodemgr.get(self.get_content()).param_type_2;

        if cpt2 == CPT2_FACEDIR
            || cpt2 == CPT2_COLORED_FACEDIR
            || cpt2 == CPT2_4DIR
            || cpt2 == CPT2_COLORED_4DIR
        {
            // Table value = rotated facedir
            // Columns: 0, 90, 180, 270 degrees rotation around vertical axis
            // Rotation is anticlockwise as seen from above (+Y)
            const ROTATE_FACEDIR: [u8; 24 * 4] = [
                0, 1, 2, 3, // Initial facedir 0 to 3
                1, 2, 3, 0,
                2, 3, 0, 1,
                3, 0, 1, 2,
                4, 13, 10, 19, // 4 to 7
                5, 14, 11, 16,
                6, 15, 8, 17,
                7, 12, 9, 18,
                8, 17, 6, 15, // 8 to 11
                9, 18, 7, 12,
                10, 19, 4, 13,
                11, 16, 5, 14,
                12, 9, 18, 7, // 12 to 15
                13, 10, 19, 4,
                14, 11, 16, 5,
                15, 8, 17, 6,
                16, 5, 14, 11, // 16 to 19
                17, 6, 15, 8,
                18, 7, 12, 9,
                19, 4, 13, 10,
                20, 23, 22, 21, // 20 to 23
                21, 20, 23, 22,
                22, 21, 20, 23,
                23, 22, 21, 20,
            ];
            if cpt2 == CPT2_FACEDIR || cpt2 == CPT2_COLORED_FACEDIR {
                let facedir = (self.param2 & 31) % 24;
                let index = (facedir * 4 + rot as u8) as usize;
                self.param2 &= !31;
                self.param2 |= ROTATE_FACEDIR[index];
            } else {
                let fourdir = self.param2 & 3;
                let index = (fourdir * 4 + rot as u8) as usize;
                self.param2 &= !3;
                self.param2 |= ROTATE_FACEDIR[index];
            }
        } else if cpt2 == CPT2_WALLMOUNTED || cpt2 == CPT2_COLORED_WALLMOUNTED {
            let wmountface = (self.param2 & 0x07).min(crate::directiontables::DWM_COUNT as u8 - 1);
            if wmountface <= 1 {
                return;
            }
            let oldrot: u8 = match wmountface - 2 {
                0 => 0,
                1 => 2,
                2 => 1,
                _ => 3, // wallmounted_to_rot table
            };
            self.param2 &= !7;
            // rot_to_wallmounted table, index = (oldrot - rot) & 3
            const ROT_TO_WALLMOUNTED: [u8; 4] = [2, 4, 3, 5];
            self.param2 |= ROT_TO_WALLMOUNTED[((oldrot.wrapping_sub(rot as u8)) & 3) as usize];
        } else if cpt2 == CPT2_DEGROTATE {
            let mut angle = self.param2 as i32; // in 1.5°
            angle += 60 * (rot as i32); // don’t do that on u8
            angle %= 240;
            self.param2 = angle as u8;
        } else if cpt2 == crate::nodedef::CPT2_COLORED_DEGROTATE {
            let mut angle = (self.param2 & 0x1F) as i32; // in 15°
            let color = self.param2 & 0xE0;
            angle += 6 * (rot as i32);
            angle %= 24;
            self.param2 = color | angle as u8;
        }
    }

    /// Gets list of node boxes (used for rendering (NDT_NODEBOX))
    pub fn get_node_boxes(
        &self,
        nodemgr: &NodeDefManager,
        boxes: &mut Vec<Aabb3f>,
        neighbors: u8,
    ) {
        let f = nodemgr.get(self.get_content());
        transform_node_box(self, &f.node_box, nodemgr, boxes, neighbors);
    }

    /// Gets list of selection boxes
    pub fn get_selection_boxes(
        &self,
        nodemgr: &NodeDefManager,
        boxes: &mut Vec<Aabb3f>,
        neighbors: u8,
    ) {
        let f = nodemgr.get(self.get_content());
        transform_node_box(self, &f.selection_box, nodemgr, boxes, neighbors);
    }

    /// Gets list of collision boxes
    pub fn get_collision_boxes(
        &self,
        nodemgr: &NodeDefManager,
        boxes: &mut Vec<Aabb3f>,
        neighbors: u8,
    ) {
        let f = nodemgr.get(self.get_content());
        if f.collision_box.fixed.is_empty() {
            transform_node_box(self, &f.node_box, nodemgr, boxes, neighbors);
        } else {
            transform_node_box(self, &f.collision_box, nodemgr, boxes, neighbors);
        }
    }

    /// Liquid/leveled helpers
    pub fn get_max_level(&self, nodemgr: &NodeDefManager) -> u8 {
        let f = nodemgr.get(self.get_content());
        // todo: after update in all games leave only if (f.param_type_2 ==
        if f.liquid_type == LIQUID_FLOWING || f.param_type_2 == CPT2_FLOWINGLIQUID {
            return LIQUID_LEVEL_MAX;
        }
        if f.leveled != 0 || f.param_type_2 == CPT2_LEVELED {
            return f.leveled_max;
        }
        0
    }

    pub fn get_level(&self, nodemgr: &NodeDefManager) -> u8 {
        let f = nodemgr.get(self.get_content());
        // todo: after update in all games leave only if (f.param_type_2 ==
        if f.liquid_type == LIQUID_SOURCE {
            return LIQUID_LEVEL_SOURCE;
        }
        if f.param_type_2 == CPT2_FLOWINGLIQUID {
            return self.get_param2() & LIQUID_LEVEL_MASK;
        }
        if f.liquid_type == LIQUID_FLOWING {
            // can remove if all param_type_2 set
            return self.get_param2() & LIQUID_LEVEL_MASK;
        }
        if f.param_type_2 == CPT2_LEVELED {
            let level = self.get_param2() & LEVELED_MASK;
            if level != 0 {
                return level;
            }
        }
        // Return static value from nodedef if param2 isn't used for level
        if f.leveled > f.leveled_max {
            return f.leveled_max;
        }
        f.leveled
    }

    pub fn set_level(&mut self, nodemgr: &NodeDefManager, mut level: i16) -> i8 {
        let mut rest: i8 = 0;
        let f = nodemgr.get(self.get_content()).clone();
        if f.param_type_2 == CPT2_FLOWINGLIQUID
            || f.liquid_type == LIQUID_FLOWING
            || f.liquid_type == LIQUID_SOURCE
        {
            if level <= 0 {
                // liquid can’t exist with zero level
                self.set_content(CONTENT_AIR);
                return 0;
            }
            if level >= LIQUID_LEVEL_SOURCE as i16 {
                rest = (level - LIQUID_LEVEL_SOURCE as i16) as i8;
                self.set_content(f.liquid_alternative_source_id);
                self.set_param2(0);
            } else {
                self.set_content(f.liquid_alternative_flowing_id);
                self.set_param2(
                    (level as u8 & LIQUID_LEVEL_MASK) | (self.get_param2() & !LIQUID_LEVEL_MASK),
                );
            }
        } else if f.param_type_2 == CPT2_LEVELED {
            if level < 0 {
                // zero means default for a leveled nodebox
                rest = level as i8;
                level = 0;
            } else if level > f.leveled_max as i16 {
                rest = (level - f.leveled_max as i16) as i8;
                level = f.leveled_max as i16;
            }
            self.set_param2(
                (level as u8 & LEVELED_MASK) | (self.get_param2() & !LEVELED_MASK),
            );
        }
        rest
    }

    pub fn add_level(&mut self, nodemgr: &NodeDefManager, add: i16) -> i8 {
        let mut level = self.get_level(nodemgr) as i16;
        level = level.wrapping_add(add);
        self.set_level(nodemgr, level)
    }

    /// `getNeighbors`: checks which neighbors does this node connect to.
    /// The upstream signature takes a `Map*`; here a node-lookup closure is
    /// used instead so the crate does not depend on the whole map class.
    pub fn get_neighbors(
        &self,
        p: V3s16,
        lookup: &dyn Fn(V3s16) -> MapNode,
        nodedef: &NodeDefManager,
    ) -> u8 {
        let mut neighbors: u8 = 0;
        let f = nodedef.get(self.get_content());
        // locate possible neighboring nodes to connect to
        if f.drawtype == NDT_NODEBOX && f.node_box.type_ == NODEBOX_CONNECTED {
            let mut check = |bitmask: u8, off: V3s16| {
                let n2 = lookup(V3s16::new(p.x + off.x, p.y + off.y, p.z + off.z));
                if nodedef.nodebox_connects(*self, n2, bitmask) {
                    neighbors |= bitmask;
                }
            };
            check(1, V3s16::new(0, 1, 0));
            check(2, V3s16::new(0, -1, 0));
            check(4, V3s16::new(0, 0, -1));
            check(8, V3s16::new(-1, 0, 0));
            check(16, V3s16::new(0, 0, 1));
            check(32, V3s16::new(1, 0, 0));
        }
        neighbors
    }

    /*
        Serialization functions
    */

    pub fn serialized_length(version: u8) -> Result<u32, SerializationError> {
        if !ser_ver_supported_read(version as i32) {
            return Err(SerializationError::VersionMismatch(
                "ERROR: MapNode format not supported".into(),
            ));
        }
        if version == 0 {
            return Ok(1);
        }
        if version <= 9 {
            return Ok(2);
        }
        if version <= 23 {
            return Ok(3);
        }
        Ok(4)
    }

    pub fn serialize(&self, dest: &mut [u8], version: u8) -> Result<(), SerializationError> {
        if !ser_ver_supported_write(version as i32) {
            return Err(SerializationError::VersionMismatch(
                "ERROR: MapNode format not supported".into(),
            ));
        }
        // Can't do this anymore; we have 16-bit dynamically allocated node IDs
        // in memory; conversion just won't work in this direction.
        if version < 24 {
            return Err(SerializationError::Serialization(
                "MapNode::serialize: serialization to version < 24 not possible".into(),
            ));
        }
        dest[0..2].copy_from_slice(&self.param0.to_be_bytes());
        dest[2] = self.param1;
        dest[3] = self.param2;
        Ok(())
    }

    pub fn de_serialize(&mut self, source: &[u8], version: u8) -> Result<(), SerializationError> {
        if !ser_ver_supported_read(version as i32) {
            return Err(SerializationError::VersionMismatch(
                "ERROR: MapNode format not supported".into(),
            ));
        }
        if version <= 21 {
            return self.de_serialize_pre22(source, version);
        }
        if version >= 24 {
            self.param0 = u16::from_be_bytes([source[0], source[1]]);
            self.param1 = source[2];
            self.param2 = source[3];
        } else {
            self.param0 = source[0] as u16;
            self.param1 = source[1];
            self.param2 = source[2];
            if self.param0 > 0x7F {
                self.param0 |= ((self.param2 & 0xF0) as u16) << 4;
                self.param2 &= 0x0F;
            }
        }
        Ok(())
    }

    /// Serializes a list of nodes in bulk format (first the content of all
    /// nodes, then the param1 of all nodes, then the param2 of all nodes).
    ///
    /// * version: serialization version. Must be >= 22
    /// * content_width: the number of bytes of content per node
    /// * params_width: the number of bytes of params per node
    /// * is_mono_block: if true, nodes is array of size 1
    pub fn serialize_bulk(
        version: i32,
        nodes: &[MapNode],
        nodecount: u32,
        content_width: u8,
        params_width: u8,
        is_mono_block: bool,
    ) -> Result<Vec<u8>, SerializationError> {
        if !ser_ver_supported_write(version) {
            return Err(SerializationError::VersionMismatch(
                "ERROR: MapNode format not supported".into(),
            ));
        }
        assert!(content_width == 2);
        assert!(params_width == 2);

        let mut databuf =
            vec![0u8; nodecount as usize * (content_width as usize + params_width as usize)];

        let mut p = 0usize;
        if is_mono_block {
            let n = nodes[0];
            for _ in 0..nodecount {
                databuf[p..p + 2].copy_from_slice(&n.param0.to_be_bytes());
                p += 2;
            }
            for _ in 0..nodecount {
                databuf[p] = n.param1;
                p += 1;
            }
            for _ in 0..nodecount {
                databuf[p] = n.param2;
                p += 1;
            }
        } else {
            for node in nodes.iter().take(nodecount as usize) {
                databuf[p..p + 2].copy_from_slice(&node.param0.to_be_bytes());
                p += 2;
            }
            for node in nodes.iter().take(nodecount as usize) {
                databuf[p] = node.param1;
                p += 1;
            }
            for node in nodes.iter().take(nodecount as usize) {
                databuf[p] = node.param2;
                p += 1;
            }
        }
        Ok(databuf)
    }

    /// Deserialize bulk node data
    pub fn de_serialize_bulk(
        is: &mut Reader<'_>,
        version: i32,
        nodes: &mut [MapNode],
        nodecount: u32,
        content_width: u8,
        params_width: u8,
    ) -> Result<(), SerializationError> {
        if !ser_ver_supported_read(version) {
            return Err(SerializationError::VersionMismatch(
                "ERROR: MapNode format not supported".into(),
            ));
        }
        if version < 22 || (content_width != 1 && content_width != 2) || params_width != 2 {
            return Err(SerializationError::Serialization(
                "Deserialize bulk node data error".into(),
            ));
        }

        // read data
        let len = (nodecount as usize) * (content_width as usize + params_width as usize);
        let databuf = is.take(len)?;

        // Deserialize content
        if content_width == 1 {
            for (i, node) in nodes.iter_mut().enumerate().take(nodecount as usize) {
                node.param0 = databuf[i] as u16;
            }
        } else if content_width == 2 {
            for (i, node) in nodes.iter_mut().enumerate().take(nodecount as usize) {
                node.param0 = u16::from_be_bytes([databuf[i * 2], databuf[i * 2 + 1]]);
            }
        }

        // Deserialize param1
        let start1 = content_width as usize * nodecount as usize;
        for (i, node) in nodes.iter_mut().enumerate().take(nodecount as usize) {
            node.param1 = databuf[start1 + i];
        }

        // Deserialize param2
        let start2 = (content_width as usize + 1) * nodecount as usize;
        if content_width == 1 {
            for (i, node) in nodes.iter_mut().enumerate().take(nodecount as usize) {
                node.param2 = databuf[start2 + i];
                if node.param0 > 0x7F {
                    node.param0 = node.param0.wrapping_shl(4);
                    node.param0 |= ((node.param2 & 0xF0) >> 4) as u16;
                    node.param2 &= 0x0F;
                }
            }
        } else if content_width == 2 {
            for (i, node) in nodes.iter_mut().enumerate().take(nodecount as usize) {
                node.param2 = databuf[start2 + i];
            }
        }
        Ok(())
    }

    /// Deprecated serialization method.
    ///
    /// Returns an error instead of silently applying the legacy translation
    /// when the caller passes an unsupported version; the legacy translation
    /// itself is applied via [`mapnode_translate_to_internal`].
    pub fn de_serialize_pre22(&mut self, source: &[u8], version: u8) -> Result<(), SerializationError> {
        if version <= 1 {
            self.param0 = source[0] as u16;
        } else if version <= 9 {
            self.param0 = source[0] as u16;
            self.param1 = source[1];
        } else {
            self.param0 = source[0] as u16;
            self.param1 = source[1];
            self.param2 = source[2];
            if self.param0 > 0x7f {
                self.param0 = self.param0.wrapping_shl(4);
                self.param0 |= ((self.param2 & 0xf0) >> 4) as u16;
                self.param2 &= 0x0f;
            }
        }

        // Convert special values from old version to new
        if version <= 19 {
            // In these versions, CONTENT_IGNORE and CONTENT_AIR
            // are 255 and 254
            // Version 19 is messed up with sometimes the old values and sometimes not
            if self.param0 == 255 {
                self.param0 = CONTENT_IGNORE;
            } else if self.param0 == 254 {
                self.param0 = CONTENT_AIR;
            }
        }

        // Translate to our known version
        *self = mapnode_translate_to_internal(*self, version);
        Ok(())
    }
}

/// `transformNodeBox` (upstream: mapnode.cpp)
pub fn transform_node_box(
    n: &MapNode,
    nodebox: &crate::nodedef::NodeBox,
    nodemgr: &NodeDefManager,
    boxes: &mut Vec<Aabb3f>,
    neighbors: u8,
) {
    const BS: f32 = 10.0;

    if nodebox.type_ == NODEBOX_FIXED || nodebox.type_ == NODEBOX_LEVELED {
        let facedir_full = n.get_face_dir(nodemgr, true);
        let axisdir = facedir_full >> 2;
        let facedir = facedir_full & 0x03;

        for aabb in &nodebox.fixed {
            let mut box_ = *aabb;
            if nodebox.type_ == NODEBOX_LEVELED {
                box_.max_edge.y = (-0.5 + n.get_level(nodemgr) as f32 / 64.0) * BS;
            }

            if facedir == 1 {
                box_.min_edge.rotate_xz_by(-90.0, V3f::splat(0.0));
                box_.max_edge.rotate_xz_by(-90.0, V3f::splat(0.0));
            } else if facedir == 2 {
                box_.min_edge.rotate_xz_by(180.0, V3f::splat(0.0));
                box_.max_edge.rotate_xz_by(180.0, V3f::splat(0.0));
            } else if facedir == 3 {
                box_.min_edge.rotate_xz_by(90.0, V3f::splat(0.0));
                box_.max_edge.rotate_xz_by(90.0, V3f::splat(0.0));
            }

            match axisdir {
                0 => {}
                1 => {
                    // z+
                    box_.min_edge.rotate_yz_by(90.0, V3f::splat(0.0));
                    box_.max_edge.rotate_yz_by(90.0, V3f::splat(0.0));
                }
                2 => {
                    // z-
                    box_.min_edge.rotate_yz_by(-90.0, V3f::splat(0.0));
                    box_.max_edge.rotate_yz_by(-90.0, V3f::splat(0.0));
                }
                3 => {
                    // x+
                    box_.min_edge.rotate_xy_by(-90.0, V3f::splat(0.0));
                    box_.max_edge.rotate_xy_by(-90.0, V3f::splat(0.0));
                }
                4 => {
                    // x-
                    box_.min_edge.rotate_xy_by(90.0, V3f::splat(0.0));
                    box_.max_edge.rotate_xy_by(90.0, V3f::splat(0.0));
                }
                5 => {
                    box_.min_edge.rotate_xy_by(-180.0, V3f::splat(0.0));
                    box_.max_edge.rotate_xy_by(-180.0, V3f::splat(0.0));
                }
                _ => {}
            }

            box_.repair();
            boxes.push(box_);
        }
    } else if nodebox.type_ == NODEBOX_WALLMOUNTED {
        let dir = n.get_wall_mounted_dir(nodemgr);
        let wall = n.get_wall_mounted(nodemgr);

        // top
        if dir == V3s16::new(0, 1, 0) {
            if wall == crate::directiontables::DwmS1 as u8 {
                let mut vertices = [
                    nodebox.wall_top.min_edge,
                    nodebox.wall_top.max_edge,
                ];
                for vertex in &mut vertices {
                    vertex.rotate_xz_by(90.0, V3f::splat(0.0));
                }
                let mut b = Aabb3f::from_point(vertices[0]);
                b.add_internal_point(vertices[1]);
                boxes.push(b);
            } else {
                boxes.push(nodebox.wall_top);
            }
        }
        // bottom
        else if dir == V3s16::new(0, -1, 0) {
            if wall == crate::directiontables::DwmS2 as u8 {
                let mut vertices = [
                    nodebox.wall_bottom.min_edge,
                    nodebox.wall_bottom.max_edge,
                ];
                for vertex in &mut vertices {
                    vertex.rotate_xz_by(-90.0, V3f::splat(0.0));
                }
                let mut b = Aabb3f::from_point(vertices[0]);
                b.add_internal_point(vertices[1]);
                boxes.push(b);
            } else {
                boxes.push(nodebox.wall_bottom);
            }
        }
        // side
        else {
            let mut vertices = [nodebox.wall_side.min_edge, nodebox.wall_side.max_edge];
            for vertex in &mut vertices {
                if dir == V3s16::new(-1, 0, 0) {
                    vertex.rotate_xz_by(0.0, V3f::splat(0.0));
                }
                if dir == V3s16::new(1, 0, 0) {
                    vertex.rotate_xz_by(180.0, V3f::splat(0.0));
                }
                if dir == V3s16::new(0, 0, -1) {
                    vertex.rotate_xz_by(90.0, V3f::splat(0.0));
                }
                if dir == V3s16::new(0, 0, 1) {
                    vertex.rotate_xz_by(-90.0, V3f::splat(0.0));
                }
            }
            let mut b = Aabb3f::from_point(vertices[0]);
            b.add_internal_point(vertices[1]);
            boxes.push(b);
        }
    } else if nodebox.type_ == NODEBOX_CONNECTED {
        let default_c = crate::nodedef::NodeBoxConnected::default();
        let c = nodebox
            .connected
            .as_deref()
            .unwrap_or(&default_c);

        boxes.extend_from_slice(&nodebox.fixed);

        if neighbors & 1 != 0 {
            boxes.extend_from_slice(&c.connect_top);
        } else {
            boxes.extend_from_slice(&c.disconnected_top);
        }
        if neighbors & 2 != 0 {
            boxes.extend_from_slice(&c.connect_bottom);
        } else {
            boxes.extend_from_slice(&c.disconnected_bottom);
        }
        if neighbors & 4 != 0 {
            boxes.extend_from_slice(&c.connect_front);
        } else {
            boxes.extend_from_slice(&c.disconnected_front);
        }
        if neighbors & 8 != 0 {
            boxes.extend_from_slice(&c.connect_left);
        } else {
            boxes.extend_from_slice(&c.disconnected_left);
        }
        if neighbors & 16 != 0 {
            boxes.extend_from_slice(&c.connect_back);
        } else {
            boxes.extend_from_slice(&c.disconnected_back);
        }
        if neighbors & 32 != 0 {
            boxes.extend_from_slice(&c.connect_right);
        } else {
            boxes.extend_from_slice(&c.disconnected_right);
        }
        if neighbors == 0 {
            boxes.extend_from_slice(&c.disconnected);
        }
        if neighbors < 4 {
            boxes.extend_from_slice(&c.disconnected_sides);
        }
    } else {
        // NODEBOX_REGULAR
        boxes.push(Aabb3f::from_coords(
            -BS / 2.0, -BS / 2.0, -BS / 2.0, BS / 2.0, BS / 2.0, BS / 2.0,
        ));
    }
}
