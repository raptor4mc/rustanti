// Port of src/client/content_mapblock.cpp (MapblockMeshGenerator): mapblock
// -> mesh vertex/index buffer generation, driven by the real NodeDefManager.
//
// Fidelity notes (deliberate divergences):
// * Smooth lighting is NOT ported yet (later slice). All code paths branch on
//   MeshMakeData::smooth_lighting, which must stay false; the plain-lighting
//   path is complete.
// * Waving liquids/water reflections are data-driven flags and default off;
//   the flag plumbing is kept so enabling the flags behaves like upstream.
// * NDT_MESH needs a loaded MeshAsset (upstream: scene::SMesh from the media
//   layer). Nodes without a media-provided mesh are skipped, matching
//   upstream's "missing mesh" warning path.
// * NDT_ALLFACES_OPTIONAL / NDT_GLASSLIKE_FRAMED_OPTIONAL must be converted
//   to their concrete drawtypes at visual-build time (upstream does this in
//   NodeVisuals texture setup); drawNode treats them as unknown.
//
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2010-2013 celeron55, Perttu Ahola <celeron55@gmail.com>

use std::collections::HashMap;

use luanti_map::irr_math::{Aabb3f, SColor, V2f, V3f, V3s16};
use luanti_map::mapnode::{ContentT, MapNode, CONTENT_AIR, CONTENT_IGNORE, LIQUID_LEVEL_MASK, LIQUID_LEVEL_MAX};
use luanti_map::nodedef::{
    AlphaMode as ALPHAMODE, NodeBoxType, NodeDefManager, CPT2_4DIR,
    CPT2_COLORED_4DIR, CPT2_COLORED_DEGROTATE, CPT2_COLORED_FACEDIR, CPT2_COLORED_WALLMOUNTED,
    CPT2_DEGROTATE, CPT2_FACEDIR, CPT2_GLASSLIKE_LIQUID_LEVEL, CPT2_LEVELED, CPT2_MESHOPTIONS,
    CPT2_WALLMOUNTED, CF_SPECIAL_COUNT, NDT_AIRLIKE, NDT_ALLFACES, NDT_FENCELIKE,
    NDT_FIRELIKE, NDT_FLOWINGLIQUID, NDT_GLASSLIKE, NDT_GLASSLIKE_FRAMED, NDT_LIQUID, NDT_MESH,
    NDT_NODEBOX, NDT_NORMAL, NDT_PLANTLIKE, NDT_PLANTLIKE_ROOTED, NDT_RAILLIKE, NDT_SIGNLIKE,
    NDT_TORCHLIKE,
};
use luanti_util::noise::PseudoRandom;

use crate::lighting::{apply_faces_shading, encode_light, get_face_light, get_interior_light, LightPair};
use crate::mesh_collector::{MeshCollector, S3DVertex};
use crate::meshgen_data::{node_origin, MeshMakeData};
use crate::tile::{
    build_node_visuals, get_tile, get_tile_n, node_visuals_get_color, MeshAsset, NodeVisuals,
    TileSpec, MATERIAL_FLAG_BACKFACE_CULLING, MATERIAL_FLAG_CRACK,
};

/// DATA_MARGIN (upstream content_mapblock.h): the input node source must
/// contain extra nodes in every direction, because generate() reads
/// neighboring nodes.
pub const DATA_MARGIN: i16 = 1;

// Node edge count (for glasslike-framed)
const FRAMED_EDGE_COUNT: usize = 12;
// Node neighbor count, including edge-connected, but not vertex-connected
// (for glasslike-framed). Corresponding offsets are listed in G_26DIRS.
const FRAMED_NEIGHBOR_COUNT: usize = 18;

const BS: f32 = luanti_map::nodedef::BS;

// Direction of solid node tiles
const TILE_DIRS: [V3s16; 6] = [
    V3s16::new(0, 1, 0),
    V3s16::new(0, -1, 0),
    V3s16::new(1, 0, 0),
    V3s16::new(-1, 0, 0),
    V3s16::new(0, 0, 1),
    V3s16::new(0, 0, -1),
];

// we have this order for some reason...
const NODEBOX_CONNECTION_DIRS: [V3s16; 6] = [
    V3s16::new(0, 1, 0),  // top
    V3s16::new(0, -1, 0), // bottom
    V3s16::new(0, 0, -1), // front
    V3s16::new(-1, 0, 0), // left
    V3s16::new(0, 0, 1),  // back
    V3s16::new(1, 0, 0),  // right
];

// Standard index set to make a quad on 4 vertices
pub const QUAD_INDICES_02: [u16; 6] = [0, 1, 2, 2, 3, 0];
pub const QUAD_INDICES_13: [u16; 6] = [0, 1, 3, 3, 1, 2];

// NDT_solidness / NDT_visual_solidness (upstream src/client/node_visuals.h)
pub fn ndt_solidness(drawtype: luanti_map::nodedef::NodeDrawType) -> u8 {
    match drawtype {
        NDT_NORMAL => 2,
        NDT_LIQUID => 1,
        NDT_PLANTLIKE_ROOTED => 2,
        _ => 0,
    }
}

pub fn ndt_visual_solidness(drawtype: luanti_map::nodedef::NodeDrawType) -> u8 {
    match drawtype {
        NDT_GLASSLIKE | NDT_ALLFACES | NDT_GLASSLIKE_FRAMED => 1,
        _ => 0,
    }
}

// Plantlike styles / MO bits (upstream nodedef.h)
pub const MO_MASK_STYLE: u8 = 0x07;
pub const MO_BIT_RANDOM_OFFSET: u8 = 0x08;
pub const MO_BIT_SCALE_SQRT2: u8 = 0x10;
pub const MO_BIT_RANDOM_OFFSET_Y: u8 = 0x20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlantlikeStyle {
    Cross,
    Cross2,
    Star,
    Hash,
    Hash2,
}

fn plant_style(v: u8) -> PlantlikeStyle {
    match v {
        1 => PlantlikeStyle::Cross2,
        2 => PlantlikeStyle::Star,
        3 => PlantlikeStyle::Hash,
        4 => PlantlikeStyle::Hash2,
        _ => PlantlikeStyle::Cross,
    }
}

pub const RAILLIKE_GROUPNAME: &str = "connect_to_raillike";

#[derive(Debug, Clone, Copy, Default)]
struct CurNode {
    p: V3s16,    // relative to blockpos_nodes
    origin: V3f, // p in BS space
    n: MapNode,
    lcolor: SColor, // plain lighting color
}

#[derive(Debug, Clone, Copy, Default)]
struct NeighborData {
    content: ContentT,
    level: f32,
    is_same_liquid: bool,
    top_is_same_liquid: bool,
}

#[derive(Debug, Clone, Default)]
struct LiquidData {
    c_flowing: ContentT,
    c_source: ContentT,
    top_is_same_liquid: bool,
    draw_bottom: bool,
    color_top: SColor,
    neighbors: [[NeighborData; 3]; 3],
    corner_levels: [[f32; 2]; 2],
    tile_top: TileSpec,
    tile: TileSpec,
}

#[derive(Debug, Clone, Copy, Default)]
struct PlantData {
    draw_style: u8,
    offset: V3f,
    scale: f32,
    rotate_degree: f32,
    random_offset_y: bool,
    face_num: i32,
    plant_height: f32,
}

#[derive(Debug, Clone, Copy, Default)]
struct RailData {
    raillike_group: i32,
}

/// Port of MapblockMeshGenerator.
pub struct MapblockMeshGenerator<'a> {
    data: &'a MeshMakeData<'a>,
    collector: &'a mut MeshCollector,
    nodedef: &'a NodeDefManager,
    blockpos_nodes: V3s16,
    visuals: HashMap<ContentT, NodeVisuals>,
    cur_node: CurNode,
    cur_liquid: LiquidData,
    cur_plant: PlantData,
    cur_rail: RailData,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum QuadDiagonal {
    Diag02,
    Diag13,
}

impl<'a> MapblockMeshGenerator<'a> {
    pub fn new(data: &'a MeshMakeData<'a>, collector: &'a mut MeshCollector) -> Self {
        let blockpos_nodes = V3s16::new(
            data.blockpos.x * luanti_util::numeric::MAP_BLOCKSIZE,
            data.blockpos.y * luanti_util::numeric::MAP_BLOCKSIZE,
            data.blockpos.z * luanti_util::numeric::MAP_BLOCKSIZE,
        );
        MapblockMeshGenerator {
            data,
            collector,
            nodedef: data.nodedef,
            blockpos_nodes,
            visuals: HashMap::new(),
            cur_node: CurNode::default(),
            cur_liquid: LiquidData::default(),
            cur_plant: PlantData::default(),
            cur_rail: RailData::default(),
        }
    }

    fn get_node(&self, p: V3s16) -> MapNode {
        self.data.source.get_node(p)
    }

    /// Cached NodeVisuals per content (upstream: f.visuals).
    fn visuals_of(&mut self, c: ContentT) -> NodeVisuals {
        if let Some(nv) = self.visuals.get(&c) {
            return nv.clone();
        }
        let f = self.nodedef.get(c);
        let nv = build_node_visuals(f);
        self.visuals.insert(c, nv.clone());
        nv
    }

    // ---- tiles ---------------------------------------------------------

    /// Port of useTile.
    fn use_tile(
        &mut self,
        tile_ret: &mut TileSpec,
        index: u8,
        set_flags: u32,
        reset_flags: u32,
        special: bool,
    ) {
        if special {
            self.get_special_tile(index, tile_ret, false);
        } else {
            self.get_tile_index(index, tile_ret);
        }
        for layer in &mut tile_ret.layers {
            layer.material_flags |= set_flags;
            layer.material_flags &= !reset_flags;
        }
    }

    /// Returns a tile, ready for use, non-rotated.
    fn get_tile_index(&mut self, index: u8, tile_ret: &mut TileSpec) {
        let c = self.cur_node.n.get_content();
        let nv = self.visuals_of(c);
        let f = self.nodedef.get(c).clone();
        let n = self.cur_node.n;
        get_tile_n(&nv, &f, &self.data.palettes, &n, index, tile_ret);
        self.apply_crack_if_needed(tile_ret);
    }

    /// Returns a tile, ready for use, rotated according to the node facedir.
    fn get_tile_dir(&mut self, direction: V3s16, tile_ret: &mut TileSpec) {
        let c = self.cur_node.n.get_content();
        let nv = self.visuals_of(c);
        let f = self.nodedef.get(c).clone();
        let n = self.cur_node.n;
        get_tile(&nv, &f, &self.data.palettes, &n, self.nodedef, direction, tile_ret);
        self.apply_crack_if_needed(tile_ret);
    }

    fn apply_crack_if_needed(&self, tile_ret: &mut TileSpec) {
        if let Some(crack) = self.data.crack_pos_relative {
            if crack == self.cur_node.p {
                for layer in &mut tile_ret.layers {
                    layer.material_flags |= MATERIAL_FLAG_CRACK;
                }
            }
        }
    }

