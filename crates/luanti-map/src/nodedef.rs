//! Node definitions (upstream: src/nodedef.{h,cpp}).
//!
//! Client-only parts (TextureSettings::readSettings reading g_settings,
//! NodeVisuals, applyTextureOverrides' TextureOverride source) are reduced to
//! the data-carrying surface; everything wire-visible is ported bit-exactly.

use crate::irr_math::{Aabb3f, SColor, V3f, V3s16, DUMMY_BOX};
use crate::itemgroup::{itemgroup_get, ItemGroupList};
use crate::mapnode::{
    ContentLightingFlags, ContentT, MapNode, CONTENT_AIR, CONTENT_IGNORE, CONTENT_MAX,
    CONTENT_UNKNOWN, LEVELED_MAX, LIQUID_LEVEL_MAX,
};
use crate::light::LIGHT_MAX;
use crate::nameidmapping::NameIdMapping;
use crate::pointabilities::{Pointabilities, PointabilityType};
use crate::serialization::{Reader, SerializationError, Writer};
use crate::sound_spec::SoundSpec;
use crate::tileanimation::TileAnimationParams;
use std::collections::{BTreeMap, HashMap};

// NodeBox

pub const BS: f32 = 10.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum NodeBoxType {
    /// Regular block; allows buildable_to
    Regular = 0,
    /// Static separately defined box(es)
    Fixed = 1,
    /// Box for wall mounted nodes; (top, bottom, side)
    WallMounted = 2,
    /// Same as fixed, but with dynamic height from param2. for snow, ...
    Leveled = 3,
    /// optionally draws nodeboxes if a neighbor node attaches
    Connected = 4,
}

pub use NodeBoxType::{
    Connected as NODEBOX_CONNECTED, Fixed as NODEBOX_FIXED, Leveled as NODEBOX_LEVELED,
    Regular as NODEBOX_REGULAR, WallMounted as NODEBOX_WALLMOUNTED,
};

#[derive(Debug, Clone, Default, PartialEq)]
pub struct NodeBoxConnected {
    pub connect_top: Vec<Aabb3f>,
    pub connect_bottom: Vec<Aabb3f>,
    pub connect_front: Vec<Aabb3f>,
    pub connect_left: Vec<Aabb3f>,
    pub connect_back: Vec<Aabb3f>,
    pub connect_right: Vec<Aabb3f>,
    pub disconnected_top: Vec<Aabb3f>,
    pub disconnected_bottom: Vec<Aabb3f>,
    pub disconnected_front: Vec<Aabb3f>,
    pub disconnected_left: Vec<Aabb3f>,
    pub disconnected_back: Vec<Aabb3f>,
    pub disconnected_right: Vec<Aabb3f>,
    pub disconnected: Vec<Aabb3f>,
    pub disconnected_sides: Vec<Aabb3f>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct NodeBox {
    pub type_: NodeBoxType,
    // NODEBOX_REGULAR (no parameters)
    // NODEBOX_FIXED
    pub fixed: Vec<Aabb3f>,
    // NODEBOX_WALLMOUNTED
    pub wall_top: Aabb3f,
    pub wall_bottom: Aabb3f,
    pub wall_side: Aabb3f, // being at the -X side
    // NODEBOX_CONNECTED
    pub connected: Option<Box<NodeBoxConnected>>,
}

impl Default for NodeBox {
    fn default() -> Self {
        Self::new()
    }
}

impl NodeBox {
    pub fn new() -> Self {
        let mut b = NodeBox {
            type_: NodeBoxType::Regular,
            fixed: Vec::new(),
            wall_top: DUMMY_BOX,
            wall_bottom: DUMMY_BOX,
            wall_side: DUMMY_BOX,
            connected: None,
        };
        b.reset();
        b
    }

    pub fn reset(&mut self) {
        self.type_ = NodeBoxType::Regular;
        // default is empty
        self.fixed.clear();
        // default is sign/ladder-like
        self.wall_top = Aabb3f::from_coords(
            -BS / 2.0,
            BS / 2.0 - BS / 16.0,
            -BS / 2.0,
            BS / 2.0,
            BS / 2.0,
            BS / 2.0,
        );
        self.wall_bottom = Aabb3f::from_coords(
            -BS / 2.0,
            -BS / 2.0,
            -BS / 2.0,
            BS / 2.0,
            -BS / 2.0 + BS / 16.0,
            BS / 2.0,
        );
        self.wall_side = Aabb3f::from_coords(
            -BS / 2.0,
            -BS / 2.0,
            -BS / 2.0,
            -BS / 2.0 + BS / 16.0,
            BS / 2.0,
            BS / 2.0,
        );
        // no default for other parts
        self.connected = None;
    }

    pub fn get_connected(&mut self) -> &mut NodeBoxConnected {
        self.connected.get_or_insert_with(Default::default)
    }

    pub fn connected(&self) -> Option<&NodeBoxConnected> {
        self.connected.as_deref()
    }

    pub fn serialize(&self, os: &mut Writer, _protocol_version: u16) {
        os.write_u8(6); // version. Protocol >= 36

        match self.type_ {
            NodeBoxType::Leveled | NodeBoxType::Fixed => {
                os.write_u8(self.type_ as u8);
                os.write_u16(self.fixed.len() as u16);
                for nodebox in &self.fixed {
                    os.write_v3f32(nodebox.min_edge);
                    os.write_v3f32(nodebox.max_edge);
                }
            }
            NodeBoxType::WallMounted => {
                os.write_u8(self.type_ as u8);
                os.write_v3f32(self.wall_top.min_edge);
                os.write_v3f32(self.wall_top.max_edge);
                os.write_v3f32(self.wall_bottom.min_edge);
                os.write_v3f32(self.wall_bottom.max_edge);
                os.write_v3f32(self.wall_side.min_edge);
                os.write_v3f32(self.wall_side.max_edge);
            }
            NodeBoxType::Connected => {
                os.write_u8(self.type_ as u8);

                macro_rules! writebox {
                    ($box:expr) => {{
                        os.write_u16($box.len() as u16);
                        for i in &$box {
                            os.write_v3f32(i.min_edge);
                            os.write_v3f32(i.max_edge);
                        }
                    }};
                }

                let c = self.connected.clone().unwrap_or_default();

                writebox!(self.fixed);
                writebox!(c.connect_top);
                writebox!(c.connect_bottom);
                writebox!(c.connect_front);
                writebox!(c.connect_left);
                writebox!(c.connect_back);
                writebox!(c.connect_right);
                writebox!(c.disconnected_top);
                writebox!(c.disconnected_bottom);
                writebox!(c.disconnected_front);
                writebox!(c.disconnected_left);
                writebox!(c.disconnected_back);
                writebox!(c.disconnected_right);
                writebox!(c.disconnected);
                writebox!(c.disconnected_sides);
            }
            NodeBoxType::Regular => {
                os.write_u8(self.type_ as u8);
            }
        }
    }

