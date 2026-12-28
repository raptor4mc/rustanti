// Port of the client-side tile specification (upstream: src/client/tile.h and
// the parts of src/client/node_visuals.* that mesh generation consumes).
//
// This is a data-level port: textures are represented by their names, there is
// no GPU interaction here. The render crate consumes these types.
//
// SPDX-License-Identifier: LGPL-2.1-or-later

use std::collections::HashMap;

use luanti_map::irr_math::SColor;
use luanti_map::nodedef::{
    AlignStyle, ContentFeatures, NodeDefManager, CF_SPECIAL_COUNT,
};

pub const MAX_TILE_LAYERS: usize = 2;

// material_flags (upstream tile.h), subset relevant to mesh generation
pub const MATERIAL_FLAG_BACKFACE_CULLING: u32 = 1;
pub const MATERIAL_FLAG_CRACK: u32 = 2;
pub const MATERIAL_FLAG_ANIMATION: u32 = 4;
pub const MATERIAL_FLAG_EMPTY: u32 = 0x40;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TileRotation {
    #[default]
    None,
    R90,
    R180,
    R270,
}

#[derive(Debug, Clone, Default)]
pub struct TileLayer {
    pub texture: String,
    pub material_flags: u32,
    pub color: SColor,
    pub has_color: bool,
    pub world_aligned: bool,
    pub scale: u8,
}

impl TileLayer {
    pub fn empty(&self) -> bool {
        self.material_flags & MATERIAL_FLAG_EMPTY != 0 || self.texture.is_empty()
    }

    /// Upstream TileLayer::isTransparent() is driven by texture alpha metadata,
    /// which does not exist in this data-level port. Textures are assumed
    /// opaque; a texture-level transparency source is a render-crate concern.
    pub fn is_transparent(&self) -> bool {
        false
    }
}

#[derive(Debug, Clone, Default)]
pub struct TileSpec {
    pub layers: [TileLayer; MAX_TILE_LAYERS],
    pub rotation: TileRotation,
}

/// Client-side mesh asset for NDT_MESH nodes (upstream: scene::SMesh loaded by
/// the media system). Kept as plain vertex/index data so tests can stay
/// headless; the render crate turns it into GPU buffers.
#[derive(Debug, Clone, Default)]
pub struct MeshAsset {
    pub buffers: Vec<MeshAssetBuffer>,
}

#[derive(Debug, Clone, Default)]
pub struct MeshAssetBuffer {
    pub vertices: Vec<crate::mesh_collector::S3DVertex>,
    pub indices: Vec<u16>,
}

/// Port of NodeVisuals (upstream: src/client/node_visuals.h), reduced to what
/// mapblock mesh generation needs.
#[derive(Debug, Clone, Default)]
pub struct NodeVisuals {
    /// 0     1     2     3     4     5
    /// up    down  right left  back  front
    pub tiles: [TileSpec; 6],
    pub special_tiles: [TileSpec; CF_SPECIAL_COUNT],
    pub palette: Option<Vec<SColor>>,
    /// Loaded mesh for NDT_MESH (None = media not (yet) available).
    pub mesh: Option<MeshAsset>,
}

fn tile_spec_from_def(
    name: &str,
    backface_culling: bool,
    tileable_horizontal: bool,
    tileable_vertical: bool,
    has_color: bool,
    color: SColor,
    align_style_user_defined: bool,
    scale: u8,
) -> TileSpec {
    let mut layer = TileLayer {
        texture: name.to_owned(),
        material_flags: if backface_culling {
            MATERIAL_FLAG_BACKFACE_CULLING
        } else {
            0
        },
        color,
        has_color,
        world_aligned: tileable_horizontal && tileable_vertical,
        scale: if align_style_user_defined { scale } else { 0 },
    };
    // Upstream asserts scale != 0 when applying world-aligned UVs; use 1 as
    // the neutral value for non-scaled world-aligned tiles.
    if layer.world_aligned && layer.scale == 0 {
        layer.scale = 1;
    }
    if layer.texture.is_empty() {
        layer.material_flags |= MATERIAL_FLAG_EMPTY;
    }
    TileSpec {
        layers: [layer, TileLayer::default()],
        rotation: TileRotation::None,
    }
}