    /// Returns a special tile, ready for use, non-rotated.
    fn get_special_tile(&mut self, index: u8, tile_ret: &mut TileSpec, apply_crack: bool) {
        let c = self.cur_node.n.get_content();
        let f = self.nodedef.get(c).clone();
        let nv = self.visuals_of(c);
        let idx = (index as usize).min(CF_SPECIAL_COUNT - 1);
        *tile_ret = nv.special_tiles[idx].clone();
        let param2 = self.cur_node.n.get_param2();
        for layer in &mut tile_ret.layers {
            if layer.empty() {
                continue;
            }
            if !layer.has_color {
                layer.color = node_visuals_get_color(&nv, &f, param2);
            }
            if apply_crack {
                layer.material_flags |= MATERIAL_FLAG_CRACK;
            }
        }
    }

    // ---- quads / cuboids ----------------------------------------------

    /// Port of drawQuad.
    fn draw_quad(&mut self, tile: &TileSpec, coords: &[V3f; 4], normal: V3s16, vertical_tiling: f32) {
        let tcoords = [
            V2f::new(0.0, 0.0),
            V2f::new(1.0, 0.0),
            V2f::new(1.0, vertical_tiling),
            V2f::new(0.0, vertical_tiling),
        ];
        let f = self.nodedef.get(self.cur_node.n.get_content());
        let shade_face = f.light_source == 0 && normal != V3s16::new(0, 0, 0);
        let normal2 = V3f::from(V3s16::new(normal.x, normal.y, normal.z));
        let lcolor = self.cur_node.lcolor;
        let origin = self.cur_node.origin;
        let mut vertices = [S3DVertex::default(); 4];
        for j in 0..4 {
            let mut color = lcolor;
            if shade_face {
                apply_faces_shading(&mut color, normal2);
            }
            vertices[j] = S3DVertex::new(coords[j] + origin, normal2, color, tcoords[j]);
        }
        self.append_tile(tile, &vertices, &QUAD_INDICES_02);
    }

    fn append_tile(&mut self, tile: &TileSpec, vertices: &[S3DVertex], indices: &[u16]) {
        for (layernum, layer) in tile.layers.iter().enumerate() {
            if layer.empty() {
                continue;
            }
            self.collector.append(layer, vertices, indices, layernum);
        }
    }

    /// Port of setupCuboidVertices.
    fn setup_cuboid_vertices(box_: &Aabb3f, txc: Option<&[f32; 24]>) -> [S3DVertex; 24] {
        let min = box_.min_edge;
        let max = box_.max_edge;

        // Texture coords are [0,1] if not specified otherwise
        let uniform_txc: [f32; 24] = std::array::from_fn(|i| if i % 4 < 2 { 0.0 } else { 1.0 });
        let txc = txc.unwrap_or(&uniform_txc);

        let v = |x: f32, y: f32, z: f32, nx: f32, ny: f32, nz: f32, u: f32, vv: f32| {
            S3DVertex::new(
                V3f::new(x, y, z),
                V3f::new(nx, ny, nz),
                SColor::argb(0, 0, 0, 0),
                V2f::new(u, vv),
            )
        };
        [
            // top
            v(min.x, max.y, max.z, 0.0, 1.0, 0.0, txc[0], txc[1]),
            v(max.x, max.y, max.z, 0.0, 1.0, 0.0, txc[2], txc[1]),
            v(max.x, max.y, min.z, 0.0, 1.0, 0.0, txc[2], txc[3]),
            v(min.x, max.y, min.z, 0.0, 1.0, 0.0, txc[0], txc[3]),
            // bottom
            v(min.x, min.y, min.z, 0.0, -1.0, 0.0, txc[4], txc[5]),
            v(max.x, min.y, min.z, 0.0, -1.0, 0.0, txc[6], txc[5]),
            v(max.x, min.y, max.z, 0.0, -1.0, 0.0, txc[6], txc[7]),
            v(min.x, min.y, max.z, 0.0, -1.0, 0.0, txc[4], txc[7]),
            // right
            v(max.x, max.y, min.z, 1.0, 0.0, 0.0, txc[8], txc[9]),
            v(max.x, max.y, max.z, 1.0, 0.0, 0.0, txc[10], txc[9]),
            v(max.x, min.y, max.z, 1.0, 0.0, 0.0, txc[10], txc[11]),
            v(max.x, min.y, min.z, 1.0, 0.0, 0.0, txc[8], txc[11]),
            // left
            v(min.x, max.y, max.z, -1.0, 0.0, 0.0, txc[12], txc[13]),
            v(min.x, max.y, min.z, -1.0, 0.0, 0.0, txc[14], txc[13]),
            v(min.x, min.y, min.z, -1.0, 0.0, 0.0, txc[14], txc[15]),
            v(min.x, min.y, max.z, -1.0, 0.0, 0.0, txc[12], txc[15]),
            // back
            v(max.x, max.y, max.z, 0.0, 0.0, 1.0, txc[16], txc[17]),
            v(min.x, max.y, max.z, 0.0, 0.0, 1.0, txc[18], txc[17]),
            v(min.x, min.y, max.z, 0.0, 0.0, 1.0, txc[18], txc[19]),
            v(max.x, min.y, max.z, 0.0, 0.0, 1.0, txc[16], txc[19]),
            // front
            v(min.x, max.y, min.z, 0.0, 0.0, -1.0, txc[20], txc[21]),
            v(max.x, max.y, min.z, 0.0, 0.0, -1.0, txc[22], txc[21]),
            v(max.x, min.y, min.z, 0.0, 0.0, -1.0, txc[22], txc[23]),
            v(min.x, min.y, min.z, 0.0, 0.0, -1.0, txc[20], txc[23]),
        ]
    }

    /// Port of applyTileUV.
    fn apply_tile_uv(
        tcoords: V2f,
        face: usize,
        layer: &crate::tile::TileLayer,
        rotation: crate::tile::TileRotation,
        alignment: V3s16,
    ) -> V2f {
        use crate::tile::TileRotation::{None, R180, R270, R90};
        let mut tcoords = tcoords;
        if !layer.world_aligned {
            // World-aligned layers ignore node rotation
            match rotation {
                None => {}
                R90 => tcoords = V2f::new(1.0 - tcoords.y, tcoords.x),
                R180 => tcoords = V2f::new(1.0 - tcoords.x, 1.0 - tcoords.y),
                R270 => tcoords = V2f::new(tcoords.y, 1.0 - tcoords.x),
            }
        } else {
            // Maps uv dimension of every face to world dimension xyz
            const COORD_DIM: [usize; 12] = [
                0, 2, // up
                0, 2, // down
                2, 1, // right
                2, 1, // left
                0, 1, // back
                0, 1, // front
            ];

            let scale = layer.scale.max(1) as i16;
            let scale_factor = 1.0f32 / scale as f32;

            let coord = |i: usize| -> i16 {
                match i {
                    0 => alignment.x,
                    1 => alignment.y,
                    _ => alignment.z,
                }
            };
            let mut x = coord(COORD_DIM[face * 2]) % scale;
            let mut y = coord(COORD_DIM[face * 2 + 1]) % scale;

            // Faces grow in different directions
            if face != 1 {
                y = tcoords.y as i16 + ((scale - 1) - y);
            } else {
                y += tcoords.y as i16;
            }
            if face == 3 || face == 4 {
                x = tcoords.x as i16 + ((scale - 1) - x);
            } else {
                x += tcoords.x as i16;
            }

            tcoords = V2f::new(x as f32 * scale_factor, y as f32 * scale_factor);
        }

        tcoords
    }

    /// Port of drawCuboid. `face_lighter` is called for each drawn face to
    /// set vertex colors and choose the split diagonal.
    fn draw_cuboid(
        &mut self,
        box_: Aabb3f,
        tiles: &[TileSpec],
        tilecount: usize,
        txc: Option<&[f32; 24]>,
        mask: u8,
        face_lighter: &mut dyn FnMut(usize, &mut [S3DVertex]) -> QuadDiagonal,
    ) {
        debug_assert!((1..=6).contains(&tilecount));
        let mut vertices = Self::setup_cuboid_vertices(&box_, txc);
        let alignment = self.cur_node.p;

        for face in 0..6usize {
            if mask & (1u8 << face) != 0 {
                continue;
            }

            let tile = tiles[face.min(tilecount - 1)].clone();
            let diagonal = face_lighter(face, &mut vertices[4 * face..4 * face + 4]);
            let indices = if diagonal == QuadDiagonal::Diag13 {
                &QUAD_INDICES_13
            } else {
                &QUAD_INDICES_02
            };
            let mut original_uv = [V2f::new(0.0, 0.0); 4];
            for j in 0..4 {
                original_uv[j] = vertices[4 * face + j].tcoords;
            }

            for (layernum, layer) in tile.layers.iter().enumerate() {
                if layer.empty() {
                    continue;
                }
                let mut face_vertices: [S3DVertex; 4] =
                    std::array::from_fn(|j| vertices[4 * face + j]);
                for j in 0..4 {
                    face_vertices[j].tcoords = Self::apply_tile_uv(
                        original_uv[j],
                        face,
                        layer,
                        tile.rotation,
                        alignment,
                    );
                }
                self.collector.append(layer, &face_vertices, indices, layernum);
            }
        }
    }

    /// Port of drawAutoLightedCuboid (plain-lighting path).
    fn draw_auto_lighted_cuboid(
        &mut self,
        mut box_: Aabb3f,
        tiles: &[TileSpec],
        tile_count: usize,
        txc: Option<&[f32; 24]>,
        mask: u8,
    ) {
        let f = self.nodedef.get(self.cur_node.n.get_content()).clone();
        let scale = (f.visual_scale - 1.0).abs() > 1e-3;
        if scale {
            box_.min_edge = box_.min_edge * f.visual_scale;
            box_.max_edge = box_.max_edge * f.visual_scale;
        }
        box_.min_edge = box_.min_edge + self.cur_node.origin;
        box_.max_edge = box_.max_edge + self.cur_node.origin;
        let lcolor = self.cur_node.lcolor;
        let is_light_source = f.light_source != 0;
        self.draw_cuboid(box_, tiles, tile_count, txc, mask, &mut |_face, face_vertices| {
            let mut color = lcolor;
            if !is_light_source {
                apply_faces_shading(&mut color, face_vertices[0].normal);
            }
            for vertex in face_vertices.iter_mut() {
                vertex.color = color;
            }
            QuadDiagonal::Diag02
        });
    }

    /// Port of generateCuboidTextureCoords.
    fn generate_cuboid_texture_coords(box_: &Aabb3f) -> [f32; 24] {
        // Generate texture coords which are aligned to coords of a solid nodes
        let tx1 = (box_.min_edge.x / BS) + 0.5;
        let ty1 = (box_.min_edge.y / BS) + 0.5;
        let tz1 = (box_.min_edge.z / BS) + 0.5;
        let tx2 = (box_.max_edge.x / BS) + 0.5;
        let ty2 = (box_.max_edge.y / BS) + 0.5;
        let tz2 = (box_.max_edge.z / BS) + 0.5;
        [
            tx1, 1.0 - tz2, tx2, 1.0 - tz1, // up
            tx1, tz1, tx2, tz2,                         // down
            tz1, 1.0 - ty2, tz2, 1.0 - ty1,             // right
            1.0 - tz2, 1.0 - ty2, 1.0 - tz1, 1.0 - ty1, // left
            1.0 - tx2, 1.0 - ty2, 1.0 - tx1, 1.0 - ty1, // back
            tx1, 1.0 - ty2, tx2, 1.0 - ty1,             // front
        ]
    }