    pub fn de_serialize(&mut self, is: &mut Reader<'_>) -> Result<(), SerializationError> {
        if is.read_u8()? < 6 {
            return Err(SerializationError::Serialization(
                "unsupported NodeBox version".into(),
            ));
        }

        self.reset();

        let type_raw = is.read_u8()?;
        self.type_ = match NodeBoxType::try_from(type_raw) {
            Ok(t) => t,
            Err(_) => {
                self.type_ = NodeBoxType::Regular;
                return Ok(());
            }
        };
        match self.type_ {
            NodeBoxType::Regular => {}
            NodeBoxType::Fixed | NodeBoxType::Leveled => {
                let mut fixed_count = is.read_u16()?;
                while fixed_count > 0 {
                    fixed_count -= 1;
                    let min = is.read_v3f32()?;
                    let max = is.read_v3f32()?;
                    self.fixed.push(Aabb3f::new(min, max));
                }
            }
            NodeBoxType::WallMounted => {
                self.wall_top.min_edge = is.read_v3f32()?;
                self.wall_top.max_edge = is.read_v3f32()?;
                self.wall_bottom.min_edge = is.read_v3f32()?;
                self.wall_bottom.max_edge = is.read_v3f32()?;
                self.wall_side.min_edge = is.read_v3f32()?;
                self.wall_side.max_edge = is.read_v3f32()?;
            }
            NodeBoxType::Connected => {
                macro_rules! readboxes {
                    ($box:expr) => {{
                        let count = is.read_u16()?;
                        let mut box_ = std::mem::take(&mut $box);
                        box_.reserve(count as usize);
                        for _ in 0..count {
                            let min = is.read_v3f32()?;
                            let max = is.read_v3f32()?;
                            box_.push(Aabb3f::new(min, max));
                        }
                        $box = box_;
                    }};
                }

                let mut c = NodeBoxConnected::default();

                readboxes!(self.fixed);
                readboxes!(c.connect_top);
                readboxes!(c.connect_bottom);
                readboxes!(c.connect_front);
                readboxes!(c.connect_left);
                readboxes!(c.connect_back);
                readboxes!(c.connect_right);
                readboxes!(c.disconnected_top);
                readboxes!(c.disconnected_bottom);
                readboxes!(c.disconnected_front);
                readboxes!(c.disconnected_left);
                readboxes!(c.disconnected_back);
                readboxes!(c.disconnected_right);
                readboxes!(c.disconnected);
                readboxes!(c.disconnected_sides);
                self.connected = Some(Box::new(c));
            }
        }
        Ok(())
    }
}

impl TryFrom<u8> for NodeBoxType {
    type Error = ();
    fn try_from(v: u8) -> Result<Self, Self::Error> {
        match v {
            0 => Ok(NodeBoxType::Regular),
            1 => Ok(NodeBoxType::Fixed),
            2 => Ok(NodeBoxType::WallMounted),
            3 => Ok(NodeBoxType::Leveled),
            4 => Ok(NodeBoxType::Connected),
            _ => Err(()),
        }
    }
}

// TileDef

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum AlignStyle {
    Node = 0,
    World = 1,
    UserDefined = 2,
}

pub use AlignStyle::{Node as ALIGN_STYLE_NODE, UserDefined as ALIGN_STYLE_USER_DEFINED, World as ALIGN_STYLE_WORLD};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum AlphaMode {
    Blend = 0,
    Clip = 1,
    Opaque = 2,
    /// only sent by old servers, equals OPAQUE
    LegacyCompat = 3,
}

pub use AlphaMode::{Blend as ALPHAMODE_BLEND, Clip as ALPHAMODE_CLIP, LegacyCompat as ALPHAMODE_LEGACY_COMPAT, Opaque as ALPHAMODE_OPAQUE};

/// Stand-alone definition of a TileSpec (basically a server-side TileSpec)
#[derive(Debug, Clone, PartialEq)]
pub struct TileDef {
    pub name: String,
    /// Takes effect only in special cases
    pub backface_culling: bool,
    pub tileable_horizontal: bool,
    pub tileable_vertical: bool,
    /// If true, the tile has its own color.
    pub has_color: bool,
    /// The color of the tile.
    pub color: SColor,
    pub align_style: AlignStyle,
    pub scale: u8,
    pub animation: TileAnimationParams,
}

impl Default for TileDef {
    fn default() -> Self {
        TileDef {
            name: String::new(),
            backface_culling: true,
            tileable_horizontal: true,
            tileable_vertical: true,
            has_color: false,
            color: SColor::from_u32(0xFFFFFFFF),
            align_style: AlignStyle::Node,
            scale: 0,
            animation: TileAnimationParams::default(),
        }
    }
}

const TILE_FLAG_BACKFACE_CULLING: u16 = 1 << 0;
const TILE_FLAG_TILEABLE_HORIZONTAL: u16 = 1 << 1;
const TILE_FLAG_TILEABLE_VERTICAL: u16 = 1 << 2;
const TILE_FLAG_HAS_COLOR: u16 = 1 << 3;
const TILE_FLAG_HAS_SCALE: u16 = 1 << 4;
const TILE_FLAG_HAS_ALIGN_STYLE: u16 = 1 << 5;

impl TileDef {
    pub fn serialize(&self, os: &mut Writer, protocol_version: u16) {
        // protocol_version >= 36
        let version: u8 = 6;
        os.write_u8(version);

        if protocol_version > 39 {
            os.write_string16(&self.name);
        } else {
            // Before f018737, TextureSource::getTextureAverageColor did not
            // handle missing textures. "[png" can be used as base texture,
            // but is not known on older clients. Hence use "blank.png" to
            // avoid this problem.
            let mut pass_through = true;

            if !self.name.is_empty() && self.name.starts_with('[') {
                pass_through = self.name.starts_with("[combine:")
                    || self.name.starts_with("[inventorycube{")
                    || self.name.starts_with("[lowpart:");
            }

            if pass_through {
                os.write_string16(&self.name);
            } else {
                os.write_string16(&format!("blank.png^{}", self.name));
            }
        }
        self.animation.serialize(os, version as u16);
        let has_scale = self.scale > 0;
        let mut flags: u16 = 0;
        if self.backface_culling {
            flags |= TILE_FLAG_BACKFACE_CULLING;
        }
        if self.tileable_horizontal {
            flags |= TILE_FLAG_TILEABLE_HORIZONTAL;
        }
        if self.tileable_vertical {
            flags |= TILE_FLAG_TILEABLE_VERTICAL;
        }
        if self.has_color {
            flags |= TILE_FLAG_HAS_COLOR;
        }
        if has_scale {
            flags |= TILE_FLAG_HAS_SCALE;
        }
        if self.align_style != AlignStyle::Node {
            flags |= TILE_FLAG_HAS_ALIGN_STYLE;
        }
        os.write_u16(flags);
        if self.has_color {
            os.write_u8(self.color.get_red() as u8);
            os.write_u8(self.color.get_green() as u8);
            os.write_u8(self.color.get_blue() as u8);
        }
        if has_scale {
            os.write_u8(self.scale);
        }
        if self.align_style != AlignStyle::Node {
            os.write_u8(self.align_style as u8);
        }
    }

