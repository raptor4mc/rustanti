//! Object properties (upstream: `src/object_properties.{h,cpp}`).

// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2013 celeron55, Perttu Ahola <celeron55@gmail.com>

use luanti_irr::SColor;

use crate::irr_math::{Aabb3f, V3f};
use crate::mapnode::{MapNode, CONTENT_IGNORE};
use crate::pointabilities::PointabilityType;
use crate::serialization::{Reader, SerializationError, Writer};

/// `ObjectVisual`
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum ObjectVisual {
    #[default]
    Unknown = 0,
    Sprite = 1,
    UprightSprite = 2,
    Cube = 3,
    Mesh = 4,
    Item = 5,
    WieldItem = 6,
    Node = 7,
}

/// `es_ObjectVisual` (enum <-> string mapping)
pub fn object_visual_to_string(visual: ObjectVisual) -> &'static str {
    match visual {
        ObjectVisual::Unknown => "unknown",
        ObjectVisual::Sprite => "sprite",
        ObjectVisual::UprightSprite => "upright_sprite",
        ObjectVisual::Cube => "cube",
        ObjectVisual::Mesh => "mesh",
        ObjectVisual::Item => "item",
        ObjectVisual::WieldItem => "wielditem",
        ObjectVisual::Node => "node",
    }
}

pub fn string_to_object_visual(s: &str) -> Option<ObjectVisual> {
    match s {
        "unknown" => Some(ObjectVisual::Unknown),
        "sprite" => Some(ObjectVisual::Sprite),
        "upright_sprite" => Some(ObjectVisual::UprightSprite),
        "cube" => Some(ObjectVisual::Cube),
        "mesh" => Some(ObjectVisual::Mesh),
        "item" => Some(ObjectVisual::Item),
        "wielditem" => Some(ObjectVisual::WieldItem),
        "node" => Some(ObjectVisual::Node),
        _ => None,
    }
}

/// `StepUpMode`
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum StepUpMode {
    #[default]
    Legacy = 0,
    Floaty = 1,
    Rigid = 2,
}

/// `es_StepUpMode`
pub fn step_up_mode_to_string(mode: StepUpMode) -> &'static str {
    match mode {
        StepUpMode::Legacy => "legacy",
        StepUpMode::Floaty => "floaty",
        StepUpMode::Rigid => "rigid",
    }
}

pub fn string_to_step_up_mode(s: &str) -> Option<StepUpMode> {
    match s {
        "legacy" => Some(StepUpMode::Legacy),
        "floaty" => Some(StepUpMode::Floaty),
        "rigid" => Some(StepUpMode::Rigid),
        _ => None,
    }
}

fn fmt_v3(v: &V3f) -> String {
    format!("({},{},{})", v.x, v.y, v.z)
}

fn put_color(os: &mut String, color: SColor) {
    os.push('"');
    os.push_str(&color.get_alpha().to_string());
    os.push(',');
    os.push_str(&color.get_red().to_string());
    os.push(',');
    os.push_str(&color.get_green().to_string());
    os.push(',');
    os.push_str(&color.get_blue().to_string());
    os.push_str("\" ");
}

/// `ObjectProperties`
#[derive(Debug, Clone)]
pub struct ObjectProperties {
    pub textures: Vec<String>,
    pub colors: Vec<SColor>, // Currently unused
    /// Values are BS=1
    pub collisionbox: Aabb3f,
    /// Values are BS=1
    pub selectionbox: Aabb3f,
    pub visual: ObjectVisual,
    pub mesh: String,
    pub damage_texture_modifier: String,
    pub nametag: String,
    pub infotext: String,
    /// For dropped items, this contains the serialized item.
    pub wield_item: String,
    pub visual_size: V3f,
    pub nametag_color: SColor,
    pub nametag_bgcolor: Option<SColor>,
    pub spritediv: crate::activeobject::V2s16,
    pub initial_sprite_basepos: crate::activeobject::V2s16,
    pub stepheight: f32,
    pub automatic_rotate: f32,
    pub automatic_face_movement_dir_offset: f32,
    pub automatic_face_movement_max_rotation_per_sec: f32,
    pub eye_height: f32,
    pub zoom_fov: f32,
    pub nametag_fontsize: Option<u32>,
    pub node: MapNode,
    pub hp_max: u16,
    pub breath_max: u16,
    pub glow: i8,
    pub pointable: PointabilityType,
    // In a future protocol these could be a flag field.
    pub physical: bool,
    pub collide_with_objects: bool,
    pub rotate_selectionbox: bool,
    pub is_visible: bool,
    pub makes_footstep_sound: bool,
    pub automatic_face_movement_dir: bool,
    pub backface_culling: bool,
    pub static_save: bool,
    pub use_texture_alpha: bool,
    pub shaded: bool,
    pub show_on_minimap: bool,
    pub nametag_scale_z: bool,
    pub step_up_mode: StepUpMode,
}