    // ---- solid / liquid ------------------------------------------------

    /// Port of drawSolidNode<LIQUID> (plain lighting).
    fn draw_solid_node<const LIQUID: bool>(&mut self) {
        let mut faces: u8 = 0; // k-th bit will be set if k-th face is to be drawn.
        let mut tiles: [TileSpec; 6] = Default::default();
        let mut lights: [LightPair; 6] = Default::default();
        let n1 = self.cur_node.n.get_content();
        let p1 = self.blockpos_nodes + self.cur_node.p;

        for face in 0..6usize {
            let p2 = p1 + TILE_DIRS[face];
            let neighbor = self.get_node(p2);
            let n2 = neighbor.get_content();
            if n2 == n1 {
                continue;
            }
            if n2 == CONTENT_IGNORE {
                continue;
            }
            let mut backface_culling = !LIQUID;
            if n2 != CONTENT_AIR {
                let f2 = self.nodedef.get(n2).clone();
                if ndt_solidness(f2.drawtype) == 2 {
                    continue;
                }
                if LIQUID {
                    let f1 = self.nodedef.get(n1).clone();
                    if f1.same_liquid_render(&f2) {
                        continue;
                    }
                    backface_culling =
                        ndt_solidness(f2.drawtype) != 0 || ndt_visual_solidness(f2.drawtype) != 0;
                }
            }
            faces |= 1 << face;
            self.get_tile_dir(TILE_DIRS[face], &mut tiles[face]);
            for layer in &mut tiles[face].layers {
                if backface_culling {
                    layer.material_flags |= MATERIAL_FLAG_BACKFACE_CULLING;
                }
            }
            if !self.data.smooth_lighting {
                lights[face] = get_face_light(&self.cur_node.n, &neighbor, self.nodedef);
            }
        }
        if faces == 0 {
            return;
        }
        // k-th bit is set if k-th face is to be *omitted*
        let mask = faces ^ 0b0011_1111;
        let mut box_ = Aabb3f::new(
            V3f::new(-0.5 * BS, -0.5 * BS, -0.5 * BS),
            V3f::new(0.5 * BS, 0.5 * BS, 0.5 * BS),
        );
        box_.min_edge = box_.min_edge + self.cur_node.origin;
        box_.max_edge = box_.max_edge + self.cur_node.origin;
        let f_light_source = self.nodedef.get(n1).light_source;
        self.draw_cuboid(box_, &tiles, 6, None, mask, &mut |face, face_vertices| {
            let mut color = encode_light(lights[face], f_light_source);
            if f_light_source == 0 {
                apply_faces_shading(&mut color, face_vertices[0].normal);
            }
            for vertex in face_vertices.iter_mut() {
                vertex.color = color;
            }
            QuadDiagonal::Diag02
        });
    }

    /// Port of getNodeBoxMask.
    fn get_node_box_mask(&self, box_: &Aabb3f, solid_neighbors: u8, sametype_neighbors: u8) -> u8 {
        let node_boundary = 0.5 * BS;

        // For an oversized nodebox, return immediately
        if box_.max_edge.x > node_boundary
            || box_.min_edge.x < -node_boundary
            || box_.max_edge.y > node_boundary
            || box_.min_edge.y < -node_boundary
            || box_.max_edge.z > node_boundary
            || box_.min_edge.z < -node_boundary
        {
            return 0;
        }

        // We can skip faces at node boundary if the matching neighbor is solid
        let solid_mask = (if box_.max_edge.y == node_boundary { 1 } else { 0 })
            | (if box_.min_edge.y == -node_boundary { 2 } else { 0 })
            | (if box_.max_edge.x == node_boundary { 4 } else { 0 })
            | (if box_.min_edge.x == -node_boundary { 8 } else { 0 })
            | (if box_.max_edge.z == node_boundary { 16 } else { 0 })
            | (if box_.min_edge.z == -node_boundary { 32 } else { 0 });

        let mut sametype_mask = 0u8;
        let f = self.nodedef.get(self.cur_node.n.get_content());
        if f.alpha == ALPHAMODE::Opaque {
            // In opaque nodeboxes, faces on opposite sides can cancel
            // each other out if there is a matching neighbor of the same type
            sametype_mask = (if solid_mask & 3 == 3 { 3 } else { 0 })
                | (if solid_mask & 12 == 12 { 12 } else { 0 })
                | (if solid_mask & 48 == 48 { 48 } else { 0 });
        }

        // Combine masks with actual neighbors to get the faces to be skipped
        (solid_mask & solid_neighbors) | (sametype_mask & sametype_neighbors)
    }

    /// Port of prepareLiquidNodeDrawing.
    fn prepare_liquid_node_drawing(&mut self) {
        let mut tile_top = TileSpec::default();
        self.get_special_tile(0, &mut tile_top, false);
        let mut tile_side = TileSpec::default();
        self.get_special_tile(1, &mut tile_side, false);
        self.cur_liquid.tile_top = tile_top;
        self.cur_liquid.tile = tile_side;

        let c = self.cur_node.n.get_content();
        let f = self.nodedef.get(c).clone();
        self.cur_liquid.c_flowing = f.liquid_alternative_flowing_id;
        self.cur_liquid.c_source = f.liquid_alternative_source_id;

        let ntop = self.get_node(self.blockpos_nodes + self.cur_node.p + V3s16::new(0, 1, 0));
        let nbottom = self.get_node(self.blockpos_nodes + self.cur_node.p + V3s16::new(0, -1, 0));
        self.cur_liquid.top_is_same_liquid = ntop.get_content() == self.cur_liquid.c_flowing
            || ntop.get_content() == self.cur_liquid.c_source;
        self.cur_liquid.draw_bottom = nbottom.get_content() != self.cur_liquid.c_flowing
            && nbottom.get_content() != self.cur_liquid.c_source;
        if self.cur_liquid.draw_bottom {
            let f2 = self.nodedef.get(nbottom.get_content()).clone();
            if ndt_solidness(f2.drawtype) > 1 {
                self.cur_liquid.draw_bottom = false;
            }
        }

        if self.data.smooth_lighting {
            return; // don't need to pre-compute anything in this case
        }

        let mut light = get_interior_light(&self.cur_node.n, 0, self.nodedef);
        if f.light_source != 0 {
            // If this liquid emits light and doesn't contain light, draw
            // it at what it emits, for an increased effect
            let lut = luanti_map::light::LightLut::default();
            let e = lut.decode_light(f.light_source);
            light = LightPair::new(e.max(light.light_day), e.max(light.light_night));
        } else if self.nodedef.get_lighting_flags(ntop.get_content()).has_light {
            // Otherwise, use the light of the node on top if possible
            light = get_interior_light(&ntop, 0, self.nodedef);
        }

        self.cur_liquid.color_top = encode_light(light, f.light_source);
        self.cur_node.lcolor = encode_light(light, f.light_source);
    }

    /// Port of getLiquidNeighborhood.
    fn get_liquid_neighborhood(&mut self) {
        let f = self.nodedef.get(self.cur_liquid.c_flowing).clone();
        let range = f.liquid_range.clamp(1, 8);

        for w in -1..=1i16 {
            for u in -1..=1i16 {
                let mut neighbor = NeighborData {
                    content: CONTENT_IGNORE,
                    level: -0.5,
                    is_same_liquid: false,
                    top_is_same_liquid: false,
                };
                let mut p2 = self.cur_node.p + V3s16::new(u, 0, w);
                let mut n2 = self.get_node(self.blockpos_nodes + p2);
                neighbor.content = n2.get_content();

                if neighbor.content == CONTENT_IGNORE {
                    self.cur_liquid.neighbors[(w + 1) as usize][(u + 1) as usize] = neighbor;
                    continue;
                }

                if neighbor.content == self.cur_liquid.c_source {
                    neighbor.is_same_liquid = true;
                    neighbor.level = 0.5;
                } else if neighbor.content == self.cur_liquid.c_flowing {
                    neighbor.is_same_liquid = true;
                    let mut liquid_level = n2.get_param2() & LIQUID_LEVEL_MASK;
                    if liquid_level <= LIQUID_LEVEL_MAX + 1 - range {
                        liquid_level = 0;
                    } else {
                        liquid_level -= LIQUID_LEVEL_MAX + 1 - range;
                    }
                    neighbor.level = -0.5 + (liquid_level as f32 + 0.5) / range as f32;
                }

                // Check node above neighbor.
                p2 += V3s16::new(0, 1, 0);
                n2 = self.get_node(self.blockpos_nodes + p2);
                let n2c = n2.get_content();
                if n2c == self.cur_liquid.c_source || n2c == self.cur_liquid.c_flowing {
                    neighbor.top_is_same_liquid = true;
                }
                self.cur_liquid.neighbors[(w + 1) as usize][(u + 1) as usize] = neighbor;
            }
        }
    }

    /// Port of calculateCornerLevels.
    fn calculate_corner_levels(&mut self) {
        for k in 0..2usize {
            for i in 0..2usize {
                self.cur_liquid.corner_levels[k][i] = self.get_corner_level(i, k);
            }
        }
    }

    /// Port of getCornerLevel.
    fn get_corner_level(&self, i: usize, k: usize) -> f32 {
        let mut sum = 0.0f32;
        let mut count = 0i32;
        let mut air_count = 0i32;
        for dk in 0..2usize {
            for di in 0..2usize {
                let neighbor_data = self.cur_liquid.neighbors[k + dk][i + di];
                let content = neighbor_data.content;

                // If top is liquid, draw starting from top of node
                if neighbor_data.top_is_same_liquid {
                    return 0.5;
                }

                // Source always has the full height
                if content == self.cur_liquid.c_source {
                    return 0.5;
                }

                // Flowing liquid has level information
                if content == self.cur_liquid.c_flowing {
                    sum += neighbor_data.level;
                    count += 1;
                } else if content == CONTENT_AIR {
                    air_count += 1;
                }
            }
        }
        if air_count >= 2 {
            return -0.5 + 0.2 / BS;
        }
        if count > 0 {
            return sum / count as f32;
        }
        0.0
    }