    pub fn de_serialize(
        &mut self,
        is: &mut Reader<'_>,
        _drawtype: NodeDrawType,
        _protocol_version: u16,
    ) -> Result<(), SerializationError> {
        if is.read_u8()? < 6 {
            return Err(SerializationError::Serialization(
                "unsupported TileDef version".into(),
            ));
        }

        self.name = is.read_string16()?;
        self.animation.de_serialize(is, 0)?;
        let flags = is.read_u16()?;
        self.backface_culling = flags & TILE_FLAG_BACKFACE_CULLING != 0;
        self.tileable_horizontal = flags & TILE_FLAG_TILEABLE_HORIZONTAL != 0;
        self.tileable_vertical = flags & TILE_FLAG_TILEABLE_VERTICAL != 0;
        self.has_color = flags & TILE_FLAG_HAS_COLOR != 0;
        let has_scale = flags & TILE_FLAG_HAS_SCALE != 0;
        let has_align_style = flags & TILE_FLAG_HAS_ALIGN_STYLE != 0;
        if self.has_color {
            self.color.set_red((is.read_u8()?) as u32);
            self.color.set_green((is.read_u8()?) as u32);
            self.color.set_blue((is.read_u8()?) as u32);
        }
        self.scale = if has_scale { is.read_u8()? } else { 0 };
        if has_align_style {
            self.align_style = match is.read_u8()? {
                0 => AlignStyle::Node,
                1 => AlignStyle::World,
                2 => AlignStyle::UserDefined,
                _ => AlignStyle::Node,
            };
        } else {
            self.align_style = AlignStyle::Node;
        }
        Ok(())
    }
}

// Enums

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum ContentParamType {
    None = 0,
    Light = 1,
}

pub use ContentParamType::{Light as CPT_LIGHT, None as CPT_NONE};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum ContentParamType2 {
    None = 0,
    /// Need 8-bit param2
    Full = 1,
    /// Flowing liquid properties
    FlowingLiquid = 2,
    /// Direction for chests and furnaces and such (with axis rotation)
    Facedir = 3,
    /// Direction for signs, torches and such
    WallMounted = 4,
    /// Block level like FLOWINGLIQUID
    Leveled = 5,
    /// 2D rotation
    Degrotate = 6,
    /// Mesh options for plants
    MeshOptions = 7,
    /// Index for palette
    Color = 8,
    /// 3 bits of palette index, then facedir
    ColoredFacedir = 9,
    /// 5 bits of palette index, then wallmounted
    ColoredWallmounted = 10,
    /// Glasslike framed drawtype internal liquid level, param2 values 0 to 63
    GlasslikeLiquidLevel = 11,
    /// 3 bits of palette index, then degrotate
    ColoredDegrotate = 12,
    /// Simplified direction for chests and furnaces and such (4 directions)
    Fourdir = 13,
    /// 6 bits of palette index, then 4dir
    ColoredFourdir = 14,
}

pub use ContentParamType2::{
    Color as CPT2_COLOR, ColoredDegrotate as CPT2_COLORED_DEGROTATE,
    ColoredFacedir as CPT2_COLORED_FACEDIR, ColoredFourdir as CPT2_COLORED_4DIR,
    ColoredWallmounted as CPT2_COLORED_WALLMOUNTED, Degrotate as CPT2_DEGROTATE,
    Facedir as CPT2_FACEDIR, FlowingLiquid as CPT2_FLOWINGLIQUID, Fourdir as CPT2_4DIR,
    Full as CPT2_FULL, GlasslikeLiquidLevel as CPT2_GLASSLIKE_LIQUID_LEVEL,
    Leveled as CPT2_LEVELED, MeshOptions as CPT2_MESHOPTIONS, None as CPT2_NONE,
    WallMounted as CPT2_WALLMOUNTED,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum LiquidType {
    None = 0,
    Flowing = 1,
    Source = 2,
}

pub use LiquidType::{Flowing as LIQUID_FLOWING, None as LIQUID_NONE, Source as LIQUID_SOURCE};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum NodeDrawType {
    /// A basic solid block
    Normal = 0,
    /// Nothing is drawn
    Airlike = 1,
    /// Do not draw face towards same kind of flowing/source liquid
    Liquid = 2,
    /// A very special kind of thing
    FlowingLiquid = 3,
    /// Glass-like, don't draw faces towards other glass
    Glasslike = 4,
    /// Leaves-like, draw all faces no matter what
    AllFaces = 5,
    /// Enabled -> ndt_allfaces, disabled -> ndt_normal
    AllFacesOptional = 6,
    /// Single plane perpendicular to a surface
    Torchlike = 7,
    /// Single plane parallel to a surface
    Signlike = 8,
    /// 2 vertical planes in a 'X' shape diagonal to XZ axes.
    Plantlike = 9,
    /// Fenceposts that connect to neighboring fenceposts with horizontal bars
    Fencelike = 10,
    /// Selects appropriate junction texture to connect like rails to
    /// neighboring raillikes.
    Raillike = 11,
    /// Custom Lua-definable structure of multiple cuboids
    Nodebox = 12,
    /// Glass-like, draw connected frames and all visible faces.
    GlasslikeFramed = 13,
    /// Draw faces slightly rotated and only on neighboring nodes
    Firelike = 14,
    /// Enabled -> ndt_glasslike_framed, disabled -> ndt_glasslike
    GlasslikeFramedOptional = 15,
    /// Uses static meshes
    Mesh = 16,
    /// Combined plantlike-on-solid
    PlantlikeRooted = 17,
}

pub use NodeDrawType::{
    Airlike as NDT_AIRLIKE, AllFaces as NDT_ALLFACES,
    AllFacesOptional as NDT_ALLFACES_OPTIONAL, Firelike as NDT_FIRELIKE,
    Fencelike as NDT_FENCELIKE, FlowingLiquid as NDT_FLOWINGLIQUID,
    Glasslike as NDT_GLASSLIKE, GlasslikeFramed as NDT_GLASSLIKE_FRAMED,
    GlasslikeFramedOptional as NDT_GLASSLIKE_FRAMED_OPTIONAL, Liquid as NDT_LIQUID,
    Mesh as NDT_MESH, Nodebox as NDT_NODEBOX, Normal as NDT_NORMAL,
    Plantlike as NDT_PLANTLIKE, PlantlikeRooted as NDT_PLANTLIKE_ROOTED,
    Raillike as NDT_RAILLIKE, Signlike as NDT_SIGNLIKE, Torchlike as NDT_TORCHLIKE,
};

/// Defines the number of special tiles per nodedef
pub const CF_SPECIAL_COUNT: usize = 6;

/// PROTOCOL_VERSION >= 37. This is legacy and should not be increased
/// anymore, write checks that depend directly on the protocol version
/// instead.
pub const CONTENTFEATURES_VERSION: u8 = 13;

/// ContentFeatures (upstream struct)
#[derive(Debug, Clone)]
pub struct ContentFeatures {
    // Server-side cached callback existence for fast skipping
    pub has_on_construct: bool,
    pub has_on_destruct: bool,
    pub has_after_destruct: bool,

    // "float" group
    pub floats: bool,

    // --- GENERAL PROPERTIES ---
    /// "" = undefined node
    pub name: String,
    /// Same as in itemdef
    pub groups: ItemGroupList,
    /// Type of MapNode::param1
    pub param_type: ContentParamType,
    /// Type of MapNode::param2
    pub param_type_2: ContentParamType2,

    // --- VISUAL PROPERTIES ---
    pub drawtype: NodeDrawType,
    pub mesh: String,
    /// Misc. scale parameter
    pub visual_scale: f32,
    pub tiledef: [TileDef; 6],
    /// These will be drawn over the base tiles.
    pub tiledef_overlay: [TileDef; 6],
    /// eg. flowing liquid
    pub tiledef_special: [TileDef; CF_SPECIAL_COUNT],
    pub alpha: AlphaMode,
    /// The color of the node.
    pub color: SColor,
    pub palette_name: String,
    /// Used for waving leaves/plants
    pub waving: u8,
    /// for NDT_CONNECTED pairing
    pub connect_sides: u8,
    pub connects_to: Vec<String>,
    pub connects_to_ids: Vec<ContentT>,
    /// Post effect color, drawn when the camera is inside the node.
    pub post_effect_color: SColor,
    pub post_effect_color_shaded: bool,
    /// Flowing liquid or leveled nodebox, value = default level
    pub leveled: u8,
    /// Maximum value for leveled nodes
    pub leveled_max: u8,

    // --- LIGHTING-RELATED ---
    pub light_propagates: bool,
    pub sunlight_propagates: bool,
    /// Amount of light the node emits
    pub light_source: u8,

    // --- MAP GENERATION ---
    /// True for all ground-like things like stone and mud, false for eg. trees
    pub is_ground_content: bool,

    // --- INTERACTION PROPERTIES ---
    /// This is used for collision detection. Also for general solidness queries.
    pub walkable: bool,
    /// Player can point to these, point through or it is blocking
    pub pointable: PointabilityType,
    /// Player can dig these
    pub diggable: bool,
    /// Player can climb these
    pub climbable: bool,
    /// Player can build on these
    pub buildable_to: bool,
    /// Player cannot build to these (placement prediction disabled)
    pub rightclickable: bool,
    pub damage_per_second: u32,
    /// client dig prediction
    pub node_dig_prediction: String,
    /// how slow players move through
    pub move_resistance: u8,

    // --- LIQUID PROPERTIES ---
    /// Whether the node is non-liquid, source liquid or flowing liquid
    pub liquid_type: LiquidType,
    /// If true, movement (e.g. of players) inside this node is liquid-like.
    pub liquid_move_physics: bool,
    /// If the content is liquid, this is the flowing version of the liquid.
    pub liquid_alternative_flowing: String,
    pub liquid_alternative_flowing_id: ContentT,
    /// If the content is liquid, this is the source version of the liquid.
    pub liquid_alternative_source: String,
    pub liquid_alternative_source_id: ContentT,
    /// Viscosity for fluid flow, ranging from 1 to 7
    pub liquid_viscosity: u8,
    /// Is liquid renewable (new liquid source will be created between 2 existing)
    pub liquid_renewable: bool,
    /// Number of flowing liquids surrounding source
    pub liquid_range: u8,
    pub drowning: u8,
    /// Liquids flow into and replace node
    pub floodable: bool,

    // --- NODEBOXES ---
    pub node_box: NodeBox,
    pub selection_box: NodeBox,
    pub collision_box: NodeBox,

    // --- SOUND PROPERTIES ---
    pub sound_footstep: SoundSpec,
    pub sound_dig: SoundSpec,
    pub sound_dug: SoundSpec,

    // --- LEGACY ---
    /// Compatibility with old maps
    /// Set to true if paramtype used to be 'facedir_simple'
    pub legacy_facedir_simple: bool,
    /// Set to true if wall_mounted used to be set to true
    pub legacy_wallmounted: bool,
}

impl Default for ContentFeatures {
    fn default() -> Self {
        let mut f = ContentFeatures {
            has_on_construct: false,
            has_on_destruct: false,
            has_after_destruct: false,
            floats: false,
            name: String::new(),
            groups: ItemGroupList::new(),
            param_type: ContentParamType::None,
            param_type_2: ContentParamType2::None,
            drawtype: NodeDrawType::Normal,
            mesh: String::new(),
            visual_scale: 0.0,
            tiledef: Default::default(),
            tiledef_overlay: Default::default(),
            tiledef_special: Default::default(),
            alpha: AlphaMode::Opaque,
            color: SColor::from_u32(0),
            palette_name: String::new(),
            waving: 0,
            connect_sides: 0,
            connects_to: Vec::new(),
            connects_to_ids: Vec::new(),
            post_effect_color: SColor::from_u32(0),
            post_effect_color_shaded: false,
            leveled: 0,
            leveled_max: 0,
            light_propagates: false,
            sunlight_propagates: false,
            light_source: 0,
            is_ground_content: false,
            walkable: false,
            pointable: PointabilityType::Pointable,
            diggable: false,
            climbable: false,
            buildable_to: false,
            rightclickable: false,
            damage_per_second: 0,
            node_dig_prediction: String::new(),
            move_resistance: 0,
            liquid_type: LiquidType::None,
            liquid_move_physics: false,
            liquid_alternative_flowing: String::new(),
            liquid_alternative_flowing_id: CONTENT_IGNORE,
            liquid_alternative_source: String::new(),
            liquid_alternative_source_id: CONTENT_IGNORE,
            liquid_viscosity: 0,
            liquid_renewable: false,
            liquid_range: 0,
            drowning: 0,
            floodable: false,
            node_box: NodeBox::new(),
            selection_box: NodeBox::new(),
            collision_box: NodeBox::new(),
            sound_footstep: SoundSpec::default(),
            sound_dig: SoundSpec::default(),
            sound_dug: SoundSpec::default(),
            legacy_facedir_simple: false,
            legacy_wallmounted: false,
        };
        f.reset();
        f
    }
}

impl ContentFeatures {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn reset(&mut self) {
        /*
            Cached stuff
        */
        self.has_on_construct = false;
        self.has_on_destruct = false;
        self.has_after_destruct = false;
        self.floats = false;

        /*
            Actual data

            NOTE: Most of this is always overridden by the default values given
                  in builtin.lua
        */
        self.name.clear();
        self.groups.clear();
        // Unknown nodes can be dug
        self.groups.insert("dig_immediate".to_string(), 2);
        self.drawtype = NodeDrawType::Normal;
        self.mesh.clear();
        self.visual_scale = 1.0;
        for i in &mut self.tiledef {
            *i = TileDef::default();
        }
        for j in &mut self.tiledef_special {
            *j = TileDef::default();
        }
        self.alpha = AlphaMode::Opaque;
        self.post_effect_color = SColor::argb(0, 0, 0, 0);
        self.param_type = ContentParamType::None;
        self.param_type_2 = ContentParamType2::None;
        self.is_ground_content = false;
        self.light_propagates = false;
        self.sunlight_propagates = false;
        self.walkable = true;
        self.pointable = PointabilityType::Pointable;
        self.diggable = true;
        self.climbable = false;
        self.buildable_to = false;
        self.floodable = false;
        self.rightclickable = true;
        self.leveled = 0;
        self.leveled_max = LEVELED_MAX;
        self.liquid_type = LiquidType::None;
        self.liquid_alternative_flowing.clear();
        self.liquid_alternative_flowing_id = CONTENT_IGNORE;
        self.liquid_alternative_source.clear();
        self.liquid_alternative_source_id = CONTENT_IGNORE;
        self.liquid_viscosity = 0;
        self.liquid_renewable = true;
        self.liquid_range = LIQUID_LEVEL_MAX + 1;
        self.drowning = 0;
        self.light_source = 0;
        self.damage_per_second = 0;
        self.node_box.reset();
        self.selection_box.reset();
        self.collision_box.reset();
        self.waving = 0;
        self.legacy_facedir_simple = false;
        self.legacy_wallmounted = false;
        self.sound_footstep = SoundSpec::default();
        self.sound_dig = SoundSpec::new("__group");
        self.sound_dug = SoundSpec::default();
        self.connects_to.clear();
        self.connects_to_ids.clear();
        self.connect_sides = 0;
        self.color = SColor::from_u32(0xFFFFFFFF);
        self.palette_name.clear();
        self.node_dig_prediction = "air".to_string();
        self.move_resistance = 0;
        self.liquid_move_physics = false;
        self.post_effect_color_shaded = false;
    }

    pub fn set_default_alpha_mode(&mut self) {
        self.alpha = match self.drawtype {
            NodeDrawType::Normal
            | NodeDrawType::Liquid
            | NodeDrawType::FlowingLiquid
            | NodeDrawType::Nodebox
            | NodeDrawType::Mesh => AlphaMode::Opaque,
            _ => AlphaMode::Clip,
        };
    }

    pub fn is_liquid(&self) -> bool {
        self.liquid_type != LiquidType::None
    }

    pub fn is_liquid_render(&self) -> bool {
        self.drawtype == NodeDrawType::Liquid || self.drawtype == NodeDrawType::FlowingLiquid
    }

    pub fn same_liquid_render(&self, f: &ContentFeatures) -> bool {
        if !self.is_liquid_render() || !f.is_liquid_render() {
            return false;
        }
        self.liquid_alternative_flowing_id == f.liquid_alternative_flowing_id
            && self.liquid_alternative_source_id == f.liquid_alternative_source_id
    }

    pub fn get_lighting_flags(&self) -> ContentLightingFlags {
        ContentLightingFlags {
            has_light: self.param_type == ContentParamType::Light,
            light_propagates: self.light_propagates,
            sunlight_propagates: self.sunlight_propagates,
            light_source: self.light_source,
        }
    }

    pub fn get_group(&self, group: &str) -> i32 {
        itemgroup_get(&self.groups, group)
    }

    fn set_alpha_from_legacy(&mut self, legacy_alpha: u8) {
        self.alpha = match self.drawtype {
            NodeDrawType::Normal => {
                if legacy_alpha == 255 {
                    AlphaMode::Opaque
                } else {
                    AlphaMode::Clip
                }
            }
            NodeDrawType::Liquid | NodeDrawType::FlowingLiquid => {
                if legacy_alpha == 255 {
                    AlphaMode::Opaque
                } else {
                    AlphaMode::Blend
                }
            }
            _ => {
                if legacy_alpha == 255 {
                    AlphaMode::Clip
                } else {
                    AlphaMode::Blend
                }
            }
        };
    }

    fn get_alpha_for_legacy(&self) -> u8 {
        // This is so simple only because 255 and 0 mean wildly different
        // things depending on drawtype...
        if self.alpha == AlphaMode::Opaque {
            255
        } else {
            0
        }
    }

    pub fn serialize(&self, os: &mut Writer, protocol_version: u16) {
        os.write_u8(CONTENTFEATURES_VERSION);

        // general
        os.write_string16(&self.name);
        os.write_u16(self.groups.len() as u16);
        for (group_name, group_value) in &self.groups {
            os.write_string16(group_name);
            if protocol_version < 41 && group_name == "bouncy" {
                // Old clients may choke on negative bouncy value
                os.write_s16(group_value.abs() as i16);
            } else {
                os.write_s16(*group_value as i16);
            }
        }
        os.write_u8(self.param_type as u8);
        os.write_u8(self.param_type_2 as u8);

        // visual
        os.write_u8(self.drawtype as u8);
        os.write_string16(&self.mesh);
        os.write_f32(self.visual_scale);
        os.write_u8(6);
        for td in &self.tiledef {
            td.serialize(os, protocol_version);
        }
        for td in &self.tiledef_overlay {
            td.serialize(os, protocol_version);
        }
        os.write_u8(CF_SPECIAL_COUNT as u8);
        for td in &self.tiledef_special {
            td.serialize(os, protocol_version);
        }
        os.write_u8(self.get_alpha_for_legacy());
        os.write_u8(self.color.get_red() as u8);
        os.write_u8(self.color.get_green() as u8);
        os.write_u8(self.color.get_blue() as u8);
        os.write_string16(&self.palette_name);
        os.write_u8(self.waving);
        os.write_u8(self.connect_sides);
        os.write_u16(self.connects_to_ids.len() as u16);
        for connects_to_id in &self.connects_to_ids {
            os.write_u16(*connects_to_id);
        }
        os.write_argb8(self.post_effect_color);
        os.write_u8(self.leveled);

        // lighting
        os.write_u8(self.light_propagates as u8);
        os.write_u8(self.sunlight_propagates as u8);
        os.write_u8(self.light_source);

        // map generation
        os.write_u8(self.is_ground_content as u8);

        // interaction
        os.write_u8(self.walkable as u8);
        Pointabilities::serialize_pointability_type(os, self.pointable);
        os.write_u8(self.diggable as u8);
        os.write_u8(self.climbable as u8);
        os.write_u8(self.buildable_to as u8);
        os.write_u8(self.rightclickable as u8);
        os.write_u32(self.damage_per_second);

        // liquid
        let mut liquid_type_bc = self.liquid_type;
        if protocol_version <= 39 {
            // Since commit 7f25823, liquid drawtypes can be used even with
            // LIQUID_NONE. Solution: force liquid type accordingly to
            // accepted values
            if self.drawtype == NodeDrawType::Liquid {
                liquid_type_bc = LiquidType::Source;
            } else if self.drawtype == NodeDrawType::FlowingLiquid {
                liquid_type_bc = LiquidType::Flowing;
            }
        }
        os.write_u8(liquid_type_bc as u8);
        os.write_string16(&self.liquid_alternative_flowing);
        os.write_string16(&self.liquid_alternative_source);
        os.write_u8(self.liquid_viscosity);
        os.write_u8(self.liquid_renewable as u8);
        os.write_u8(self.liquid_range);
        os.write_u8(self.drowning);
        os.write_u8(self.floodable as u8);

        // node boxes
        self.node_box.serialize(os, protocol_version);
        self.selection_box.serialize(os, protocol_version);
        self.collision_box.serialize(os, protocol_version);

        // sound
        self.sound_footstep.serialize_simple(os, protocol_version);
        self.sound_dig.serialize_simple(os, protocol_version);
        self.sound_dug.serialize_simple(os, protocol_version);

        // legacy
        os.write_u8(self.legacy_facedir_simple as u8);
        os.write_u8(self.legacy_wallmounted as u8);

        // new attributes
        os.write_string16(&self.node_dig_prediction);
        os.write_u8(self.leveled_max);
        os.write_u8(self.alpha as u8);
        os.write_u8(self.move_resistance);
        os.write_u8(self.liquid_move_physics as u8);
        os.write_u8(self.post_effect_color_shaded as u8);
    }

    pub fn de_serialize(&mut self, is: &mut Reader<'_>, protocol_version: u16) -> Result<(), SerializationError> {
        if is.read_u8()? < CONTENTFEATURES_VERSION {
            return Err(SerializationError::Serialization(
                "unsupported ContentFeatures version".into(),
            ));
        }

        // general
        self.name = is.read_string16()?;
        self.groups.clear();
        let groups_size = is.read_u16()?;
        for _ in 0..groups_size {
            let name = is.read_string16()?;
            let value = is.read_s16()?;
            self.groups.insert(name, value as i32);
        }

        self.param_type = match is.read_u8()? {
            1 => ContentParamType::Light,
            _ => ContentParamType::None,
        };

        self.param_type_2 = match ContentParamType2::try_from(is.read_u8()?) {
            Ok(t) => t,
            Err(_) => ContentParamType2::None,
        };

        // visual
        self.drawtype = match NodeDrawType::try_from(is.read_u8()?) {
            Ok(t) => t,
            Err(_) => NodeDrawType::Normal,
        };
        self.mesh = is.read_string16()?;
        self.visual_scale = is.read_f32()?;
        if is.read_u8()? != 6 {
            return Err(SerializationError::Serialization(
                "unsupported tile count".into(),
            ));
        }
        for td in &mut self.tiledef {
            td.de_serialize(is, self.drawtype, protocol_version)?;
        }
        for td in &mut self.tiledef_overlay {
            td.de_serialize(is, self.drawtype, protocol_version)?;
        }
        if is.read_u8()? != CF_SPECIAL_COUNT as u8 {
            return Err(SerializationError::Serialization(
                "unsupported CF_SPECIAL_COUNT".into(),
            ));
        }
        for td in &mut self.tiledef_special {
            td.de_serialize(is, self.drawtype, protocol_version)?;
        }
        let legacy_alpha = is.read_u8()?;
        self.set_alpha_from_legacy(legacy_alpha);
        self.color.set_red((is.read_u8()?) as u32);
        self.color.set_green((is.read_u8()?) as u32);
        self.color.set_blue((is.read_u8()?) as u32);
        self.palette_name = is.read_string16()?;
        self.waving = is.read_u8()?;
        self.connect_sides = is.read_u8()?;
        {
            self.connects_to_ids.clear();
            let connects_to_size = is.read_u16()?;
            for _ in 0..connects_to_size {
                self.connects_to_ids.push(is.read_u16()?);
            }
        }
        self.post_effect_color = is.read_argb8()?;
        self.leveled = is.read_u8()?;

        // lighting-related
        self.light_propagates = is.read_u8()? != 0;
        self.sunlight_propagates = is.read_u8()? != 0;
        self.light_source = is.read_u8()?.min(LIGHT_MAX);

        // map generation
        self.is_ground_content = is.read_u8()? != 0;

        // interaction
        self.walkable = is.read_u8()? != 0;
        self.pointable = Pointabilities::de_serialize_pointability_type(is)?;
        self.diggable = is.read_u8()? != 0;
        self.climbable = is.read_u8()? != 0;
        self.buildable_to = is.read_u8()? != 0;
        self.rightclickable = is.read_u8()? != 0;
        self.damage_per_second = is.read_u32()?;

        // liquid
        self.liquid_type = match LiquidType::try_from(is.read_u8()?) {
            Ok(t) => t,
            Err(_) => LiquidType::None,
        };
        self.liquid_move_physics = self.liquid_type != LiquidType::None;
        self.liquid_alternative_flowing = is.read_string16()?;
        self.liquid_alternative_source = is.read_string16()?;
        self.liquid_viscosity = is.read_u8()?;
        self.move_resistance = self.liquid_viscosity; // set default move_resistance
        self.liquid_renewable = is.read_u8()? != 0;
        self.liquid_range = is.read_u8()?;
        self.drowning = is.read_u8()?;
        self.floodable = is.read_u8()? != 0;

        // node boxes
        self.node_box.de_serialize(is)?;
        self.selection_box.de_serialize(is)?;
        self.collision_box.de_serialize(is)?;

        // sounds
        self.sound_footstep.de_serialize_simple(is, protocol_version)?;
        self.sound_dig.de_serialize_simple(is, protocol_version)?;
        self.sound_dug.de_serialize_simple(is, protocol_version)?;

        // read legacy properties
        self.legacy_facedir_simple = is.read_u8()? != 0;
        self.legacy_wallmounted = is.read_u8()? != 0;

        'extra: {
            self.node_dig_prediction = is.read_string16()?;

            if !is.can_read() {
                break 'extra;
            }
            // >= 5.3.0-dev

            self.leveled_max = is.read_u8()?;

            if !is.can_read() {
                break 'extra;
            }
            // >= 5.4.0-dev

            self.alpha = match is.read_u8()? {
                0 => AlphaMode::Blend,
                1 => AlphaMode::Clip,
                2 => AlphaMode::Opaque,
                // LegacyCompat and unknown -> OPAQUE
                _ => AlphaMode::Opaque,
            };

            if !is.can_read() {
                break 'extra;
            }
            // >= 5.5.0-dev

            self.move_resistance = is.read_u8()?;
            self.liquid_move_physics = is.read_u8()? != 0;

            if !is.can_read() {
                break 'extra;
            }
            // >= 5.8.0-dev

            self.post_effect_color_shaded = is.read_u8()? != 0;

            // Add new code here
        }
        Ok(())
    }
}

impl TryFrom<u8> for ContentParamType2 {
    type Error = ();
    fn try_from(v: u8) -> Result<Self, Self::Error> {
        Ok(match v {
            0 => ContentParamType2::None,
            1 => ContentParamType2::Full,
            2 => ContentParamType2::FlowingLiquid,
            3 => ContentParamType2::Facedir,
            4 => ContentParamType2::WallMounted,
            5 => ContentParamType2::Leveled,
            6 => ContentParamType2::Degrotate,
            7 => ContentParamType2::MeshOptions,
            8 => ContentParamType2::Color,
            9 => ContentParamType2::ColoredFacedir,
            10 => ContentParamType2::ColoredWallmounted,
            11 => ContentParamType2::GlasslikeLiquidLevel,
            12 => ContentParamType2::ColoredDegrotate,
            13 => ContentParamType2::Fourdir,
            14 => ContentParamType2::ColoredFourdir,
            _ => return Err(()),
        })
    }
}

impl TryFrom<u8> for NodeDrawType {
    type Error = ();
    fn try_from(v: u8) -> Result<Self, Self::Error> {
        Ok(match v {
            0 => NodeDrawType::Normal,
            1 => NodeDrawType::Airlike,
            2 => NodeDrawType::Liquid,
            3 => NodeDrawType::FlowingLiquid,
            4 => NodeDrawType::Glasslike,
            5 => NodeDrawType::AllFaces,
            6 => NodeDrawType::AllFacesOptional,
            7 => NodeDrawType::Torchlike,
            8 => NodeDrawType::Signlike,
            9 => NodeDrawType::Plantlike,
            10 => NodeDrawType::Fencelike,
            11 => NodeDrawType::Raillike,
            12 => NodeDrawType::Nodebox,
            13 => NodeDrawType::GlasslikeFramed,
            14 => NodeDrawType::Firelike,
            15 => NodeDrawType::GlasslikeFramedOptional,
            16 => NodeDrawType::Mesh,
            17 => NodeDrawType::PlantlikeRooted,
            _ => return Err(()),
        })
    }
}

impl TryFrom<u8> for LiquidType {
    type Error = ();
    fn try_from(v: u8) -> Result<Self, Self::Error> {
        Ok(match v {
            0 => LiquidType::None,
            1 => LiquidType::Flowing,
            2 => LiquidType::Source,
            _ => return Err(()),
        })
    }
}

/// `core::aabbox3d<s16>` shim for the selection box int union.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Aabb3s16 {
    pub min_edge: V3s16,
    pub max_edge: V3s16,
}