impl Default for ObjectProperties {
    /// `ObjectProperties::ObjectProperties`
    fn default() -> Self {
        ObjectProperties {
            textures: vec!["no_texture.png".to_string()],
            colors: Vec::new(),
            collisionbox: Aabb3f::from_coords(-0.5, -0.5, -0.5, 0.5, 0.5, 0.5),
            selectionbox: Aabb3f::from_coords(-0.5, -0.5, -0.5, 0.5, 0.5, 0.5),
            visual: ObjectVisual::Sprite,
            mesh: String::new(),
            damage_texture_modifier: "^[brighten".to_string(),
            nametag: String::new(),
            infotext: String::new(),
            wield_item: String::new(),
            visual_size: V3f::new(1.0, 1.0, 1.0),
            nametag_color: SColor::argb(255, 255, 255, 255),
            nametag_bgcolor: None,
            spritediv: crate::activeobject::V2s16::new(1, 1),
            initial_sprite_basepos: crate::activeobject::V2s16::new(0, 0),
            stepheight: 0.0,
            automatic_rotate: 0.0,
            automatic_face_movement_dir_offset: 0.0,
            automatic_face_movement_max_rotation_per_sec: -1.0,
            eye_height: 1.625,
            zoom_fov: 0.0,
            nametag_fontsize: None,
            node: MapNode::new(CONTENT_IGNORE, 0, 0),
            hp_max: 1,
            breath_max: 0,
            glow: 0,
            pointable: PointabilityType::Pointable,
            physical: false,
            collide_with_objects: true,
            rotate_selectionbox: false,
            is_visible: true,
            makes_footstep_sound: false,
            automatic_face_movement_dir: false,
            backface_culling: true,
            static_save: true,
            use_texture_alpha: false,
            shaded: true,
            show_on_minimap: false,
            nametag_scale_z: false,
            step_up_mode: StepUpMode::Legacy,
        }
    }
}

impl PartialEq for ObjectProperties {
    /// `operator==` — member-wise via the same field list as upstream `tie()`.
    fn eq(&self, other: &Self) -> bool {
        self.textures == other.textures
            && self.colors == other.colors
            && self.collisionbox == other.collisionbox
            && self.selectionbox == other.selectionbox
            && self.visual == other.visual
            && self.mesh == other.mesh
            && self.damage_texture_modifier == other.damage_texture_modifier
            && self.nametag == other.nametag
            && self.infotext == other.infotext
            && self.wield_item == other.wield_item
            && self.visual_size == other.visual_size
            && self.nametag_color == other.nametag_color
            && self.nametag_bgcolor == other.nametag_bgcolor
            && self.nametag_fontsize == other.nametag_fontsize
            && self.spritediv == other.spritediv
            && self.initial_sprite_basepos == other.initial_sprite_basepos
            && self.stepheight == other.stepheight
            && self.automatic_rotate == other.automatic_rotate
            && self.automatic_face_movement_dir_offset == other.automatic_face_movement_dir_offset
            && self.automatic_face_movement_max_rotation_per_sec
                == other.automatic_face_movement_max_rotation_per_sec
            && self.eye_height == other.eye_height
            && self.zoom_fov == other.zoom_fov
            && self.node == other.node
            && self.hp_max == other.hp_max
            && self.breath_max == other.breath_max
            && self.glow == other.glow
            && self.pointable == other.pointable
            && self.physical == other.physical
            && self.collide_with_objects == other.collide_with_objects
            && self.rotate_selectionbox == other.rotate_selectionbox
            && self.is_visible == other.is_visible
            && self.makes_footstep_sound == other.makes_footstep_sound
            && self.automatic_face_movement_dir == other.automatic_face_movement_dir
            && self.backface_culling == other.backface_culling
            && self.static_save == other.static_save
            && self.use_texture_alpha == other.use_texture_alpha
            && self.shaded == other.shaded
            && self.show_on_minimap == other.show_on_minimap
            && self.nametag_scale_z == other.nametag_scale_z
            && self.step_up_mode == other.step_up_mode
    }
}