    /// Port of drawLiquidSides.
    fn draw_liquid_sides(&mut self) {
        const LIQUID_BASE_FACES: [(V3s16, [V3s16; 2]); 4] = [
            (V3s16::new(1, 0, 0), [V3s16::new(1, 0, 1), V3s16::new(1, 0, 0)]),
            (V3s16::new(-1, 0, 0), [V3s16::new(0, 0, 0), V3s16::new(0, 0, 1)]),
            (V3s16::new(0, 0, 1), [V3s16::new(0, 0, 1), V3s16::new(1, 0, 1)]),
            (V3s16::new(0, 0, -1), [V3s16::new(1, 0, 0), V3s16::new(0, 0, 0)]),
        ];
        const LIQUID_BASE_VERTICES: [(usize, usize); 4] = [(0, 1), (1, 1), (1, 0), (0, 0)];

        for (dir, base_ps) in LIQUID_BASE_FACES {
            let neighbor = self.cur_liquid.neighbors[(dir.z + 1) as usize][(dir.x + 1) as usize];

            // No face between nodes of the same liquid, unless there is node
            // at the top to which it should be connected. Again, unless the
            // face there would be inside the liquid
            if neighbor.is_same_liquid {
                if !self.cur_liquid.top_is_same_liquid {
                    continue;
                }
                if neighbor.top_is_same_liquid {
                    continue;
                }
            }

            let neighbor_features = self.nodedef.get(neighbor.content).clone();
            // Don't draw face if neighbor is blocking the view
            if ndt_solidness(neighbor_features.drawtype) == 2 {
                continue;
            }

            let mut vertices = [S3DVertex::default(); 4];
            for (j, &(vertex_u, vertex_v)) in LIQUID_BASE_VERTICES.iter().enumerate() {
                let base = base_ps[vertex_u];
                let mut v = vertex_v as f32;

                let mut pos = V3f::new(0.0, 0.0, 0.0);
                pos.x = (base.x as f32 - 0.5) * BS;
                pos.z = (base.z as f32 - 0.5) * BS;
                if vertex_v == 1 {
                    pos.y = if neighbor.is_same_liquid {
                        self.cur_liquid.corner_levels[base.z as usize][base.x as usize] * BS
                    } else {
                        -0.5 * BS
                    };
                } else if self.cur_liquid.top_is_same_liquid {
                    pos.y = 0.5 * BS;
                } else {
                    pos.y = self.cur_liquid.corner_levels[base.z as usize][base.x as usize] * BS;
                    v += 0.5 - self.cur_liquid.corner_levels[base.z as usize][base.x as usize];
                }

                let color = self.cur_node.lcolor;
                pos = pos + self.cur_node.origin;
                vertices[j] = S3DVertex::new(
                    pos,
                    V3f::from(V3s16::new(dir.x, dir.y, dir.z)),
                    color,
                    V2f::new(vertex_u as f32, v),
                );
            }
            let tile = self.cur_liquid.tile.clone();
            self.append_tile(&tile, &vertices, &QUAD_INDICES_02);
        }
    }

    /// Port of drawLiquidTop.
    fn draw_liquid_top(&mut self) {
        // To get backface culling right, the vertices need to go clockwise
        // around the front of the face. And we happened to calculate corner
        // levels in exact reverse order.
        const CORNER_RESOLVE: [[usize; 2]; 4] = [[0, 1], [1, 1], [1, 0], [0, 0]];

        let color_top = self.cur_liquid.color_top;
        let mut vertices = [
            S3DVertex::new(V3f::new(-BS / 2.0, 0.0, BS / 2.0), V3f::new(0.0, 0.0, 0.0), color_top, V2f::new(0.0, 1.0)),
            S3DVertex::new(V3f::new(BS / 2.0, 0.0, BS / 2.0), V3f::new(0.0, 0.0, 0.0), color_top, V2f::new(1.0, 1.0)),
            S3DVertex::new(V3f::new(BS / 2.0, 0.0, -BS / 2.0), V3f::new(0.0, 0.0, 0.0), color_top, V2f::new(1.0, 0.0)),
            S3DVertex::new(V3f::new(-BS / 2.0, 0.0, -BS / 2.0), V3f::new(0.0, 0.0, 0.0), color_top, V2f::new(0.0, 0.0)),
        ];

        for i in 0..4usize {
            let u = CORNER_RESOLVE[i][0];
            let w = CORNER_RESOLVE[i][1];
            vertices[i].pos = vertices[i].pos + V3f::new(0.0, self.cur_liquid.corner_levels[w][u] * BS, 0.0);
            // plain lighting: colors stay color_top
            vertices[i].pos = vertices[i].pos + self.cur_node.origin;
        }

        // Default downwards-flowing texture animation goes from
        // -Z towards +Z, thus the direction is +Z.
        // Rotate texture to make animation go in flow direction
        let cl = self.cur_liquid.corner_levels;
        let dz = (cl[0][0] + cl[0][1]) - (cl[1][0] + cl[1][1]);
        let dx = (cl[0][0] + cl[1][0]) - (cl[0][1] + cl[1][1]);
        let tcoord_center = V2f::new(0.5, 0.5);
        let mut tcoord_translate = V2f::new(
            (self.blockpos_nodes.z + self.cur_node.p.z) as f32,
            (self.blockpos_nodes.x + self.cur_node.p.x) as f32,
        );
        let raw_dir = V2f::new(dx, dz);
        let len = (raw_dir.x * raw_dir.x + raw_dir.y * raw_dir.y).sqrt();
        let dir = if len == 0.0 {
            V2f::new(1.0, 0.0)
        } else {
            V2f::new(raw_dir.x / len, raw_dir.y / len)
        };

        // Rotate tcoord_translate around the origin. The X axis turns to dir.
        tcoord_translate = V2f::new(
            dir.x * tcoord_translate.x - dir.y * tcoord_translate.y,
            dir.y * tcoord_translate.x + dir.x * tcoord_translate.y,
        );
        tcoord_translate.x -= tcoord_translate.x.floor();
        tcoord_translate.y -= tcoord_translate.y.floor();

        for vertex in &mut vertices {
            // Rotate vertex.TCoords around tcoord_center. The X axis turns to dir.
            let tc = vertex.tcoords;
            let rel = V2f::new(tc.x - tcoord_center.x, tc.y - tcoord_center.y);
            let rot = V2f::new(
                dir.x * rel.x - dir.y * rel.y,
                dir.y * rel.x + dir.x * rel.y,
            );
            vertex.tcoords = V2f::new(
                rot.x + tcoord_center.x + tcoord_translate.x,
                rot.y + tcoord_center.y + tcoord_translate.y,
            );
        }

        vertices.swap(0, 2);

        let tile = self.cur_liquid.tile_top.clone();
        self.append_tile(&tile, &vertices, &QUAD_INDICES_02);
    }

    /// Port of drawLiquidBottom.
    fn draw_liquid_bottom(&mut self) {
        let color_top = self.cur_liquid.color_top;
        let mut vertices = [
            S3DVertex::new(V3f::new(-BS / 2.0, -BS / 2.0, -BS / 2.0), V3f::new(0.0, 0.0, 0.0), color_top, V2f::new(0.0, 0.0)),
            S3DVertex::new(V3f::new(BS / 2.0, -BS / 2.0, -BS / 2.0), V3f::new(0.0, 0.0, 0.0), color_top, V2f::new(1.0, 0.0)),
            S3DVertex::new(V3f::new(BS / 2.0, -BS / 2.0, BS / 2.0), V3f::new(0.0, 0.0, 0.0), color_top, V2f::new(1.0, 1.0)),
            S3DVertex::new(V3f::new(-BS / 2.0, -BS / 2.0, BS / 2.0), V3f::new(0.0, 0.0, 0.0), color_top, V2f::new(0.0, 1.0)),
        ];
        for vertex in &mut vertices {
            vertex.pos = vertex.pos + self.cur_node.origin;
        }
        let tile = self.cur_liquid.tile_top.clone();
        self.append_tile(&tile, &vertices, &QUAD_INDICES_02);
    }

    /// Port of drawLiquidNode.
    fn draw_liquid_node(&mut self) {
        self.prepare_liquid_node_drawing();
        self.get_liquid_neighborhood();
        self.calculate_corner_levels();
        self.draw_liquid_sides();
        if !self.cur_liquid.top_is_same_liquid {
            self.draw_liquid_top();
        }
        if self.cur_liquid.draw_bottom {
            self.draw_liquid_bottom();
        }
    }

    // ---- glasslike -----------------------------------------------------

    /// Rotate a Z- face to face index per the glasslike rotation table
    /// (upstream switch over D6D_* with rotateXZBy / rotateYZBy).
    fn rotate_zminus_face(vertices: &mut [V3f; 4], face: usize) {
        for vertex in vertices.iter_mut() {
            match face {
                0 => vertex.rotate_xz_by(180.0, V3f::new(0.0, 0.0, 0.0)), // D6D_ZP
                1 => vertex.rotate_yz_by(90.0, V3f::new(0.0, 0.0, 0.0)),  // D6D_YP
                2 => vertex.rotate_xz_by(90.0, V3f::new(0.0, 0.0, 0.0)),  // D6D_XP
                3 => {}                                                   // D6D_ZN
                4 => vertex.rotate_yz_by(-90.0, V3f::new(0.0, 0.0, 0.0)), // D6D_YN
                5 => vertex.rotate_xz_by(-90.0, V3f::new(0.0, 0.0, 0.0)), // D6D_XN
                _ => {}
            }
        }
    }

    /// Port of drawGlasslikeNode.
    fn draw_glasslike_node(&mut self) {
        let mut tile = TileSpec::default();
        self.use_tile(&mut tile, 0, 0, 0, false);
        let content = self.cur_node.n.get_content();

        for face in 0..6usize {
            // Check this neighbor
            let dir = luanti_map::directiontables::G_6DIRS[face];
            let neighbor = self.get_node(self.blockpos_nodes + self.cur_node.p + dir);
            // Don't make face if neighbor is of same type
            if neighbor.get_content() == content {
                continue;
            }
            // Face at Z-
            let mut vertices = [
                V3f::new(-BS / 2.0, BS / 2.0, -BS / 2.0),
                V3f::new(BS / 2.0, BS / 2.0, -BS / 2.0),
                V3f::new(BS / 2.0, -BS / 2.0, -BS / 2.0),
                V3f::new(-BS / 2.0, -BS / 2.0, -BS / 2.0),
            ];
            Self::rotate_zminus_face(&mut vertices, face);
            self.draw_quad(&tile, &vertices, dir, 1.0);
        }
    }