/// Builds the client visuals for one node definition. Mirrors the texture
/// selection logic of NodeVisuals::preUpdateTextures at the data level:
/// drawtype conversions applied upstream at load time
/// (NDT_ALLFACES_OPTIONAL -> NDT_ALLFACES, NDT_GLASSLIKE_FRAMED_OPTIONAL ->
/// NDT_GLASSLIKE_FRAMED) must be applied by the caller on ContentFeatures
/// before registration.
pub fn build_node_visuals(f: &ContentFeatures) -> NodeVisuals {
    let mut v = NodeVisuals::default();
    for i in 0..6 {
        let td = &f.tiledef[i];
        v.tiles[i] = tile_spec_from_def(
            &td.name,
            td.backface_culling,
            td.tileable_horizontal,
            td.tileable_vertical,
            td.has_color,
            td.color,
            matches!(td.align_style, AlignStyle::UserDefined),
            td.scale,
        );
    }
    for i in 0..CF_SPECIAL_COUNT {
        let td = &f.tiledef_special[i];
        v.special_tiles[i] = tile_spec_from_def(
            &td.name,
            td.backface_culling,
            td.tileable_horizontal,
            td.tileable_vertical,
            td.has_color,
            td.color,
            matches!(td.align_style, AlignStyle::UserDefined),
            td.scale,
        );
    }
    // The palette itself comes from the media/registry layer; the mesh
    // generator reads it through MeshMakeData::palettes (lookup by
    // ContentFeatures::palette_name).
    v
}

/// Port of NodeVisuals::getColor.
pub fn node_visuals_get_color(nv: &NodeVisuals, f: &ContentFeatures, param2: u8) -> SColor {
    if let Some(palette) = &nv.palette {
        if (param2 as usize) < palette.len() {
            return palette[param2 as usize];
        }
    }
    f.color
}

/// Port of getNodeTileN (upstream: src/client/mapblock_mesh.cpp).
pub fn get_tile_n(
    visuals: &NodeVisuals,
    f: &ContentFeatures,
    palettes: &HashMap<String, Vec<SColor>>,
    mn: &luanti_map::mapnode::MapNode,
    tileindex: u8,
    tile_ret: &mut TileSpec,
) {
    let idx = (tileindex as usize).min(5);
    *tile_ret = visuals.tiles[idx].clone();
    for layer in &mut tile_ret.layers {
        if layer.empty() {
            continue;
        }
        if !layer.has_color {
            layer.color = if let Some(palette) = &visuals.palette {
                palette[mn.get_param2() as usize]
            } else if let Some(palette) = palettes.get(&f.palette_name) {
                if (mn.get_param2() as usize) < palette.len() {
                    palette[mn.get_param2() as usize]
                } else {
                    f.color
                }
            } else {
                f.color
            };
        }
    }
}

/// Mapping of a facedir-rotated direction to (tile index, texture rotation).
/// Port of the dir_to_tile table in src/client/mapblock_mesh.cpp.
#[derive(Debug, Clone, Copy)]
pub struct DirToTile {
    pub tile: u8,
    pub rotation: TileRotation,
}

impl DirToTile {
    const fn d(tile: u8, rotation: TileRotation) -> Self {
        DirToTile { tile, rotation }
    }
}

use TileRotation::{None as R0, R180 as R2, R270 as R3, R90 as R1};