impl ObjectProperties {
    /// `dump`
    pub fn dump(&self) -> String {
        let mut os = String::new();
        os.push_str(&format!("hp_max={}", self.hp_max));
        os.push_str(&format!(", breath_max={}", self.breath_max));
        os.push_str(&format!(", physical={}", self.physical));
        os.push_str(&format!(", collideWithObjects={}", self.collide_with_objects));
        os.push_str(&format!(
            ", collisionbox={},{}",
            fmt_v3(&self.collisionbox.min_edge),
            fmt_v3(&self.collisionbox.max_edge)
        ));
        os.push_str(&format!(
            ", visual={}",
            object_visual_to_string(self.visual)
        ));
        os.push_str(&format!(", mesh={}", self.mesh));
        os.push_str(&format!(
            ", visual_size=({},{},{})",
            self.visual_size.x, self.visual_size.y, self.visual_size.z
        ));
        os.push_str(", textures=[");
        for texture in &self.textures {
            os.push_str(&format!("\"{}\" ", texture));
        }
        os.push_str("]");
        os.push_str(", colors=[");
        for color in &self.colors {
            put_color(&mut os, *color);
        }
        os.push_str("]");
        os.push_str(&format!(
            ", spritediv=({},{})",
            self.spritediv.x, self.spritediv.y
        ));
        os.push_str(&format!(
            ", initial_sprite_basepos=({},{})",
            self.initial_sprite_basepos.x, self.initial_sprite_basepos.y
        ));
        os.push_str(&format!(", is_visible={}", self.is_visible));
        os.push_str(&format!(
            ", makes_footstep_sound={}",
            self.makes_footstep_sound
        ));
        os.push_str(&format!(", automatic_rotate={}", self.automatic_rotate));
        os.push_str(&format!(", backface_culling={}", self.backface_culling));
        os.push_str(&format!(", glow={}", self.glow));
        os.push_str(&format!(", nametag={}", self.nametag));
        os.push_str(", nametag_color=");
        put_color(&mut os, self.nametag_color);
        os.push_str(", nametag_bgcolor=");
        if let Some(bg) = self.nametag_bgcolor {
            put_color(&mut os, bg);
        } else {
            os.push_str("=null ");
        }
        os.push_str(", nametag_fontsize=");
        if let Some(fs) = self.nametag_fontsize {
            os.push_str(&format!("={} ", fs));
        } else {
            os.push_str("=null ");
        }
        os.push_str(&format!(
            ", selectionbox={},{}",
            fmt_v3(&self.selectionbox.min_edge),
            fmt_v3(&self.selectionbox.max_edge)
        ));
        os.push_str(&format!(
            ", rotate_selectionbox={}",
            self.rotate_selectionbox
        ));
        os.push_str(&format!(
            ", pointable={}",
            crate::pointabilities::Pointabilities::to_string_pointability_type(self.pointable)
        ));
        os.push_str(&format!(", static_save={}", self.static_save));
        os.push_str(&format!(", eye_height={}", self.eye_height));
        os.push_str(&format!(", zoom_fov={}", self.zoom_fov));
        os.push_str(&format!(
            ", node=({}, {}, {})",
            self.node.get_content(),
            self.node.get_param1(),
            self.node.get_param2()
        ));
        os.push_str(&format!(", use_texture_alpha={}", self.use_texture_alpha));
        os.push_str(&format!(
            ", damage_texture_modifier={}",
            self.damage_texture_modifier
        ));
        os.push_str(&format!(", shaded={}", self.shaded));
        os.push_str(&format!(", show_on_minimap={}", self.show_on_minimap));
        os.push_str(&format!(", nametag_scale_z={}", self.nametag_scale_z));
        os.push_str(&format!(
            ", step_up_mode={}",
            step_up_mode_to_string(self.step_up_mode)
        ));
        os
    }