    /// Port of drawGlasslikeFramedNode.
    fn draw_glasslike_framed_node(&mut self) {
        use luanti_map::directiontables::G_26DIRS;
        let mut tiles: [TileSpec; 6] = Default::default();
        for face in 0..6usize {
            let mut t = TileSpec::default();
            self.get_tile_dir(luanti_map::directiontables::G_6DIRS[face], &mut t);
            tiles[face] = t;
        }
        let glass_tiles: [TileSpec; 6] = std::array::from_fn(|_| tiles[4].clone());

        // Only respect H/V merge bits when paramtype2 = "glasslikeliquidlevel"
        let f = self.nodedef.get(self.cur_node.n.get_content()).clone();
        let mut param2 = if f.param_type_2 == CPT2_GLASSLIKE_LIQUID_LEVEL {
            self.cur_node.n.get_param2()
        } else {
            0
        };
        let h_merge = param2 & 128 == 0;
        let v_merge = param2 & 64 == 0;
        param2 &= 63;

        let a = BS / 2.0;
        let g = a - 0.03;
        let b = 0.876 * (BS / 2.0);

        #[rustfmt::skip]
        let frame_edges: [Aabb3f; FRAMED_EDGE_COUNT] = [
            Aabb3f::new(V3f::new( b,  b, -a), V3f::new( a,  a,  a)), // y+
            Aabb3f::new(V3f::new(-a,  b, -a), V3f::new(-b,  a,  a)), // y+
            Aabb3f::new(V3f::new( b, -a, -a), V3f::new( a, -b,  a)), // y-
            Aabb3f::new(V3f::new(-a, -a, -a), V3f::new(-b, -b,  a)), // y-
            Aabb3f::new(V3f::new( b, -a,  b), V3f::new( a,  a,  a)), // x+
            Aabb3f::new(V3f::new( b, -a, -a), V3f::new( a,  a, -b)), // x+
            Aabb3f::new(V3f::new(-a, -a,  b), V3f::new(-b,  a,  a)), // x-
            Aabb3f::new(V3f::new(-a, -a, -a), V3f::new(-b,  a, -b)), // x-
            Aabb3f::new(V3f::new(-a,  b,  b), V3f::new( a,  a,  a)), // z+
            Aabb3f::new(V3f::new(-a, -a,  b), V3f::new( a, -b,  a)), // z+
            Aabb3f::new(V3f::new(-a, -a, -a), V3f::new( a, -b, -b)), // z-
            Aabb3f::new(V3f::new(-a,  b, -a), V3f::new( a,  a, -b)), // z-
        ];

        // tables of neighbor (connect if same type and merge allowed),
        // checked with g_26dirs
        let mut nb = [false; FRAMED_NEIGHBOR_COUNT];

        // 1 = check
        #[rustfmt::skip]
        const CHECK_NB_VERTICAL: [bool; FRAMED_NEIGHBOR_COUNT] =
            [false, true, false, false, true, false, false, false, false, false, false, false, false, false, false, false, false, false];
        #[rustfmt::skip]
        const CHECK_NB_HORIZONTAL: [bool; FRAMED_NEIGHBOR_COUNT] =
            [true, false, true, true, false, true, false, false, false, false, true, true, true, true, false, false, false, false];
        const CHECK_NB_ALL: [bool; FRAMED_NEIGHBOR_COUNT] = [true; FRAMED_NEIGHBOR_COUNT];
        let mut check_nb: &[bool] = &CHECK_NB_ALL;

        // neighbors checks for frames visibility
        if h_merge || v_merge {
            if !h_merge {
                check_nb = &CHECK_NB_VERTICAL; // vertical-only merge
            }
            if !v_merge {
                check_nb = &CHECK_NB_HORIZONTAL; // horizontal-only merge
            }
            let current = self.cur_node.n.get_content();
            for i in 0..FRAMED_NEIGHBOR_COUNT {
                if !check_nb[i] {
                    continue;
                }
                let n2 = self.get_node(self.blockpos_nodes + self.cur_node.p + G_26DIRS[i]);
                if n2.get_content() == current {
                    nb[i] = true;
                }
            }
        }

        // edge visibility
        #[rustfmt::skip]
        const NB_TRIPLET: [[usize; 3]; FRAMED_EDGE_COUNT] = [
            [1, 2,  7], [1, 5,  6], [4, 2, 15], [4, 5, 14],
            [2, 0, 11], [2, 3, 13], [5, 0, 10], [5, 3, 12],
            [0, 1,  8], [0, 4, 16], [3, 4, 17], [3, 1,  9],
        ];

        for edge in 0..FRAMED_EDGE_COUNT {
            let edge_invisible = if nb[NB_TRIPLET[edge][2]] {
                nb[NB_TRIPLET[edge][0]] && nb[NB_TRIPLET[edge][1]]
            } else {
                nb[NB_TRIPLET[edge][0]] ^ nb[NB_TRIPLET[edge][1]]
            };
            if edge_invisible {
                continue;
            }

            let txc = Self::generate_cuboid_texture_coords(&frame_edges[edge]);
            let tiles_slice = [tiles[1].clone()];
            self.draw_auto_lighted_cuboid(frame_edges[edge], &tiles_slice, 1, Some(&txc), 0);
        }

        for face in 0..6usize {
            if nb[face] {
                continue;
            }

            // Face at Z-, inset by 0.03 on the facing axis
            let mut vertices = [
                V3f::new(-a, a, -g),
                V3f::new(a, a, -g),
                V3f::new(a, -a, -g),
                V3f::new(-a, -a, -g),
            ];
            Self::rotate_zminus_face(&mut vertices, face);
            let dir = luanti_map::directiontables::G_6DIRS[face];
            self.draw_quad(&glass_tiles[face], &vertices, dir, 1.0);
        }

        // Optionally render internal liquid level defined by param2
        // Liquid is textured with 1 tile defined in nodedef 'special_tiles'
        let cf = self.nodedef.get(self.cur_node.n.get_content()).clone();
        let nv = self.visuals_of(self.cur_node.n.get_content());
        if param2 > 0 && cf.param_type_2 == CPT2_GLASSLIKE_LIQUID_LEVEL && !nv.special_tiles[0].layers[0].empty() {
            // Internal liquid level has param2 range 0 .. 63,
            // convert it to -0.5 .. 0.5
            let vlev = (param2 as f32 / 63.0) * 2.0 - 1.0;
            let mut tile = TileSpec::default();
            self.get_special_tile(0, &mut tile, false);
            let box_ = Aabb3f::new(
                V3f::new(
                    -(if nb[5] { g } else { b }),
                    -(if nb[4] { g } else { b }),
                    -(if nb[3] { g } else { b }),
                ),
                V3f::new(
                    if nb[2] { g } else { b },
                    (if nb[1] { g } else { b }) * vlev,
                    if nb[0] { g } else { b },
                ),
            );
            let txc = Self::generate_cuboid_texture_coords(&box_);
            self.draw_auto_lighted_cuboid(box_, &[tile], 1, Some(&txc), 0);
        }
    }

    // ---- torchlike / signlike -------------------------------------------

    /// Port of drawTorchlikeNode.
    fn draw_torchlike_node(&mut self) {
        use luanti_map::directiontables::DirectionWallmounted as Dwm;
        let wall = self.cur_node.n.get_wall_mounted(self.nodedef);
        let tileindex: u8 = match wall {
            0 => 1, // DWM_YP: ceiling
            1 => 0, // DWM_YN: floor
            6 => 1, // DWM_S1: ceiling, but rotated
            7 => 0, // DWM_S2: floor, but rotated
            _ => 2, // side (or invalid, shouldn't happen)
        };
        let mut tile = TileSpec::default();
        self.use_tile(&mut tile, tileindex, 0, MATERIAL_FLAG_BACKFACE_CULLING, false);

        let f = self.nodedef.get(self.cur_node.n.get_content()).clone();
        let size = BS / 2.0 * f.visual_scale;
        let mut vertices = [
            V3f::new(-size, size, 0.0),
            V3f::new(size, size, 0.0),
            V3f::new(size, -size, 0.0),
            V3f::new(-size, -size, 0.0),
        ];

        for vertex in &mut vertices {
            match wall {
                w if w == Dwm::Yp as u8 => {
                    vertex.y += -size + BS / 2.0;
                    vertex.rotate_xz_by(-45.0, V3f::new(0.0, 0.0, 0.0));
                }
                w if w == Dwm::Yn as u8 => {
                    vertex.y += size - BS / 2.0;
                    vertex.rotate_xz_by(45.0, V3f::new(0.0, 0.0, 0.0));
                }
                w if w == Dwm::Xp as u8 => {
                    vertex.x += -size + BS / 2.0;
                }
                w if w == Dwm::Xn as u8 => {
                    vertex.x += -size + BS / 2.0;
                    vertex.rotate_xz_by(180.0, V3f::new(0.0, 0.0, 0.0));
                }
                w if w == Dwm::Zp as u8 => {
                    vertex.x += -size + BS / 2.0;
                    vertex.rotate_xz_by(90.0, V3f::new(0.0, 0.0, 0.0));
                }
                w if w == Dwm::Zn as u8 => {
                    vertex.x += -size + BS / 2.0;
                    vertex.rotate_xz_by(-90.0, V3f::new(0.0, 0.0, 0.0));
                }
                w if w == Dwm::S1 as u8 => {
                    // same as DWM_YP, but rotated 90°
                    vertex.y += -size + BS / 2.0;
                    vertex.rotate_xz_by(45.0, V3f::new(0.0, 0.0, 0.0));
                }
                w if w == Dwm::S2 as u8 => {
                    // same as DWM_YN, but rotated -90°
                    vertex.y += size - BS / 2.0;
                    vertex.rotate_xz_by(-45.0, V3f::new(0.0, 0.0, 0.0));
                }
                _ => {}
            }
        }
        self.draw_quad(&tile, &vertices, V3s16::new(0, 0, 0), 1.0);
    }

    /// Port of drawSignlikeNode.
    fn draw_signlike_node(&mut self) {
        use luanti_map::directiontables::DirectionWallmounted as Dwm;
        let wall = self.cur_node.n.get_wall_mounted(self.nodedef);
        let mut tile = TileSpec::default();
        self.use_tile(&mut tile, 0, 0, MATERIAL_FLAG_BACKFACE_CULLING, false);
        let offset = BS / 16.0;
        let f = self.nodedef.get(self.cur_node.n.get_content()).clone();
        let size = BS / 2.0 * f.visual_scale;
        // Wall at X+ of node
        let mut vertices = [
            V3f::new(BS / 2.0 - offset, size, size),
            V3f::new(BS / 2.0 - offset, size, -size),
            V3f::new(BS / 2.0 - offset, -size, -size),
            V3f::new(BS / 2.0 - offset, -size, size),
        ];

        for vertex in &mut vertices {
            match wall {
                w if w == Dwm::Yp as u8 => vertex.rotate_xy_by(90.0, V3f::new(0.0, 0.0, 0.0)),
                w if w == Dwm::Yn as u8 => vertex.rotate_xy_by(-90.0, V3f::new(0.0, 0.0, 0.0)),
                w if w == Dwm::Xp as u8 => {}
                w if w == Dwm::Xn as u8 => vertex.rotate_xz_by(180.0, V3f::new(0.0, 0.0, 0.0)),
                w if w == Dwm::Zp as u8 => vertex.rotate_xz_by(90.0, V3f::new(0.0, 0.0, 0.0)),
                w if w == Dwm::Zn as u8 => vertex.rotate_xz_by(-90.0, V3f::new(0.0, 0.0, 0.0)),
                w if w == Dwm::S1 as u8 => {
                    vertex.rotate_xy_by(90.0, V3f::new(0.0, 0.0, 0.0));
                    vertex.rotate_xz_by(90.0, V3f::new(0.0, 0.0, 0.0));
                }
                w if w == Dwm::S2 as u8 => {
                    vertex.rotate_xy_by(-90.0, V3f::new(0.0, 0.0, 0.0));
                    vertex.rotate_xz_by(-90.0, V3f::new(0.0, 0.0, 0.0));
                }
                _ => {}
            }
        }
        self.draw_quad(&tile, &vertices, V3s16::new(0, 0, 0), 1.0);
    }

    // ---- plantlike -----------------------------------------------------