/// The manager is first filled with registered nodes, then as the game
/// begins, functions only get `const` pointers to it.
#[derive(Debug)]
pub struct NodeDefManager {
    /// Features indexed by ID.
    m_content_features: Vec<ContentFeatures>,

    /// A mapping for fast conversion between names and IDs
    m_name_id_mapping: NameIdMapping,

    /// Like m_name_id_mapping, but maps only from names to IDs, and includes
    /// aliases too. Note: Not serialized.
    m_name_id_mapping_with_aliases: HashMap<String, ContentT>,

    /// A mapping from group names to a vector of content types that belong
    /// to it. Note: Not serialized.
    m_group_to_items: HashMap<String, Vec<ContentT>>,

    /// The next ID that might be free to allocate.
    m_next_id: ContentT,

    /// True if all nodes have been registered.
    m_node_registration_complete: bool,

    /// The union of all nodes' selection boxes.
    m_selection_box_union: Aabb3f,

    /// The smallest box in integer node coordinates that contains all nodes'
    /// selection boxes.
    m_selection_box_int_union: Aabb3s16,

    /// Fast cache of content lighting flags.
    m_content_lighting_flag_cache: Vec<ContentLightingFlags>,
}

impl Default for NodeDefManager {
    fn default() -> Self {
        Self::new()
    }
}