    /// `validate` — checks limits of some important properties that'd cause
    /// exceptions later on. Returns true if a problem was found.
    pub fn validate(&mut self) -> bool {
        let func = "ObjectProperties::validate(): ";
        let mut ret = true;

        // cf. where serializeString16 is used below
        for (i, texture) in self.textures.iter_mut().enumerate() {
            if texture.len() > u16::MAX as usize {
                eprintln!(
                    "{}texture {} has excessive length, clearing it.",
                    func,
                    i + 1
                );
                texture.clear();
                ret = false;
            }
        }
        if self.nametag.len() > u16::MAX as usize {
            eprintln!("{}nametag has excessive length, clearing it.", func);
            self.nametag.clear();
            ret = false;
        }
        if self.infotext.len() > u16::MAX as usize {
            eprintln!("{}infotext has excessive length, clearing it.", func);
            self.infotext.clear();
            ret = false;
        }
        if self.wield_item.len() > u16::MAX as usize {
            eprintln!("{}wield_item has excessive length, clearing it.", func);
            self.wield_item.clear();
            ret = false;
        }

        ret
    }

    /// `serialize`
    pub fn serialize(&self, os: &mut Writer) {
        os.write_u8(4); // PROTOCOL_VERSION >= 37
        os.write_u16(self.hp_max);
        os.write_u8(self.physical as u8);
        os.write_f32(0.0); // Removed property (weight)
        os.write_v3f32(self.collisionbox.min_edge);
        os.write_v3f32(self.collisionbox.max_edge);
        os.write_v3f32(self.selectionbox.min_edge);
        os.write_v3f32(self.selectionbox.max_edge);
        crate::pointabilities::Pointabilities::serialize_pointability_type(os, self.pointable);

        // Convert to string for compatibility
        os.write_string16(object_visual_to_string(self.visual));

        os.write_v3f32(self.visual_size);
        os.write_u16(self.textures.len() as u16);
        for texture in &self.textures {
            os.write_string16(texture);
        }
        os.write_v2s16(self.spritediv);
        os.write_v2s16(self.initial_sprite_basepos);
        os.write_u8(self.is_visible as u8);
        os.write_u8(self.makes_footstep_sound as u8);
        os.write_f32(self.automatic_rotate);
        os.write_string16(&self.mesh);
        os.write_u16(self.colors.len() as u16);
        for color in &self.colors {
            os.write_argb8(*color);
        }
        os.write_u8(self.collide_with_objects as u8);
        os.write_f32(self.stepheight);
        os.write_u8(self.automatic_face_movement_dir as u8);
        os.write_f32(self.automatic_face_movement_dir_offset);
        os.write_u8(self.backface_culling as u8);
        os.write_string16(&self.nametag);
        os.write_argb8(self.nametag_color);
        os.write_f32(self.automatic_face_movement_max_rotation_per_sec);
        os.write_string16(&self.infotext);
        os.write_string16(&self.wield_item);
        os.write_s8(self.glow);
        os.write_u16(self.breath_max);
        os.write_f32(self.eye_height);
        os.write_f32(self.zoom_fov);
        os.write_u8(self.use_texture_alpha as u8);
        os.write_string16(&self.damage_texture_modifier);
        os.write_u8(self.shaded as u8);
        os.write_u8(self.show_on_minimap as u8);

        // use special value to tell apart nil, fully transparent and other colors
        const NULL_BGCOLOR: SColor = SColor::from_u32(0x01010101); // {0, 1, 1, 1}
        if self.nametag_bgcolor.is_none() {
            os.write_argb8(NULL_BGCOLOR);
        } else if self.nametag_bgcolor.unwrap().get_alpha() == 0 {
            os.write_argb8(SColor::argb(0, 0, 0, 0));
        } else {
            os.write_argb8(self.nametag_bgcolor.unwrap());
        }

        os.write_u8(self.rotate_selectionbox as u8);
        os.write_u16(self.node.get_content());
        os.write_u8(self.node.get_param1());
        os.write_u8(self.node.get_param2());

        if let Some(fs) = self.nametag_fontsize {
            os.write_u32(fs);
        } else {
            os.write_u32(u32::MAX); // null placeholder
        }

        os.write_u8(self.nametag_scale_z as u8);
        os.write_u8(self.step_up_mode as u8);

        // Add stuff only at the bottom.
        // Never remove anything, because we don't want new versions of this!
    }