    /// Port of drawPlantlikeQuad.
    fn draw_plantlike_quad(&mut self, tile: &TileSpec, rotation: f32, quad_offset: f32, offset_top_only: bool) {
        let scale = self.cur_plant.scale;
        let mut vertices = [
            V3f::new(-scale, -BS / 2.0 + 2.0 * scale * self.cur_plant.plant_height, 0.0),
            V3f::new(scale, -BS / 2.0 + 2.0 * scale * self.cur_plant.plant_height, 0.0),
            V3f::new(scale, -BS / 2.0, 0.0),
            V3f::new(-scale, -BS / 2.0, 0.0),
        ];
        if self.cur_plant.random_offset_y {
            let p = self.cur_node.p;
            let mut yrng = PseudoRandom::new(
                self.cur_plant.face_num
                    | ((p.x as i32) << 16)
                    | ((p.z as i32) << 8)
                    | ((p.y as i32) << 24),
            );
            self.cur_plant.offset.y = -BS * (((yrng.next() % 16) as f32 / 16.0) * 0.125);
            self.cur_plant.face_num += 1;
        }
        let offset_count = if offset_top_only { 2 } else { 4 };
        for i in 0..offset_count {
            vertices[i].z += quad_offset;
        }

        for vertex in &mut vertices {
            vertex.rotate_xz_by((rotation + self.cur_plant.rotate_degree) as f64, V3f::new(0.0, 0.0, 0.0));
            *vertex = *vertex + self.cur_plant.offset;
        }

        let wall = self.cur_node.n.get_wall_mounted(self.nodedef);
        if wall != 1 {
            // DWM_YN
            use luanti_map::directiontables::DirectionWallmounted as Dwm;
            for vertex in &mut vertices {
                match wall {
                    w if w == Dwm::Yp as u8 => {
                        vertex.rotate_yz_by(180.0, V3f::new(0.0, 0.0, 0.0));
                        vertex.rotate_xz_by(180.0, V3f::new(0.0, 0.0, 0.0));
                    }
                    w if w == Dwm::Xp as u8 => vertex.rotate_xy_by(90.0, V3f::new(0.0, 0.0, 0.0)),
                    w if w == Dwm::Xn as u8 => {
                        vertex.rotate_xy_by(-90.0, V3f::new(0.0, 0.0, 0.0));
                        vertex.rotate_yz_by(180.0, V3f::new(0.0, 0.0, 0.0));
                    }
                    w if w == Dwm::Zp as u8 => {
                        vertex.rotate_yz_by(-90.0, V3f::new(0.0, 0.0, 0.0));
                        vertex.rotate_xy_by(90.0, V3f::new(0.0, 0.0, 0.0));
                    }
                    w if w == Dwm::Zn as u8 => {
                        vertex.rotate_yz_by(90.0, V3f::new(0.0, 0.0, 0.0));
                        vertex.rotate_xy_by(90.0, V3f::new(0.0, 0.0, 0.0));
                    }
                    _ => {}
                }
            }
        }

        self.draw_quad(tile, &vertices, V3s16::new(0, 0, 0), self.cur_plant.plant_height);
    }

    /// Port of drawPlantlike.
    fn draw_plantlike(&mut self, tile: &TileSpec, is_rooted: bool) {
        let f = self.nodedef.get(self.cur_node.n.get_content()).clone();
        self.cur_plant.draw_style = 0; // PLANT_STYLE_CROSS
        self.cur_plant.offset = V3f::new(0.0, 0.0, 0.0);
        self.cur_plant.scale = BS / 2.0 * f.visual_scale;
        self.cur_plant.rotate_degree = 0.0;
        self.cur_plant.random_offset_y = false;
        self.cur_plant.face_num = 0;
        self.cur_plant.plant_height = 1.0;

        match f.param_type_2 {
            CPT2_MESHOPTIONS => {
                self.cur_plant.draw_style = self.cur_node.n.get_param2() & MO_MASK_STYLE;
                if self.cur_node.n.get_param2() & MO_BIT_SCALE_SQRT2 != 0 {
                    // upstream literal kept bit-exact (not SQRT_2)
                    const PLANT_SCALE_SQRT2: f32 = 1.41421;
                    self.cur_plant.scale *= PLANT_SCALE_SQRT2;
                }
                if self.cur_node.n.get_param2() & MO_BIT_RANDOM_OFFSET != 0 {
                    let p = self.cur_node.p;
                    let mut rng =
                        PseudoRandom::new((p.x as i32) << 8 | p.z as i32 | (p.y as i32) << 16);
                    self.cur_plant.offset.x = BS * (((rng.next() % 16) as f32 / 16.0) * 0.29 - 0.145);
                    self.cur_plant.offset.z = BS * (((rng.next() % 16) as f32 / 16.0) * 0.29 - 0.145);
                }
                if self.cur_node.n.get_param2() & MO_BIT_RANDOM_OFFSET_Y != 0 {
                    self.cur_plant.random_offset_y = true;
                }
            }
            CPT2_DEGROTATE | CPT2_COLORED_DEGROTATE => {
                self.cur_plant.rotate_degree =
                    1.5 * self.cur_node.n.get_deg_rotate(self.nodedef) as f32;
            }
            CPT2_LEVELED => {
                self.cur_plant.plant_height = self.cur_node.n.get_param2() as f32 / 16.0;
            }
            _ => {}
        }

        if is_rooted {
            let wall = self.cur_node.n.get_wall_mounted(self.nodedef);
            use luanti_map::directiontables::DirectionWallmounted as Dwm;
            match wall {
                w if w == Dwm::Yp as u8 => {
                    self.cur_plant.offset.y += BS * 2.0;
                }
                w if w == Dwm::Xn as u8 || w == Dwm::Xp as u8
                    || w == Dwm::Zn as u8 || w == Dwm::Zp as u8 =>
                {
                    self.cur_plant.offset.x += -BS;
                    self.cur_plant.offset.y += BS;
                }
                _ => {}
            }
        }

        match plant_style(self.cur_plant.draw_style) {
            PlantlikeStyle::Cross => {
                self.draw_plantlike_quad(tile, 46.0, 0.0, false);
                self.draw_plantlike_quad(tile, -44.0, 0.0, false);
            }
            PlantlikeStyle::Cross2 => {
                self.draw_plantlike_quad(tile, 91.0, 0.0, false);
                self.draw_plantlike_quad(tile, 1.0, 0.0, false);
            }
            PlantlikeStyle::Star => {
                self.draw_plantlike_quad(tile, 121.0, 0.0, false);
                self.draw_plantlike_quad(tile, 241.0, 0.0, false);
                self.draw_plantlike_quad(tile, 1.0, 0.0, false);
            }
            PlantlikeStyle::Hash => {
                self.draw_plantlike_quad(tile, 1.0, BS / 4.0, false);
                self.draw_plantlike_quad(tile, 91.0, BS / 4.0, false);
                self.draw_plantlike_quad(tile, 181.0, BS / 4.0, false);
                self.draw_plantlike_quad(tile, 271.0, BS / 4.0, false);
            }
            PlantlikeStyle::Hash2 => {
                self.draw_plantlike_quad(tile, 1.0, -BS / 2.0, true);
                self.draw_plantlike_quad(tile, 91.0, -BS / 2.0, true);
                self.draw_plantlike_quad(tile, 181.0, -BS / 2.0, true);
                self.draw_plantlike_quad(tile, 271.0, -BS / 2.0, true);
            }
        }
    }

    /// Port of drawPlantlikeNode.
    fn draw_plantlike_node(&mut self) {
        let mut tile = TileSpec::default();
        self.use_tile(&mut tile, 0, 0, 0, false);
        self.draw_plantlike(&tile, false);
    }

    /// Port of drawPlantlikeRootedNode.
    fn draw_plantlike_rooted_node(&mut self) {
        self.draw_solid_node::<false>();

        let mut tile = TileSpec::default();
        self.use_tile(&mut tile, 0, 0, 0, true);
        self.cur_node.origin = self.cur_node.origin + V3f::new(0.0, BS, 0.0);
        self.cur_node.p.y += 1;
        if self.data.smooth_lighting {
            // smooth-lighting frame adjustment belongs to that slice
        } else {
            let ntop = self.get_node(self.blockpos_nodes + self.cur_node.p);
            let light = get_interior_light(&ntop, 0, self.nodedef);
            let f = self.nodedef.get(self.cur_node.n.get_content()).clone();
            self.cur_node.lcolor = encode_light(light, f.light_source);
        }
        self.draw_plantlike(&tile, true);
        self.cur_node.p.y -= 1;
    }

    // ---- firelike -------------------------------------------------------

    /// Port of drawFirelikeQuad.
    fn draw_firelike_quad(&mut self, tile: &TileSpec, rotation: f32, opening_angle: f32, offset_h: f32, offset_v: f32) {
        let f = self.nodedef.get(self.cur_node.n.get_content()).clone();
        let scale = BS / 2.0 * f.visual_scale;
        let mut vertices = [
            V3f::new(-scale, -BS / 2.0 + scale * 2.0, 0.0),
            V3f::new(scale, -BS / 2.0 + scale * 2.0, 0.0),
            V3f::new(scale, -BS / 2.0, 0.0),
            V3f::new(-scale, -BS / 2.0, 0.0),
        ];

        for vertex in &mut vertices {
            vertex.rotate_yz_by(opening_angle as f64, V3f::new(0.0, 0.0, 0.0));
            vertex.z += offset_h;
            vertex.rotate_xz_by(rotation as f64, V3f::new(0.0, 0.0, 0.0));
            vertex.y += offset_v;
        }
        self.draw_quad(tile, &vertices, V3s16::new(0, 0, 0), 1.0);
    }

    /// Port of drawFirelikeNode.
    fn draw_firelike_node(&mut self) {
        let mut tile = TileSpec::default();
        self.use_tile(&mut tile, 0, 0, 0, false);

        // Check for adjacent nodes
        let mut neighbors = false;
        let mut neighbor = [false; 6];
        let current = self.cur_node.n.get_content();
        for i in 0..6usize {
            let n2 = self.get_node(
                self.blockpos_nodes + self.cur_node.p + luanti_map::directiontables::G_6DIRS[i],
            );
            let n2c = n2.get_content();
            if n2c != CONTENT_IGNORE && n2c != CONTENT_AIR && n2c != current {
                neighbor[i] = true;
                neighbors = true;
            }
        }
        let draw_basic_fire = neighbor[4] || !neighbors; // D6D_YN
        let draw_bottom_fire = neighbor[1]; // D6D_YP

        // D6D order: Zp(0), Yp(1), Xp(2), Zn(3), Yn(4), Xn(5)
        if draw_basic_fire || neighbor[0] {
            self.draw_firelike_quad(&tile, 0.0, -10.0, 0.4 * BS, 0.0);
        } else if draw_bottom_fire {
            self.draw_firelike_quad(&tile, 0.0, 70.0, 0.47 * BS, 0.484 * BS);
        }

        if draw_basic_fire || neighbor[5] {
            self.draw_firelike_quad(&tile, 90.0, -10.0, 0.4 * BS, 0.0);
        } else if draw_bottom_fire {
            self.draw_firelike_quad(&tile, 90.0, 70.0, 0.47 * BS, 0.484 * BS);
        }

        if draw_basic_fire || neighbor[3] {
            self.draw_firelike_quad(&tile, 180.0, -10.0, 0.4 * BS, 0.0);
        } else if draw_bottom_fire {
            self.draw_firelike_quad(&tile, 180.0, 70.0, 0.47 * BS, 0.484 * BS);
        }

        if draw_basic_fire || neighbor[2] {
            self.draw_firelike_quad(&tile, 270.0, -10.0, 0.4 * BS, 0.0);
        } else if draw_bottom_fire {
            self.draw_firelike_quad(&tile, 270.0, 70.0, 0.47 * BS, 0.484 * BS);
        }

        if draw_basic_fire {
            self.draw_firelike_quad(&tile, 45.0, 0.0, 0.0, 0.0);
            self.draw_firelike_quad(&tile, -45.0, 0.0, 0.0, 0.0);
        }
    }