impl NodeDefManager {
    /// Creates a NodeDefManager, and registers three ContentFeatures:
    /// CONTENT_AIR, CONTENT_UNKNOWN and CONTENT_IGNORE.
    ///
    /// Note the upstream quirk: the mapgen stone node has id 0 and is NOT
    /// registered in the manager — id 0 stays unnamed until a mod registers
    /// a node; `get(0)` then falls back to CONTENT_UNKNOWN. The three builtin
    /// ids are 125/126/127.
    pub fn new() -> Self {
        let mut mgr = NodeDefManager {
            m_content_features: Vec::new(),
            m_name_id_mapping: NameIdMapping::new(),
            m_name_id_mapping_with_aliases: HashMap::new(),
            m_group_to_items: HashMap::new(),
            m_next_id: 0,
            m_node_registration_complete: false,
            m_selection_box_union: DUMMY_BOX,
            m_selection_box_int_union: Aabb3s16::default(),
            m_content_lighting_flag_cache: Vec::new(),
        };
        mgr.clear();
        mgr
    }

    pub fn clear(&mut self) {
        self.m_content_features.clear();
        self.m_name_id_mapping.clear();
        self.m_name_id_mapping_with_aliases.clear();
        self.m_group_to_items.clear();
        self.m_next_id = 0;
        self.m_selection_box_union = Aabb3f::from_point(V3f::new(0.0, 0.0, 0.0));
        self.m_selection_box_int_union = Aabb3s16::default();

        self.reset_node_resolve_state();

        let initial_length = CONTENT_UNKNOWN.max(CONTENT_AIR).max(CONTENT_IGNORE) as usize + 1;
        self.m_content_features
            .resize_with(initial_length, ContentFeatures::default);

        self.m_content_lighting_flag_cache =
            vec![ContentLightingFlags::default(); CONTENT_MAX as usize + 1];

        // Set CONTENT_UNKNOWN
        {
            let mut f = ContentFeatures::new();
            f.name = "unknown".to_string();
            for t in &mut f.tiledef {
                t.name = "unknown_node.png".to_string();
            }
            // Insert directly into containers
            let c = CONTENT_UNKNOWN;
            for cache in self.m_content_lighting_flag_cache.iter_mut() {
                *cache = f.get_lighting_flags();
            }
            self.add_name_id_mapping(c, &f.name);
            self.m_content_features[c as usize] = f;
        }

        // Set CONTENT_AIR
        {
            let mut f = ContentFeatures::new();
            f.name = "air".to_string();
            f.drawtype = NodeDrawType::Airlike;
            f.param_type = ContentParamType::Light;
            f.light_propagates = true;
            f.sunlight_propagates = true;
            f.walkable = false;
            f.pointable = PointabilityType::PointableNot;
            f.diggable = false;
            f.buildable_to = true;
            f.floodable = true;
            f.is_ground_content = true;
            // Insert directly into containers
            let c = CONTENT_AIR;
            self.m_content_lighting_flag_cache[c as usize] = f.get_lighting_flags();
            self.add_name_id_mapping(c, &f.name);
            self.m_content_features[c as usize] = f;
        }

        // Set CONTENT_IGNORE
        {
            let mut f = ContentFeatures::new();
            f.name = "ignore".to_string();
            f.drawtype = NodeDrawType::Airlike;
            f.param_type = ContentParamType::None;
            f.light_propagates = false;
            f.sunlight_propagates = false;
            f.walkable = false;
            f.pointable = PointabilityType::PointableNot;
            f.diggable = false;
            f.buildable_to = true; // A way to remove accidental CONTENT_IGNOREs
            f.is_ground_content = true;
            // Insert directly into containers
            let c = CONTENT_IGNORE;
            self.m_content_lighting_flag_cache[c as usize] = f.get_lighting_flags();
            self.add_name_id_mapping(c, &f.name);
            self.m_content_features[c as usize] = f;
        }
    }