#[rustfmt::skip]
pub static DIR_TO_TILE: [[DirToTile; 8]; 24] = [
    //  0        +X      +Y      +Z      -Z      -Y      -X
    [DirToTile::d(0, R0), DirToTile::d(2, R0), DirToTile::d(0, R0), DirToTile::d(4, R0), DirToTile::d(0, R0), DirToTile::d(5, R0), DirToTile::d(1, R0), DirToTile::d(3, R0)], // rotate around y+ 0 - 3
    [DirToTile::d(0, R0), DirToTile::d(4, R0), DirToTile::d(0, R3), DirToTile::d(3, R0), DirToTile::d(0, R0), DirToTile::d(2, R0), DirToTile::d(1, R1), DirToTile::d(5, R0)],
    [DirToTile::d(0, R0), DirToTile::d(3, R0), DirToTile::d(0, R2), DirToTile::d(5, R0), DirToTile::d(0, R0), DirToTile::d(4, R0), DirToTile::d(1, R2), DirToTile::d(2, R0)],
    [DirToTile::d(0, R0), DirToTile::d(5, R0), DirToTile::d(0, R1), DirToTile::d(2, R0), DirToTile::d(0, R0), DirToTile::d(3, R0), DirToTile::d(1, R3), DirToTile::d(4, R0)],

    [DirToTile::d(0, R0), DirToTile::d(2, R3), DirToTile::d(5, R0), DirToTile::d(0, R2), DirToTile::d(0, R0), DirToTile::d(1, R0), DirToTile::d(4, R2), DirToTile::d(3, R1)], // rotate around z+ 4 - 7
    [DirToTile::d(0, R0), DirToTile::d(4, R3), DirToTile::d(2, R0), DirToTile::d(0, R1), DirToTile::d(0, R0), DirToTile::d(1, R1), DirToTile::d(3, R2), DirToTile::d(5, R1)],
    [DirToTile::d(0, R0), DirToTile::d(3, R3), DirToTile::d(4, R0), DirToTile::d(0, R0), DirToTile::d(0, R0), DirToTile::d(1, R2), DirToTile::d(5, R2), DirToTile::d(2, R1)],
    [DirToTile::d(0, R0), DirToTile::d(5, R3), DirToTile::d(3, R0), DirToTile::d(0, R3), DirToTile::d(0, R0), DirToTile::d(1, R3), DirToTile::d(2, R2), DirToTile::d(4, R1)],

    [DirToTile::d(0, R0), DirToTile::d(2, R1), DirToTile::d(4, R2), DirToTile::d(1, R2), DirToTile::d(0, R0), DirToTile::d(0, R0), DirToTile::d(5, R0), DirToTile::d(3, R3)], // rotate around z- 8 - 11
    [DirToTile::d(0, R0), DirToTile::d(4, R1), DirToTile::d(3, R2), DirToTile::d(1, R3), DirToTile::d(0, R0), DirToTile::d(0, R3), DirToTile::d(2, R0), DirToTile::d(5, R3)],
    [DirToTile::d(0, R0), DirToTile::d(3, R1), DirToTile::d(5, R2), DirToTile::d(1, R0), DirToTile::d(0, R0), DirToTile::d(0, R2), DirToTile::d(4, R0), DirToTile::d(2, R3)],
    [DirToTile::d(0, R0), DirToTile::d(5, R1), DirToTile::d(2, R2), DirToTile::d(1, R1), DirToTile::d(0, R0), DirToTile::d(0, R1), DirToTile::d(3, R0), DirToTile::d(4, R3)],

    [DirToTile::d(0, R0), DirToTile::d(0, R3), DirToTile::d(3, R3), DirToTile::d(4, R1), DirToTile::d(0, R0), DirToTile::d(5, R3), DirToTile::d(2, R3), DirToTile::d(1, R3)], // rotate around x+ 12 - 15
    [DirToTile::d(0, R0), DirToTile::d(0, R2), DirToTile::d(5, R3), DirToTile::d(3, R1), DirToTile::d(0, R0), DirToTile::d(2, R3), DirToTile::d(4, R3), DirToTile::d(1, R0)],
    [DirToTile::d(0, R0), DirToTile::d(0, R1), DirToTile::d(2, R3), DirToTile::d(5, R1), DirToTile::d(0, R0), DirToTile::d(4, R3), DirToTile::d(3, R3), DirToTile::d(1, R1)],
    [DirToTile::d(0, R0), DirToTile::d(0, R0), DirToTile::d(4, R3), DirToTile::d(2, R1), DirToTile::d(0, R0), DirToTile::d(3, R3), DirToTile::d(5, R3), DirToTile::d(1, R2)],

    [DirToTile::d(0, R0), DirToTile::d(1, R1), DirToTile::d(2, R1), DirToTile::d(4, R3), DirToTile::d(0, R0), DirToTile::d(5, R1), DirToTile::d(3, R1), DirToTile::d(0, R1)], // rotate around x- 16 - 19
    [DirToTile::d(0, R0), DirToTile::d(1, R2), DirToTile::d(4, R1), DirToTile::d(3, R3), DirToTile::d(0, R0), DirToTile::d(2, R1), DirToTile::d(5, R1), DirToTile::d(0, R0)],
    [DirToTile::d(0, R0), DirToTile::d(1, R3), DirToTile::d(3, R1), DirToTile::d(5, R3), DirToTile::d(0, R0), DirToTile::d(4, R1), DirToTile::d(2, R1), DirToTile::d(0, R3)],
    [DirToTile::d(0, R0), DirToTile::d(1, R0), DirToTile::d(5, R1), DirToTile::d(2, R3), DirToTile::d(0, R0), DirToTile::d(3, R1), DirToTile::d(4, R1), DirToTile::d(0, R2)],

    [DirToTile::d(0, R0), DirToTile::d(3, R2), DirToTile::d(1, R2), DirToTile::d(4, R2), DirToTile::d(0, R0), DirToTile::d(5, R2), DirToTile::d(0, R2), DirToTile::d(2, R2)], // rotate around y- 20 - 23
    [DirToTile::d(0, R0), DirToTile::d(5, R2), DirToTile::d(1, R3), DirToTile::d(3, R2), DirToTile::d(0, R0), DirToTile::d(2, R2), DirToTile::d(0, R1), DirToTile::d(4, R2)],
    [DirToTile::d(0, R0), DirToTile::d(2, R2), DirToTile::d(1, R0), DirToTile::d(5, R2), DirToTile::d(0, R0), DirToTile::d(4, R2), DirToTile::d(0, R0), DirToTile::d(3, R2)],
    [DirToTile::d(0, R0), DirToTile::d(4, R2), DirToTile::d(1, R1), DirToTile::d(2, R2), DirToTile::d(0, R0), DirToTile::d(3, R2), DirToTile::d(0, R3), DirToTile::d(5, R2)],
];

/// Port of getNodeTile: resolves the tile of the face pointing along `dir`,
/// applying facedir rotation for things like chests.
#[allow(clippy::too_many_arguments)]
pub fn get_tile(
    visuals: &NodeVisuals,
    f: &ContentFeatures,
    palettes: &HashMap<String, Vec<SColor>>,
    mn: &luanti_map::mapnode::MapNode,
    nodemgr: &NodeDefManager,
    dir: luanti_map::irr_math::V3s16,
    tile_ret: &mut TileSpec,
) {
    debug_assert!(dir.x * dir.x + dir.y * dir.y + dir.z * dir.z <= 1);
    // 0 = (0,0,0); 1 = (1,0,0); 2 = (0,1,0); 3 = (0,0,1); 4 = invalid;
    // 5 = (0,0,-1); 6 = (0,-1,0); 7 = (-1,0,0)
    let dir_i = ((dir.x + 2 * dir.y + 3 * dir.z) & 7) as usize;
    let facedir = mn.get_face_dir(nodemgr, true) as usize % 24;
    let entry = DIR_TO_TILE[facedir][dir_i];
    get_tile_n(visuals, f, palettes, mn, entry.tile, tile_ret);
    tile_ret.rotation = entry.rotation;
}