    /// `deSerialize`
    pub fn de_serialize(&mut self, is: &mut Reader<'_>) -> Result<(), SerializationError> {
        const NULL_BGCOLOR: SColor = SColor::from_u32(0x01010101); // {0, 1, 1, 1}

        let version = is.read_u8()?;
        if version != 4 {
            return Err(SerializationError::Serialization(
                "unsupported ObjectProperties version".to_string(),
            ));
        }

        self.hp_max = is.read_u16()?;
        self.physical = is.read_u8()? != 0;
        is.read_u32()?; // removed property (weight)
        self.collisionbox.min_edge = is.read_v3f32()?;
        self.collisionbox.max_edge = is.read_v3f32()?;
        self.selectionbox.min_edge = is.read_v3f32()?;
        self.selectionbox.max_edge = is.read_v3f32()?;
        self.pointable = crate::pointabilities::Pointabilities::de_serialize_pointability_type(is)?;

        let visual_string = is.read_string16()?;
        self.visual = match string_to_object_visual(&visual_string) {
            Some(v) => v,
            None => {
                eprintln!(
                    "ObjectProperties::deSerialize(): visual \"{}\" not supported",
                    visual_string
                );
                ObjectVisual::Unknown
            }
        };

        self.visual_size = is.read_v3f32()?;
        self.textures.clear();
        let texture_count = is.read_u16()?;
        for _ in 0..texture_count {
            self.textures.push(is.read_string16()?);
        }
        self.spritediv = is.read_v2s16()?;
        self.initial_sprite_basepos = is.read_v2s16()?;
        self.is_visible = is.read_u8()? != 0;
        self.makes_footstep_sound = is.read_u8()? != 0;
        self.automatic_rotate = is.read_f32()?;
        self.mesh = is.read_string16()?;
        self.colors.clear();
        let color_count = is.read_u16()?;
        for _ in 0..color_count {
            self.colors.push(is.read_argb8()?);
        }
        self.collide_with_objects = is.read_u8()? != 0;
        self.stepheight = is.read_f32()?;
        self.automatic_face_movement_dir = is.read_u8()? != 0;
        self.automatic_face_movement_dir_offset = is.read_f32()?;
        self.backface_culling = is.read_u8()? != 0;
        self.nametag = is.read_string16()?;
        self.nametag_color = is.read_argb8()?;
        self.automatic_face_movement_max_rotation_per_sec = is.read_f32()?;
        self.infotext = is.read_string16()?;
        self.wield_item = is.read_string16()?;
        self.glow = is.read_s8()?;
        self.breath_max = is.read_u16()?;
        self.eye_height = is.read_f32()?;
        self.zoom_fov = is.read_f32()?;
        self.use_texture_alpha = is.read_u8()? != 0;

        if !is.can_read() {
            return Ok(());
        }
        // >= 5.3.0-dev

        self.damage_texture_modifier = is.read_string16()?;
        self.shaded = is.read_u8()? != 0;

        if !is.can_read() {
            return Ok(());
        }
        // >= 5.4.0-dev

        self.show_on_minimap = is.read_u8()? != 0;
        let bgcolor = is.read_argb8()?;
        self.nametag_bgcolor = if bgcolor != NULL_BGCOLOR {
            Some(bgcolor)
        } else {
            None
        };

        if !is.can_read() {
            return Ok(());
        }
        // >= 5.7.0-dev

        self.rotate_selectionbox = is.read_u8()? != 0;

        if !is.can_read() {
            return Ok(());
        }
        // >= 5.12.0-dev

        let param0 = is.read_u16()?;
        let param1 = is.read_u8()?;
        let param2 = is.read_u8()?;
        self.node = MapNode::new(param0, param1, param2);

        if !is.can_read() {
            return Ok(());
        }
        // >= 5.14.0-dev

        let fontsize = is.read_u32()?;
        self.nametag_fontsize = if fontsize != u32::MAX {
            Some(fontsize)
        } else {
            None
        };
        self.nametag_scale_z = is.read_u8()? != 0;

        if !is.can_read() {
            return Ok(());
        }
        // >= 5.16.0-dev

        self.step_up_mode = match is.read_u8()? {
            1 => StepUpMode::Floaty,
            2 => StepUpMode::Rigid,
            _ => StepUpMode::Legacy,
        };

        // Add new code here
        Ok(())
    }
}