    /// Returns the properties for the given content type, falling back to
    /// CONTENT_UNKNOWN if not registered.
    pub fn get(&self, c: ContentT) -> &ContentFeatures {
        if (c as usize) < self.m_content_features.len()
            && !self.m_content_features[c as usize].name.is_empty()
        {
            &self.m_content_features[c as usize]
        } else {
            &self.m_content_features[CONTENT_UNKNOWN as usize]
        }
    }

    /// Returns the properties of the given node.
    pub fn get_node(&self, n: &MapNode) -> &ContentFeatures {
        self.get(n.get_content())
    }

    pub fn get_lighting_flags(&self, c: ContentT) -> ContentLightingFlags {
        // No bound check is necessary, since the array's length is
        // CONTENT_MAX + 1. (Kept as a plain index like upstream.)
        self.m_content_lighting_flag_cache[c as usize]
    }

    pub fn get_node_lighting_flags(&self, n: &MapNode) -> ContentLightingFlags {
        self.get_lighting_flags(n.get_content())
    }

    /// Returns the properties for a node name, or CONTENT_UNKNOWN.
    pub fn get_name(&self, name: &str) -> &ContentFeatures {
        let id = self.get_id(name).unwrap_or(CONTENT_UNKNOWN);
        self.get(id)
    }

    /// Returns the content ID for the given name, if found.
    pub fn get_id(&self, name: &str) -> Option<ContentT> {
        self.m_name_id_mapping_with_aliases.get(name).copied()
    }

    /// Returns the content ID for the given name, or CONTENT_IGNORE.
    pub fn get_id_or_ignore(&self, name: &str) -> ContentT {
        self.get_id(name).unwrap_or(CONTENT_IGNORE)
    }

    /// Returns the content IDs of the given node name or node group name.
    /// Group names start with "group:".
    pub fn get_ids(&self, name: &str, result: &mut Vec<ContentT>) -> bool {
        if !name.starts_with("group:") {
            if let Some(id) = self.get_id(name) {
                result.push(id);
                return true;
            }
            return false;
        }

        let group = &name[6..];
        let Some(items) = self.m_group_to_items.get(group) else {
            return true;
        };
        result.extend_from_slice(items);
        true
    }

    pub fn get_selection_box_int_union(&self) -> Aabb3s16 {
        self.m_selection_box_int_union
    }

    /// Checks whether a node connects to an adjacent node.
    /// Bits: +y (least significant), -y, -z, -x, +z, +x (most significant).
    pub fn nodebox_connects(&self, from: MapNode, to: MapNode, connect_face: u8) -> bool {
        let f1 = self.get_node(&from);

        if f1.drawtype != NodeDrawType::Nodebox || f1.node_box.type_ != NodeBoxType::Connected {
            return false;
        }

        // lookup target in connected set
        if !f1.connects_to_ids.contains(&to.param0) {
            return false;
        }

        let f2 = self.get_node(&to);

        if f2.drawtype == NodeDrawType::Nodebox && f2.node_box.type_ == NodeBoxType::Connected {
            // ignores actually looking if back connection exists
            return f2.connects_to_ids.contains(&from.param0);
        }

        // does to node declare usable faces?
        if f2.connect_sides > 0 {
            if (f2.param_type_2 == ContentParamType2::Facedir
                || f2.param_type_2 == ContentParamType2::ColoredFacedir
                || f2.param_type_2 == ContentParamType2::Fourdir
                || f2.param_type_2 == ContentParamType2::ColoredFourdir)
                && (connect_face >= 4)
            {
                const ROT: [u8; 33 * 4] = {
                    let mut t = [0u8; 33 * 4];
                    let mut i = 0;
                    while i < 33 {
                        t[i * 4] = 0;
                        t[i * 4 + 1] = 0;
                        t[i * 4 + 2] = 0;
                        t[i * 4 + 3] = 0;
                        i += 1;
                    }
                    t[4 * 4] = 4;
                    t[4 * 4 + 1] = 32;
                    t[4 * 4 + 2] = 16;
                    t[4 * 4 + 3] = 8; // 4 - back
                    t[8 * 4] = 8;
                    t[8 * 4 + 1] = 4;
                    t[8 * 4 + 2] = 32;
                    t[8 * 4 + 3] = 16; // 8 - right
                    t[16 * 4] = 16;
                    t[16 * 4 + 1] = 8;
                    t[16 * 4 + 2] = 4;
                    t[16 * 4 + 3] = 32; // 16 - front
                    t[32 * 4] = 32;
                    t[32 * 4 + 1] = 16;
                    t[32 * 4 + 2] = 8;
                    t[32 * 4 + 3] = 4; // 32 - left
                    t
                };
                if f2.param_type_2 == ContentParamType2::Facedir
                    || f2.param_type_2 == ContentParamType2::ColoredFacedir
                {
                    // FIXME: support arbitrary rotations (to.param2 & 0x1F) (#7696)
                    return (f2.connect_sides
                        & ROT[(connect_face as usize * 4) + (to.param2 & 0x03) as usize])
                        != 0;
                } else {
                    return (f2.connect_sides
                        & ROT[(connect_face as usize * 4) + (to.param2 & 0x03) as usize])
                        != 0;
                }
            }
            return (f2.connect_sides & connect_face) != 0;
        }
        // the target is just a regular node, so connect no matter back connection
        true
    }