    // ---- fencelike / raillike -------------------------------------------

    /// Port of drawFencelikeNode.
    fn draw_fencelike_node(&mut self) {
        let mut tile_nocrack = TileSpec::default();
        self.use_tile(&mut tile_nocrack, 0, 0, MATERIAL_FLAG_CRACK, false);

        // Put wood the right way around in the posts
        let mut tile_rot = tile_nocrack.clone();
        tile_rot.rotation = crate::tile::TileRotation::R90;

        let post_rad = BS / 8.0;
        let bar_rad = BS / 16.0;
        let bar_len = BS / 2.0 - post_rad;

        // The post - always present
        let post = Aabb3f::new(
            V3f::new(-post_rad, -BS / 2.0, -post_rad),
            V3f::new(post_rad, BS / 2.0, post_rad),
        );
        #[rustfmt::skip]
        const POSTUV: [f32; 24] = [
            0.375, 0.375, 0.625, 0.625,
            0.375, 0.375, 0.625, 0.625,
            0.000, 0.000, 0.250, 1.000,
            0.250, 0.000, 0.500, 1.000,
            0.500, 0.000, 0.750, 1.000,
            0.750, 0.000, 1.000, 1.000,
        ];
        self.draw_auto_lighted_cuboid(post, &[tile_rot], 1, Some(&POSTUV), 0);

        // Now a section of fence, +X, if there's a post there
        let mut p2 = self.cur_node.p;
        p2.x += 1;
        let n2 = self.get_node(self.blockpos_nodes + p2);
        let f2 = self.nodedef.get(n2.get_content()).clone();
        if f2.drawtype == NDT_FENCELIKE {
            #[rustfmt::skip]
            const XRAILUV: [f32; 24] = [
                0.000, 0.125, 1.000, 0.250,
                0.000, 0.250, 1.000, 0.375,
                0.375, 0.375, 0.500, 0.500,
                0.625, 0.625, 0.750, 0.750,
                0.000, 0.500, 1.000, 0.625,
                0.000, 0.875, 1.000, 1.000,
            ];
            let bar_x1 = Aabb3f::new(
                V3f::new(BS / 2.0 - bar_len, BS / 4.0 - bar_rad, -bar_rad),
                V3f::new(BS / 2.0 + bar_len, BS / 4.0 + bar_rad, bar_rad),
            );
            let bar_x2 = Aabb3f::new(
                V3f::new(BS / 2.0 - bar_len, -BS / 4.0 - bar_rad, -bar_rad),
                V3f::new(BS / 2.0 + bar_len, -BS / 4.0 + bar_rad, bar_rad),
            );
            self.draw_auto_lighted_cuboid(bar_x1, &[tile_nocrack.clone()], 1, Some(&XRAILUV), 0);
            self.draw_auto_lighted_cuboid(bar_x2, &[tile_nocrack.clone()], 1, Some(&XRAILUV), 0);
        }

        // Now a section of fence, +Z, if there's a post there
        let mut p2 = self.cur_node.p;
        p2.z += 1;
        let n2 = self.get_node(self.blockpos_nodes + p2);
        let f2 = self.nodedef.get(n2.get_content()).clone();
        if f2.drawtype == NDT_FENCELIKE {
            #[rustfmt::skip]
            const ZRAILUV: [f32; 24] = [
                0.1875, 0.0625, 0.3125, 0.3125, // cannot rotate; stretch
                0.2500, 0.0625, 0.3750, 0.3125, // for wood texture instead
                0.0000, 0.5625, 1.0000, 0.6875,
                0.0000, 0.3750, 1.0000, 0.5000,
                0.3750, 0.3750, 0.5000, 0.5000,
                0.6250, 0.6250, 0.7500, 0.7500,
            ];
            let bar_z1 = Aabb3f::new(
                V3f::new(-bar_rad, BS / 4.0 - bar_rad, BS / 2.0 - bar_len),
                V3f::new(bar_rad, BS / 4.0 + bar_rad, BS / 2.0 + bar_len),
            );
            let bar_z2 = Aabb3f::new(
                V3f::new(-bar_rad, -BS / 4.0 - bar_rad, BS / 2.0 - bar_len),
                V3f::new(bar_rad, -BS / 4.0 + bar_rad, BS / 2.0 + bar_len),
            );
            self.draw_auto_lighted_cuboid(bar_z1, &[tile_nocrack.clone()], 1, Some(&ZRAILUV), 0);
            self.draw_auto_lighted_cuboid(bar_z2, &[tile_nocrack.clone()], 1, Some(&ZRAILUV), 0);
        }
    }

    /// Port of isSameRail.
    fn is_same_rail(&self, dir: V3s16) -> bool {
        let node2 = self.get_node(self.blockpos_nodes + self.cur_node.p + dir);
        if node2.get_content() == self.cur_node.n.get_content() {
            return true;
        }
        let def2 = self.nodedef.get(node2.get_content());
        def2.drawtype == NDT_RAILLIKE
            && def2.get_group(RAILLIKE_GROUPNAME) == self.cur_rail.raillike_group
    }

    /// Port of drawRaillikeNode.
    fn draw_raillike_node(&mut self) {
        let f = self.nodedef.get(self.cur_node.n.get_content()).clone();
        self.cur_rail.raillike_group = f.get_group(RAILLIKE_GROUPNAME);

        const RAIL_DIRECTION: [V3s16; 4] = [
            V3s16::new(0, 0, 1),
            V3s16::new(0, 0, -1),
            V3s16::new(-1, 0, 0),
            V3s16::new(1, 0, 0),
        ];
        const RAIL_SLOPE_ANGLE: [i32; 4] = [0, 180, 90, -90];
        // tile_index enum: straight=0, curved=1, junction=2, cross=3
        #[rustfmt::skip]
        const RAIL_KINDS: [(usize, i32); 16] = [
            //                  +x -x -z +z
            (0,   0), //  .  .  .  .
            (0,   0), //  .  .  . +Z
            (0,   0), //  .  . -Z  .
            (0,   0), //  .  . -Z +Z
            (0,  90), //  . -X  .  .
            (1, 180), //  . -X  . +Z
            (1, 270), //  . -X -Z  .
            (2, 180), //  . -X -Z +Z
            (0,  90), // +X  .  .  .
            (1,  90), // +X  .  . +Z
            (1,   0), // +X  . -Z  .
            (2,   0), // +X  . -Z +Z
            (0,  90), // +X -X  .  .
            (2,  90), // +X -X  . +Z
            (2, 270), // +X -X -Z  .
            (3,   0), // +X -X -Z +Z
        ];

        let mut code = 0usize;
        let mut angle = 0i32;
        let mut sloped = false;
        for dir in 0..4usize {
            let rail_above = self.is_same_rail(RAIL_DIRECTION[dir] + V3s16::new(0, 1, 0));
            if rail_above {
                sloped = true;
                angle = RAIL_SLOPE_ANGLE[dir];
            }
            if rail_above
                || self.is_same_rail(RAIL_DIRECTION[dir])
                || self.is_same_rail(RAIL_DIRECTION[dir] + V3s16::new(0, -1, 0))
            {
                code |= 1 << dir;
            }
        }

        let tile_index;
        if sloped {
            tile_index = 0; // straight
        } else {
            let kind = RAIL_KINDS[code];
            tile_index = kind.0;
            angle = kind.1;
        }

        let mut tile = TileSpec::default();
        self.use_tile(&mut tile, tile_index as u8, 0, MATERIAL_FLAG_BACKFACE_CULLING, false);

        let offset = BS / 64.0;
        let size = BS / 2.0;
        let y2 = if sloped { size } else { -size };
        let mut vertices = [
            V3f::new(-size, y2 + offset, size),
            V3f::new(size, y2 + offset, size),
            V3f::new(size, -size + offset, -size),
            V3f::new(-size, -size + offset, -size),
        ];
        if angle != 0 {
            for vertex in &mut vertices {
                vertex.rotate_xz_by(angle as f64, V3f::new(0.0, 0.0, 0.0));
            }
        }
        self.draw_quad(&tile, &vertices, V3s16::new(0, 0, 0), 1.0);
    }

    // ---- allfaces / nodebox / mesh --------------------------------------

    /// Port of drawAllfacesNode.
    fn draw_allfaces_node(&mut self) {
        let box_ = Aabb3f::new(
            V3f::new(-BS / 2.0, -BS / 2.0, -BS / 2.0),
            V3f::new(BS / 2.0, BS / 2.0, BS / 2.0),
        );
        let mut tiles: [TileSpec; 6] = Default::default();
        for face in 0..6usize {
            let mut t = TileSpec::default();
            self.get_tile_dir(TILE_DIRS[face], &mut t);
            tiles[face] = t;
        }
        self.draw_auto_lighted_cuboid(box_, &tiles, 6, None, 0);
    }