    /// Registers a new node type with the given name and allocates a new
    /// content ID.
    pub fn set(&mut self, name: &str, def: ContentFeatures) -> ContentT {
        // Pre-conditions
        assert!(!name.is_empty());
        assert!(name != "ignore");
        assert!(name == def.name);

        let mut id = CONTENT_IGNORE;
        if let Some(existing) = self.m_name_id_mapping.get_id(name) {
            // Already registered: re-set the features on the existing id
            // (upstream `getNameId` fills the existing id).
            id = existing;
        } else {
            // ignore aliases
            // Get new id
            id = self.allocate_id();
            if id == CONTENT_IGNORE {
                eprintln!("NodeDefManager: Absolute limit reached");
                return CONTENT_IGNORE;
            }
            self.add_name_id_mapping(id, name);
        }

        // Clear old groups in case of re-registration
        self.erase_id_from_groups(id);

        self.m_content_features[id as usize] = def;

        // recompute derived fields on the stored copy
        {
            let f = &mut self.m_content_features[id as usize];
            f.floats = itemgroup_get(&f.groups, "float") != 0;
        }
        let f = &self.m_content_features[id as usize];
        let lighting = f.get_lighting_flags();
        let (_name, selection_box) = (f.name.clone(), f.selection_box.clone());
        let sel_f = f.clone();
        self.m_content_lighting_flag_cache[id as usize] = lighting;

        let mut union_box = self.m_selection_box_union;
        get_node_box_union(&selection_box, &sel_f, &mut union_box);
        self.m_selection_box_union = union_box;
        self.fix_selection_box_int_union();

        // Add this content to the list of all groups it belongs to
        for group_name in self.m_content_features[id as usize].groups.keys() {
            self.m_group_to_items
                .entry(group_name.clone())
                .or_default()
                .push(id);
        }

        id
    }

    /// Allocates a blank node ID for the given name.
    pub fn allocate_dummy(&mut self, name: &str) -> ContentT {
        assert!(!name.is_empty()); // Pre-condition
        let mut f = ContentFeatures::new();
        f.name = name.to_string();
        self.set(name, f)
    }

    /// Removes the given node name from the manager.
    /// The node ID will remain in the manager, but won't be linked to any name.
    pub fn remove_node(&mut self, name: &str) {
        // Pre-condition
        assert!(!name.is_empty());

        // Erase name from name ID mapping
        if let Some(id) = self.m_name_id_mapping.get_id(name) {
            self.m_name_id_mapping.erase_name(name);
            self.m_name_id_mapping_with_aliases.remove(name);

            self.erase_id_from_groups(id);
        }
    }

    /// Regenerates the alias list (a map from names to node IDs).
    /// `aliases` maps item names to their converted-to names (upstream reads
    /// them from IItemDefManager).
    pub fn update_aliases(&mut self, aliases: &BTreeMap<String, String>) {
        self.m_name_id_mapping_with_aliases.clear();
        for (name, convert_to) in aliases {
            if let Some(id) = self.m_name_id_mapping.get_id(convert_to) {
                self.m_name_id_mapping_with_aliases
                    .insert(name.clone(), id);
            }
        }
    }

    /// Applies texture overrides (upstream: applyTextureOverrides).
    /// Each entry is (node id name, target tile index, texture name,
    /// world_scale).
    pub fn apply_texture_overrides(
        &mut self,
        overrides: &[(String, OverrideTarget, String, u8)],
    ) {
        for (id_name, target, texture, world_scale) in overrides {
            let Some(id) = self.get_id(id_name) else {
                continue; // Ignore unknown node
            };

            let nodedef = &mut self.m_content_features[id as usize];

            let apply = |tile: &mut TileDef| {
                tile.name = texture.clone();
                if *world_scale > 0 {
                    tile.align_style = AlignStyle::World;
                    tile.scale = *world_scale;
                }
            };

            let target_idx: Option<usize> = match target {
                OverrideTarget::Top => Some(0),
                OverrideTarget::Bottom => Some(1),
                OverrideTarget::Right => Some(2),
                OverrideTarget::Left => Some(3),
                OverrideTarget::Back => Some(4),
                OverrideTarget::Front => Some(5),
                OverrideTarget::Special1 => None,
                OverrideTarget::Special2 => None,
                OverrideTarget::Special3 => None,
                OverrideTarget::Special4 => None,
                OverrideTarget::Special5 => None,
                OverrideTarget::Special6 => None,
                OverrideTarget::OverlayTop => None,
                OverrideTarget::OverlayBottom => None,
                OverrideTarget::OverlayRight => None,
                OverrideTarget::OverlayLeft => None,
                OverrideTarget::OverlayBack => None,
                OverrideTarget::OverlayFront => None,
            };
            if let Some(i) = target_idx {
                apply(&mut nodedef.tiledef[i]);
            } else {
                let special_idx: Option<usize> = match target {
                    OverrideTarget::Special1 => Some(0),
                    OverrideTarget::Special2 => Some(1),
                    OverrideTarget::Special3 => Some(2),
                    OverrideTarget::Special4 => Some(3),
                    OverrideTarget::Special5 => Some(4),
                    OverrideTarget::Special6 => Some(5),
                    _ => None,
                };
                if let Some(i) = special_idx {
                    apply(&mut nodedef.tiledef_special[i]);
                } else {
                    let overlay_idx: Option<usize> = match target {
                        OverrideTarget::OverlayTop => Some(0),
                        OverrideTarget::OverlayBottom => Some(1),
                        OverrideTarget::OverlayRight => Some(2),
                        OverrideTarget::OverlayLeft => Some(3),
                        OverrideTarget::OverlayBack => Some(4),
                        OverrideTarget::OverlayFront => Some(5),
                        _ => None,
                    };
                    if let Some(i) = overlay_idx {
                        apply(&mut nodedef.tiledef_overlay[i]);
                    }
                }
            }
        }
    }

    /// Applies a function to all Content Features.
    pub fn apply_function(&mut self, function: &dyn Fn(&mut ContentFeatures)) {
        for f in &mut self.m_content_features {
            function(f);
        }
    }

    /// Returns the amount of managed content IDs.
    /// Invalid and removed IDs are also counted.
    pub fn size(&self) -> u32 {
        self.m_content_features.len() as u32
    }

    /// Writes the content of this manager to the given output stream.
    pub fn serialize(&self, os: &mut Writer, protocol_version: u16) {
        os.write_u8(1); // version
        let mut os2 = Writer::new();
        let mut count: u16 = 0;
        for (i, f) in self.m_content_features.iter().enumerate() {
            let i = i as u16;
            if i == CONTENT_IGNORE || i == CONTENT_AIR || i == CONTENT_UNKNOWN {
                continue;
            }
            if f.name.is_empty() {
                continue;
            }
            os2.write_u16(i);
            // Wrap it in a string to allow different lengths without
            // strict version incompatibilities
            let mut wrapper_os = Writer::new();
            f.serialize(&mut wrapper_os, protocol_version);
            // Binary-safe wrapper (the payload may contain arbitrary bytes).
            os2.write_string16_bytes(&wrapper_os.buf);

            // must not overflow
            assert!(count != u16::MAX, "overflow");
            count += 1;
        }
        os.write_u16(count);
        os.write_string32_bytes(&os2.buf);
    }

    /// Restores the manager from a serialized stream.
    /// This clears the previous state.
    pub fn de_serialize(&mut self, is: &mut Reader<'_>, protocol_version: u16) -> Result<(), SerializationError> {
        self.clear();

        if is.read_u8()? < 1 {
            return Err(SerializationError::Serialization(
                "unsupported NodeDefinitionManager version".into(),
            ));
        }

        let count = is.read_u16()?;
        // Binary-safe: the blob may contain arbitrary bytes.
        let inner = is.read_string32_bytes()?;
        let mut is2 = Reader::new(&inner);
        for _ in 0..count {
            let i = is2.read_u16()?;

            // Read it from the string wrapper
            let wrapper = is2.read_string16_bytes()?;
            let mut wrapper_is = Reader::new(&wrapper);
            let mut new_f = ContentFeatures::new();
            new_f.de_serialize(&mut wrapper_is, protocol_version)?;

            // Check error conditions
            if i == CONTENT_IGNORE || i == CONTENT_AIR || i == CONTENT_UNKNOWN {
                eprintln!(
                    "NodeDefManager::deSerialize(): not changing builtin node {i}"
                );
                continue;
            }
            if new_f.name.is_empty() {
                eprintln!("NodeDefManager::deSerialize(): received empty name");
                continue;
            }

            // Ignore aliases
            if let Some(existing_id) = self.m_name_id_mapping.get_id(&new_f.name) {
                if i != existing_id {
                    eprintln!(
                        "NodeDefManager::deSerialize(): already defined with different ID: {} existing: {existing_id} this: {i}",
                        new_f.name
                    );
                    continue;
                }
            }

            // All is ok, add node definition with the requested ID
            if i as usize >= self.m_content_features.len() {
                self.m_content_features
                    .resize_with(i as usize + 1, ContentFeatures::default);
            }
            self.m_content_features[i as usize] = new_f;

            {
                let f = &mut self.m_content_features[i as usize];
                f.floats = itemgroup_get(&f.groups, "float") != 0;
            }
            let lighting = self.m_content_features[i as usize].get_lighting_flags();
            let (name, selection_box) = {
                let f = &self.m_content_features[i as usize];
                (f.name.clone(), f.selection_box.clone())
            };
            self.m_content_lighting_flag_cache[i as usize] = lighting;
            self.add_name_id_mapping(i, &name);

            let mut union_box = self.m_selection_box_union;
            get_node_box_union(&selection_box, &self.m_content_features[i as usize], &mut union_box);
            self.m_selection_box_union = union_box;
            self.fix_selection_box_int_union();
        }

        // Since liquid_alternative_flowing_id and liquid_alternative_source_id
        // are not sent, resolve them client-side too.
        self.resolve_crossrefs();
        Ok(())
    }