    /// Port of drawNodeboxNode.
    fn draw_nodebox_node(&mut self) {
        let mut tiles: [TileSpec; 6] = Default::default();
        for face in 0..6usize {
            // Handles facedir rotation for textures
            let mut t = TileSpec::default();
            self.get_tile_dir(TILE_DIRS[face], &mut t);
            tiles[face] = t;
        }

        let f = self.nodedef.get(self.cur_node.n.get_content()).clone();
        let param2_is_rotation = matches!(
            f.param_type_2,
            CPT2_COLORED_FACEDIR
                | CPT2_COLORED_WALLMOUNTED
                | CPT2_COLORED_4DIR
                | CPT2_FACEDIR
                | CPT2_WALLMOUNTED
                | CPT2_4DIR
        );

        let param2_is_level = f.param_type_2 == CPT2_LEVELED;

        // locate possible neighboring nodes to connect to
        let mut neighbors_set = 0u8;
        let mut solid_neighbors = 0u8;
        let mut sametype_neighbors = 0u8;
        for dir in 0..6usize {
            let flag = 1u8 << dir;
            let mut p2 = self.blockpos_nodes + self.cur_node.p + TILE_DIRS[dir];
            let mut n2 = self.get_node(p2);

            // mark neighbors that are the same node type
            // and have the same rotation or higher level stored as param2
            if n2.param0 == self.cur_node.n.param0
                && (!param2_is_rotation || self.cur_node.n.get_param2() == n2.get_param2())
                && (!param2_is_level || self.cur_node.n.get_param2() <= n2.get_param2())
            {
                sametype_neighbors |= flag;
            }

            // mark neighbors that are simple solid blocks
            if self.nodedef.get(n2.get_content()).drawtype == NDT_NORMAL {
                solid_neighbors |= flag;
            }

            if f.node_box.type_ == NodeBoxType::Connected {
                p2 = self.blockpos_nodes + self.cur_node.p + NODEBOX_CONNECTION_DIRS[dir];
                n2 = self.get_node(p2);
                if self.nodedef.nodebox_connects(self.cur_node.n, n2, flag) {
                    neighbors_set |= flag;
                }
            }
        }

        let mut boxes: Vec<Aabb3f> = Vec::new();
        self.cur_node.n.get_node_boxes(self.nodedef, &mut boxes, neighbors_set);

        let mut masks: Vec<u8> = Vec::with_capacity(boxes.len());
        for box_ in &boxes {
            masks.push(self.get_node_box_mask(box_, solid_neighbors, sametype_neighbors));
        }

        let mut is_transparent = false;
        for tile in &tiles {
            if tile.layers[0].is_transparent() {
                is_transparent = true;
                break;
            }
        }

        // If "blend"-mode transparent, split boxes, so transparency sorting
        // can work properly.
        if is_transparent {
            // There will be 8 default splits + Min&Max for each nodebox
            let mut sections: Vec<f32> = Vec::with_capacity(8 + 2 * boxes.len());

            // Default split at node bounds, up to 3 nodes in each direction
            let mut half_node = -7;
            while half_node < 8 {
                sections.push(half_node as f32 * 0.5 * BS);
                half_node += 2;
            }
            debug_assert_eq!(sections.len(), 8);

            for axis in 0..3usize {
                // Faces that would appear between split boxes will be masked
                // away using these masks.
                let mask_axis = [1usize, 0, 2][axis];
                let mask_pos = 1u8 << (mask_axis * 2);
                let mask_neg = 1u8 << (mask_axis * 2 + 1);

                // Start with the 8 default splits
                sections.truncate(8);

                // Add edges of existing node boxes
                for box_ in &boxes {
                    sections.push(*axis_of(box_, axis, true));
                    sections.push(*axis_of(box_, axis, false));
                }

                // split the boxes at recorded sections
                // limit splits to avoid runaway growth due to e.g. precision
                // problems. 100 is just an arbitrary, reasonably high number.
                let mut i = 0usize;
                while i < boxes.len() && i < 100 {
                    for &section in &sections {
                        let (min_a, max_a) = (
                            *axis_of(&boxes[i], axis, true),
                            *axis_of(&boxes[i], axis, false),
                        );
                        if min_a < section - 1.0e-3 && max_a > section + 1.0e-3 {
                            let mut copy = boxes[i];
                            *axis_of_mut(&mut copy, axis, true) = section;
                            *axis_of_mut(&mut boxes[i], axis, false) = section;
                            boxes.push(copy);
                            masks.push(masks[i] | mask_neg);
                            masks[i] |= mask_pos;
                        }
                    }
                    i += 1;
                }
            }
        }
        debug_assert_eq!(masks.len(), boxes.len());

        for (i, box_) in boxes.iter().enumerate() {
            let mask = masks[i];
            let txc = Self::generate_cuboid_texture_coords(box_);
            self.draw_auto_lighted_cuboid(*box_, &tiles, 6, Some(&txc), mask);
        }
    }

    /// Port of drawMeshNode.
    fn draw_mesh_node(&mut self) {
        let f = self.nodedef.get(self.cur_node.n.get_content()).clone();
        let mut facedir = 0u8;
        let mut degrotate = 0u8;

        if matches!(
            f.param_type_2,
            CPT2_FACEDIR | CPT2_COLORED_FACEDIR | CPT2_4DIR | CPT2_COLORED_4DIR
        ) {
            facedir = self.cur_node.n.get_face_dir(self.nodedef, false);
        } else if matches!(f.param_type_2, CPT2_WALLMOUNTED | CPT2_COLORED_WALLMOUNTED) {
            // Convert wallmounted to 6dfacedir.
            facedir = self.cur_node.n.get_wall_mounted(self.nodedef);
            facedir = luanti_map::directiontables::WALLMOUNTED_TO_FACEDIR[facedir as usize];
        } else if matches!(f.param_type_2, CPT2_DEGROTATE | CPT2_COLORED_DEGROTATE) {
            degrotate = self.cur_node.n.get_deg_rotate(self.nodedef);
        }

        let nv = self.visuals_of(self.cur_node.n.get_content());
        let mut mesh = match nv.mesh {
            Some(mesh) => mesh,
            // upstream: warningstream << "drawMeshNode(): missing mesh"
            None => return,
        };

        if facedir != 0 {
            rotate_mesh_by_6d_facedir(&mut mesh, facedir);
        } else if degrotate != 0 {
            rotate_mesh_xz(&mut mesh, 1.5 * degrotate as f32);
        }

        for (j, buffer) in mesh.buffers.iter().enumerate() {
            // Only up to 6 tiles are supported
            let mut tile = TileSpec::default();
            self.use_tile(&mut tile, (j as u8).min(5), 0, 0, false);

            let mut vertices = buffer.vertices.clone();
            let is_light_source = f.light_source != 0;
            for vertex in &mut vertices {
                let mut color = self.cur_node.lcolor;
                if !is_light_source {
                    apply_faces_shading(&mut color, vertex.normal);
                }
                vertex.color = color;
                vertex.pos = vertex.pos + self.cur_node.origin;
            }
            self.append_tile(&tile, &vertices, &buffer.indices);
        }
    }

    // ---- dispatch --------------------------------------------------------

    /// Port of drawNode.
    fn draw_node(&mut self) {
        let f = self.nodedef.get(self.cur_node.n.get_content()).clone();
        if f.drawtype == NDT_AIRLIKE {
            return; // Not drawn at all
        }

        self.cur_node.origin = node_origin(self.cur_node.p);
        // Solid nodes don't need the usual setup
        if f.drawtype == NDT_NORMAL {
            self.draw_solid_node::<false>();
            return;
        }
        if f.drawtype == NDT_LIQUID {
            self.draw_solid_node::<true>();
            return;
        }

        if self.data.smooth_lighting {
            // getSmoothLightFrame() belongs to the smooth-lighting slice
        } else {
            let light = get_interior_light(&self.cur_node.n, 0, self.nodedef);
            self.cur_node.lcolor = encode_light(light, f.light_source);
        }
        match f.drawtype {
            NDT_FLOWINGLIQUID => self.draw_liquid_node(),
            NDT_GLASSLIKE => self.draw_glasslike_node(),
            NDT_GLASSLIKE_FRAMED => self.draw_glasslike_framed_node(),
            NDT_ALLFACES => self.draw_allfaces_node(),
            NDT_TORCHLIKE => self.draw_torchlike_node(),
            NDT_SIGNLIKE => self.draw_signlike_node(),
            NDT_PLANTLIKE => self.draw_plantlike_node(),
            NDT_PLANTLIKE_ROOTED => self.draw_plantlike_rooted_node(),
            NDT_FIRELIKE => self.draw_firelike_node(),
            NDT_FENCELIKE => self.draw_fencelike_node(),
            NDT_RAILLIKE => self.draw_raillike_node(),
            NDT_NODEBOX => self.draw_nodebox_node(),
            NDT_MESH => self.draw_mesh_node(),
            _ => self.error_unknown_drawtype(),
        }
    }

    /// Port of errorUnknownDrawtype.
    fn error_unknown_drawtype(&self) -> ! {
        panic!(
            "luanti-client: got drawtype {:?} (unknown or not converted at visual build time)",
            self.nodedef.get(self.cur_node.n.get_content()).drawtype
        )
    }

    /// Port of generate(): iterates all nodes of the block and emits mesh
    /// data into the collector.
    pub fn generate(&mut self) {
        assert!(
            self.data.has_margin(DATA_MARGIN),
            "mesh generation source must contain the block plus a margin of 1 node in every direction"
        );
        let s = self.data.side_length;
        for z in 0..s {
            for y in 0..s {
                for x in 0..s {
                    let p = V3s16::new(x, y, z);
                    let n = self.get_node(self.blockpos_nodes + p);
                    let c = n.get_content();
                    if c == CONTENT_AIR {
                        continue;
                    }
                    self.cur_node.p = p;
                    self.cur_node.n = n;
                    self.cur_node.lcolor = SColor::argb(0, 0, 0, 0);
                    self.draw_node();
                }
            }
        }
    }
}

fn axis_of(box_: &Aabb3f, axis: usize, min: bool) -> &f32 {
    let edge = if min { &box_.min_edge } else { &box_.max_edge };
    match axis {
        0 => &edge.x,
        1 => &edge.y,
        _ => &edge.z,
    }
}

fn axis_of_mut(box_: &mut Aabb3f, axis: usize, min: bool) -> &mut f32 {
    let edge = if min {
        &mut box_.min_edge
    } else {
        &mut box_.max_edge
    };
    match axis {
        0 => &mut edge.x,
        1 => &mut edge.y,
        _ => &mut edge.z,
    }
}

/// Port of rotateMeshXZby (upstream src/client/mesh.cpp).
fn rotate_mesh_xz(mesh: &mut MeshAsset, degrees: f32) {
    for buffer in &mut mesh.buffers {
        for vertex in &mut buffer.vertices {
            vertex.pos.rotate_xz_by(degrees as f64, V3f::new(0.0, 0.0, 0.0));
            vertex.normal.rotate_xz_by(degrees as f64, V3f::new(0.0, 0.0, 0.0));
        }
    }
}

fn rotate_mesh_yz(mesh: &mut MeshAsset, degrees: f32) {
    for buffer in &mut mesh.buffers {
        for vertex in &mut buffer.vertices {
            vertex.pos.rotate_yz_by(degrees as f64, V3f::new(0.0, 0.0, 0.0));
            vertex.normal.rotate_yz_by(degrees as f64, V3f::new(0.0, 0.0, 0.0));
        }
    }
}

fn rotate_mesh_xy(mesh: &mut MeshAsset, degrees: f32) {
    for buffer in &mut mesh.buffers {
        for vertex in &mut buffer.vertices {
            vertex.pos.rotate_xy_by(degrees as f64, V3f::new(0.0, 0.0, 0.0));
            vertex.normal.rotate_xy_by(degrees as f64, V3f::new(0.0, 0.0, 0.0));
        }
    }
}

/// Port of rotateMeshBy6dFacedir (upstream src/client/mesh.cpp).
pub fn rotate_mesh_by_6d_facedir(mesh: &mut MeshAsset, facedir: u8) {
    let axisdir = facedir >> 2;
    let facedir = facedir & 0x03;
    match facedir {
        1 => rotate_mesh_xz(mesh, -90.0),
        2 => rotate_mesh_xz(mesh, 180.0),
        3 => rotate_mesh_xz(mesh, 90.0),
        _ => {}
    }
    match axisdir {
        1 => rotate_mesh_yz(mesh, 90.0),  // z+
        2 => rotate_mesh_yz(mesh, -90.0), // z-
        3 => rotate_mesh_xy(mesh, -90.0), // x+
        4 => rotate_mesh_xy(mesh, 90.0),  // x-
        5 => rotate_mesh_xy(mesh, -180.0),
        _ => {}
    }
}