    pub fn set_node_registration_status(&mut self, completed: bool) {
        self.m_node_registration_complete = completed;
    }

    /// Notifies registered resolvers; NodeResolver bookkeeping is not ported
    /// (no concrete resolver types live in this slice), so this is a no-op
    /// that just marks registration complete.
    pub fn run_node_resolve_callbacks(&mut self) {}

    /// Sets the registration completion flag to false.
    pub fn reset_node_resolve_state(&mut self) {
        self.m_node_registration_complete = false;
    }

    /// Resolves (caches the IDs) cross-references between nodes, like liquid
    /// alternatives. Must be called after node registration has finished!
    pub fn resolve_crossrefs(&mut self) {
        for i in 0..self.m_content_features.len() {
            let is_liquid = self.m_content_features[i].is_liquid()
                || self.m_content_features[i].is_liquid_render();
            if is_liquid {
                let flowing = self.m_content_features[i].liquid_alternative_flowing.clone();
                let source = self.m_content_features[i].liquid_alternative_source.clone();
                self.m_content_features[i].liquid_alternative_flowing_id =
                    self.get_id_or_ignore(&flowing);
                self.m_content_features[i].liquid_alternative_source_id =
                    self.get_id_or_ignore(&source);
                continue;
            }
            let (drawtype_ok, box_type, connects_to) = {
                let f = &self.m_content_features[i];
                (
                    f.drawtype == NodeDrawType::Nodebox,
                    f.node_box.type_,
                    f.connects_to.clone(),
                )
            };
            if !drawtype_ok || box_type != NodeBoxType::Connected {
                continue;
            }

            let mut ids = Vec::new();
            for name in &connects_to {
                self.get_ids(name, &mut ids);
            }
            ids.sort_unstable();
            ids.dedup();
            self.m_content_features[i].connects_to_ids = ids;
        }
    }

    /// returns CONTENT_IGNORE if no free ID found
    fn allocate_id(&mut self) -> ContentT {
        let mut id = self.m_next_id;
        loop {
            // overflow? (upstream: id >= m_next_id fails after wrap)
            if id < self.m_next_id {
                break;
            }
            while id as usize >= self.m_content_features.len() {
                self.m_content_features.push(ContentFeatures::new());
            }
            let f = &self.m_content_features[id as usize];
            if f.name.is_empty() {
                // use saturating add, to avoid overflow of m_next_id
                if id < CONTENT_MAX {
                    self.m_next_id = id + 1;
                } else {
                    self.m_next_id = CONTENT_MAX;
                }
                return id;
            }
            id += 1;
        }
        // If we arrive here, an overflow occurred in id.
        // That means no ID was found
        CONTENT_IGNORE
    }

    fn add_name_id_mapping(&mut self, i: ContentT, name: &str) {
        self.m_name_id_mapping.set(i, name);
        self.m_name_id_mapping_with_aliases
            .insert(name.to_string(), i);
    }

    fn erase_id_from_groups(&mut self, id: ContentT) {
        // For all groups in m_group_to_items...
        let keys: Vec<String> = self.m_group_to_items.keys().cloned().collect();
        for key in keys {
            let became_empty = match self.m_group_to_items.get_mut(&key) {
                Some(items) => {
                    // Remove any occurrence of the id in the group items vector.
                    items.retain(|&x| x != id);
                    items.is_empty()
                }
                None => false,
            };
            // If group is empty, erase its vector from the map.
            if became_empty {
                self.m_group_to_items.remove(&key);
            }
        }
    }

    fn fix_selection_box_int_union(&mut self) {
        let u = self.m_selection_box_union;
        self.m_selection_box_int_union.min_edge = V3s16::new(
            (u.min_edge.x / BS + 0.5).floor() as i16,
            (u.min_edge.y / BS + 0.5).floor() as i16,
            (u.min_edge.z / BS + 0.5).floor() as i16,
        );
        self.m_selection_box_int_union.max_edge = V3s16::new(
            (u.max_edge.x / BS - 0.5).ceil() as i16,
            (u.max_edge.y / BS - 0.5).ceil() as i16,
            (u.max_edge.z / BS - 0.5).ceil() as i16,
        );
    }

    pub fn name_id_mapping(&self) -> &NameIdMapping {
        &self.m_name_id_mapping
    }
}

/// Target of a texture override (upstream: texture_override.h OverrideTarget).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OverrideTarget {
    Top,
    Bottom,
    Right,
    Left,
    Back,
    Front,
    Special1,
    Special2,
    Special3,
    Special4,
    Special5,
    Special6,
    OverlayTop,
    OverlayBottom,
    OverlayRight,
    OverlayLeft,
    OverlayBack,
    OverlayFront,
}

/// Returns a box that contains the nodebox in every case.
/// The argument node_union is expanded.
fn get_node_box_union(nodebox: &NodeBox, features: &ContentFeatures, box_union: &mut Aabb3f) {
    fn box_vector_union(boxes: &[Aabb3f], box_union: &mut Aabb3f) {
        for b in boxes {
            box_union.add_internal_box(*b);
        }
    }

    match nodebox.type_ {
        NodeBoxType::Fixed | NodeBoxType::Leveled => {
            // Raw union
            let mut half_processed = Aabb3f::from_point(V3f::new(0.0, 0.0, 0.0));
            box_vector_union(&nodebox.fixed, &mut half_processed);
            // Set leveled boxes to maximal
            if nodebox.type_ == NodeBoxType::Leveled {
                half_processed.max_edge.y = BS / 2.0;
            }
            if features.param_type_2 == ContentParamType2::Facedir
                || features.param_type_2 == ContentParamType2::ColoredFacedir
                || features.param_type_2 == ContentParamType2::Fourdir
                || features.param_type_2 == ContentParamType2::ColoredFourdir
            {
                // Get maximal coordinate
                let coords = [
                    half_processed.min_edge.x.abs(),
                    half_processed.min_edge.y.abs(),
                    half_processed.min_edge.z.abs(),
                    half_processed.max_edge.x.abs(),
                    half_processed.max_edge.y.abs(),
                    half_processed.max_edge.z.abs(),
                ];
                let mut max = 0.0f32;
                for coord in coords {
                    if max < coord {
                        max = coord;
                    }
                }
                // Add the union of all possible rotated boxes
                box_union.add_internal_point(V3f::new(-max, -max, -max));
                box_union.add_internal_point(V3f::new(max, max, max));
            } else {
                box_union.add_internal_box(half_processed);
            }
        }
        NodeBoxType::WallMounted => {
            // Add fix boxes
            box_union.add_internal_box(nodebox.wall_top);
            box_union.add_internal_box(nodebox.wall_bottom);
            // Find maximal coordinate in the X-Z plane
            let coords = [
                nodebox.wall_side.min_edge.x.abs(),
                nodebox.wall_side.min_edge.z.abs(),
                nodebox.wall_side.max_edge.x.abs(),
                nodebox.wall_side.max_edge.z.abs(),
            ];
            let mut max = 0.0f32;
            for coord in coords {
                if max < coord {
                    max = coord;
                }
            }
            // Add the union of all possible rotated boxes
            box_union.add_internal_point(V3f::new(-max, nodebox.wall_side.min_edge.y, -max));
            box_union.add_internal_point(V3f::new(max, nodebox.wall_side.max_edge.y, max));
        }
        NodeBoxType::Connected => {
            let Some(c) = nodebox.connected.as_ref() else {
                return;
            };
            // Add all possible connected boxes
            box_vector_union(&nodebox.fixed, box_union);
            box_vector_union(&c.connect_top, box_union);
            box_vector_union(&c.connect_bottom, box_union);
            box_vector_union(&c.connect_front, box_union);
            box_vector_union(&c.connect_left, box_union);
            box_vector_union(&c.connect_back, box_union);
            box_vector_union(&c.connect_right, box_union);
            box_vector_union(&c.disconnected_top, box_union);
            box_vector_union(&c.disconnected_bottom, box_union);
            box_vector_union(&c.disconnected_front, box_union);
            box_vector_union(&c.disconnected_left, box_union);
            box_vector_union(&c.disconnected_back, box_union);
            box_vector_union(&c.disconnected_right, box_union);
            box_vector_union(&c.disconnected, box_union);
            box_vector_union(&c.disconnected_sides, box_union);
        }
        // NODEBOX_REGULAR
        NodeBoxType::Regular => {
            box_union.add_internal_point(V3f::new(-BS / 2.0, -BS / 2.0, -BS / 2.0));
            box_union.add_internal_point(V3f::new(BS / 2.0, BS / 2.0, BS / 2.0));
        }
    }
}

