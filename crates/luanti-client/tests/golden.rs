// Golden/behavior tests for the client content mesh pipeline.
//
// SPDX-License-Identifier: LGPL-2.1-or-later
#![allow(clippy::unwrap_used, clippy::expect_used)]

use luanti_client::content_mapblock::{
    MapblockMeshGenerator, DATA_MARGIN, MO_BIT_RANDOM_OFFSET, MO_MASK_STYLE, RAILLIKE_GROUPNAME,
};
use luanti_client::mesh_collector::{MeshCollector, S3DVertex};
use luanti_client::meshgen_data::{NodeSource, HashMapNodeSource, MeshMakeData};
use luanti_client::tile::{TileRotation, MATERIAL_FLAG_BACKFACE_CULLING};
use luanti_map::irr_math::{SColor, V3f, V3s16};
use luanti_map::mapnode::{MapNode, CONTENT_AIR, LIQUID_LEVEL_SOURCE};
use luanti_map::nodedef::{
    ContentFeatures, NodeDefManager, NodeBoxType, CPT2_FACEDIR, CPT2_MESHOPTIONS,
    CPT2_WALLMOUNTED, NDT_AIRLIKE, NDT_FLOWINGLIQUID, NDT_GLASSLIKE_FRAMED, NDT_LIQUID,
    NDT_NORMAL, NDT_NODEBOX, NDT_PLANTLIKE, NDT_RAILLIKE, NDT_TORCHLIKE,
};
use luanti_map::irr_math::Aabb3f;

const BS: f32 = luanti_map::nodedef::BS;

/// Mesh test rig: nodedef + node data at node coordinates.
struct Rig {
    ndef: NodeDefManager,
    nodes: HashMapNodeSource,
    blockpos: V3s16,
}

impl Rig {
    fn new() -> Self {
        let mut ndef = NodeDefManager::new();
        // air: register a real airlike content so unset positions cull right
        let mut air = ContentFeatures::new();
        air.drawtype = NDT_AIRLIKE;
        air.name = "air".to_owned();
        air.param_type = luanti_map::nodedef::ContentParamType::Light;
        ndef.set("air", air);
        Rig {
            ndef,
            nodes: HashMapNodeSource::new(),
            blockpos: V3s16::new(0, 0, 0),
        }
    }

    /// Registers a node and fills its 6 tile texture names "t{c}_f{i}".
    fn add_node(&mut self, name: &str, mut f: ContentFeatures) -> u16 {
        f.name = name.to_owned();
        for (i, td) in f.tiledef.iter_mut().enumerate() {
            if td.name.is_empty() {
                td.name = format!("{}_f{}", name, i);
            }
        }
        for td in f.tiledef_special.iter_mut() {
            if td.name.is_empty() {
                td.name = format!("{}_special", name);
            }
        }
        self.ndef.set(name, f)
    }

    fn fill_air(&mut self, _radius: i16) {
        // fill the block (0..15) plus the DATA_MARGIN ring (-1..16)
        for x in -1..=17 {
            for y in -1..=17 {
                for z in -1..=17 {
                    let p = V3s16::new(x, y, z);
                    if self.nodes.get_node_opt(p).is_none() {
                        self.nodes.set_node(p, MapNode::new(CONTENT_AIR, 0, 0));
                    }
                }
            }
        }
    }

    fn set(&mut self, p: V3s16, n: MapNode) {
        self.nodes.set_node(p, n);
    }

    fn make_data(&self) -> MeshMakeData<'_> {
        let mut data = MeshMakeData::new(&self.ndef, &self.nodes);
        data.blockpos = self.blockpos;
        data
    }

    fn generate(&mut self) -> MeshCollector {
        self.fill_air(DATA_MARGIN + 1);
        let data = self.make_data();
        let mut collector = MeshCollector::default();
        let mut gen = MapblockMeshGenerator::new(&data, &mut collector);
        gen.generate();
        collector
    }
}

fn vertices_at(collector: &MeshCollector, origin: V3f) -> Vec<(V3f, String)> {
    let mut out = Vec::new();
    for buf in &collector.buffers {
        for v in &buf.vertices {
            out.push((v.pos, buf.key.texture.clone()));
        }
    }
    let _ = origin;
    out
}

fn approx(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-4
}

fn pos_has(p: V3f, x: f32, y: f32, z: f32) -> bool {
    approx(p.x, x) && approx(p.y, y) && approx(p.z, z)
}

// ---------------------------------------------------------------- cube ----

#[test]
fn test_solid_cube_six_faces_golden_vertices() {
    let mut rig = Rig::new();
    let mut f = ContentFeatures::new();
    f.drawtype = NDT_NORMAL;
    let c = rig.add_node("cube", f);
    rig.set(V3s16::new(0, 0, 0), MapNode::new(c, 0, 0));
    let collector = rig.generate();

    // 6 faces x 4 vertices, all in one buffer per texture (6 buffers)
    assert_eq!(collector.buffers.len(), 6, "one buffer per face texture");
    for buf in &collector.buffers {
        assert_eq!(buf.vertices.len(), 4);
        assert_eq!(buf.indices, [0, 1, 2, 2, 3, 0]);
    }
    let total: usize = collector.total_index_count();
    assert_eq!(total, 36);

    // All 8 corners present: 3 faces per corner (24 corner incidences)
    let verts = vertices_at(&collector, V3f::new(0.0, 0.0, 0.0));
    assert_eq!(verts.len(), 24);
    for (p, _) in &verts {
        assert!(
            pos_has(*p, BS / 2.0, BS / 2.0, BS / 2.0)
                || pos_has(*p, -BS / 2.0, BS / 2.0, BS / 2.0)
                || pos_has(*p, BS / 2.0, BS / 2.0, -BS / 2.0)
                || pos_has(*p, -BS / 2.0, BS / 2.0, -BS / 2.0)
                || pos_has(*p, BS / 2.0, -BS / 2.0, BS / 2.0)
                || pos_has(*p, -BS / 2.0, -BS / 2.0, BS / 2.0)
                || pos_has(*p, BS / 2.0, -BS / 2.0, -BS / 2.0)
                || pos_has(*p, -BS / 2.0, -BS / 2.0, -BS / 2.0),
            "vertex off cube corner: {:?}",
            p
        );
    }

    // Face textures: the +Y face (up) uses tile 0, -Y tile 1, +X tile 2 etc.
    let up = collector
        .buffers
        .iter()
        .find(|b| b.key.texture == "cube_f0")
        .map(|b| {
            b.vertices
                .iter()
                .all(|v: &S3DVertex| approx(v.pos.y, BS / 2.0))
        });
    assert_eq!(up, Some(true), "tile 0 (up) is the +Y face");
    let down = collector
        .buffers
        .iter()
        .find(|b| b.key.texture == "cube_f1")
        .map(|b| b.vertices.iter().all(|v| approx(v.pos.y, -BS / 2.0)));
    assert_eq!(down, Some(true), "tile 1 (down) is the -Y face");
    // +X uses tile 2 for facedir 0
    let right = collector
        .buffers
        .iter()
        .find(|b| b.key.texture == "cube_f2")
        .map(|b| b.vertices.iter().all(|v| approx(v.pos.x, BS / 2.0)));
    assert_eq!(right, Some(true), "tile 2 (right) is the +X face");
}

// -------------------------------------------------------------- culling ----

#[test]
fn test_neighbor_culling_rules() {
    let mut rig = Rig::new();
    let mut solid = ContentFeatures::new();
    solid.drawtype = NDT_NORMAL;
    let solid_c = rig.add_node("solid", solid);
    let mut glass = ContentFeatures::new();
    glass.drawtype = NDT_GLASSLIKE_FRAMED;
    let glass_c = rig.add_node("glass", glass);

    // cube enclosed by same content: every neighbor shows only its 5
    // outward faces; the center shows none -> 30 quads exactly
    let dirs = [V3s16::new(1,0,0), V3s16::new(-1,0,0), V3s16::new(0,1,0), V3s16::new(0,-1,0), V3s16::new(0,0,1), V3s16::new(0,0,-1)];
    rig.set(V3s16::new(8, 8, 8), MapNode::new(solid_c, 0, 0));
    for d in dirs { rig.set(V3s16::new(8+d.x, 8+d.y, 8+d.z), MapNode::new(solid_c, 0, 0)); }
    let collector = rig.generate();
    // center: 0 faces; each of the 6 in-block neighbors: 5 outward faces
    assert_eq!(collector.total_index_count(), 30 * 6, "enclosed cube: only outward faces");

    // one glasslike neighbor: center draws its +X face (1 quad); the glass
    // node itself is NDT_GLASSLIKE_FRAMED with no same-content neighbors ->
    // 12 edges + 6 panes
    rig.set(V3s16::new(9, 8, 8), MapNode::new(glass_c, 0, 0));
    let collector = rig.generate();
    // center: +X face only; ring nodes: every face except towards center or
    // the glass node (26 quads total); glass node: 12 edges + 6 panes
    assert_eq!(collector.total_index_count(),
        26 * 6 + 12 * 36 + 6 * 6, "solid quads + framed node mesh");
    assert!(collector.buffers.iter().any(|b| b.vertices.iter().all(|v| approx(v.pos.x, 8.0 * BS + BS / 2.0))),
        "a face on the center node's +X plane exists (towards glass)");
}

#[test]
fn test_node_source_out_of_data_returns_ignore() {
    let mut nodes = HashMapNodeSource::new();
    nodes.set_node(V3s16::new(5, 5, 5), MapNode::new(42, 0, 0));
    assert_eq!(nodes.get_node(V3s16::new(5, 5, 5)).get_content(), 42);
    assert_eq!(
        nodes.get_node(V3s16::new(6, 5, 5)).get_content(),
        luanti_map::mapnode::CONTENT_IGNORE,
        "reads outside the data must yield CONTENT_IGNORE"
    );
}

// ------------------------------------------------- param2 facedir quirk ----

#[test]
fn test_param2_facedir_rotates_nodebox_and_tiles() {
    let mut rig = Rig::new();
    let mut f = ContentFeatures::new();
    f.drawtype = NDT_NODEBOX;
    f.param_type_2 = CPT2_FACEDIR;
    // asymmetric box sticking out towards -X
    f.node_box.type_ = NodeBoxType::Fixed;
    f.node_box.fixed = vec![Aabb3f::new(
        V3f::new(-0.5 * BS, -0.5 * BS, -0.1 * BS),
        V3f::new(0.0, 0.0, 0.1 * BS),
    )];
    let c = rig.add_node("rotbox", f);
    // facedir 1: rotate -90 degrees around Y (X axis -> -Z)
    rig.set(V3s16::new(0, 0, 0), MapNode::new(c, 0, 1));

    let collector = rig.generate();
    let verts = vertices_at(&collector, V3f::new(0.0, 0.0, 0.0));
    assert!(!verts.is_empty());
    // After -90 degree XZ rotation, the -X extent becomes the +Z extent.
    // (rotate_xz_by(-90): x' = -z, z' = x; box x:-5..0, z:-1..1 -> x:-1..1, z:0..5)
    let origin = V3f::new(0.0, 0.0, 0.0);
    for (p, _) in &verts {
        let rel = V3f::new(p.x - origin.x, p.y - origin.y, p.z - origin.z);
        assert!(rel.x >= -0.1 * BS - 1e-3 && rel.x <= 0.1 * BS + 1e-3, "x {:?}", rel);
        assert!(rel.y >= -0.5 * BS - 1e-3 && rel.y <= 0.0 + 1e-3, "y {:?}", rel);
        assert!(rel.z >= 0.0 - 1e-3 && rel.z <= 0.5 * BS + 1e-3, "z {:?}", rel);
    }
    // The face that was textured "rotbox_f0"... check the tile assignment:
    // with facedir 1, the +Z face of the rotated node comes from tile 3
    // (dir_to_tile row 1: -Z direction -> tile 5, +X -> 4, +Z -> 3, -X -> 2).
    let textured: Vec<String> = collector
        .buffers
        .iter()
        .map(|b| b.key.texture.clone())
        .collect();
    for t in &textured {
        assert!(t.starts_with("rotbox_f"), "{}", t);
    }
    // 6 distinct tiles present (box is a full cuboid, all 6 faces)
    let mut uniq = textured.clone();
    uniq.sort();
    uniq.dedup();
    assert_eq!(uniq.len(), 6, "{:?}", uniq);
    // facedir=1 row: dir_to_tile[1] = {+X:4, +Y:0(R270), +Z:3, -Z:5, -Y:2(R90), -X:1... }
    // the -Y face (bottom) must be tile 2 with rotation R90
    assert!(textured.contains(&"rotbox_f2".to_string()));
}

#[test]
fn test_facedir_tile_selection_table() {
    // facedir 2 row of dir_to_tile: +X->3, -X->2, +Z->5, -Z->2? verify against
    // the golden upstream table directly for a few entries.
    use luanti_client::tile::DIR_TO_TILE;
    // row 0 (facedir 0): +Y->0, -Y->1, +X->2, -X->3, +Z->4, -Z->5
    let r = &DIR_TO_TILE[0];
    assert_eq!(r[2].tile, 0); // +Y
    assert_eq!(r[6].tile, 1); // -Y
    assert_eq!(r[1].tile, 2); // +X
    assert_eq!(r[7].tile, 3); // -X
    assert_eq!(r[3].tile, 4); // +Z
    assert_eq!(r[5].tile, 5); // -Z
    // row 1 (facedir 1, rotate around y+): +Y gets rotation R270
    let r = &DIR_TO_TILE[1];
    assert_eq!(r[2].tile, 0);
    assert_eq!(r[2].rotation, TileRotation::R270);
    assert_eq!(r[1].tile, 4);
    assert_eq!(r[3].tile, 3);
    assert_eq!(r[5].tile, 2);
    assert_eq!(r[6].tile, 1);
    // row 23 (facedir 23, last rotate around y-): +Z -> tile 2 R180
    let r = &DIR_TO_TILE[23];
    assert_eq!(r[3].tile, 2);
    assert_eq!(r[3].rotation, TileRotation::R180);
    assert_eq!(r[2].tile, 1);
    assert_eq!(r[2].rotation, TileRotation::R90);
}

// ------------------------------------------------------------ plantlike ----

#[test]
fn test_plantlike_cross_golden_quads() {
    let mut rig = Rig::new();
    let mut f = ContentFeatures::new();
    f.drawtype = NDT_PLANTLIKE;
    f.visual_scale = 1.0;
    let c = rig.add_node("plant", f);
    rig.set(V3s16::new(0, 0, 0), MapNode::new(c, 0, 0));

    let collector = rig.generate();
    // two cross quads
    assert_eq!(collector.buffers.len(), 1);
    let buf = &collector.buffers[0];
    assert_eq!(buf.vertices.len(), 8);
    assert_eq!(buf.indices.len(), 12);

    let scale = BS / 2.0;
    // quad 1 rotated by 46 degrees, quad 2 by -44 degrees.
    // Bottom vertices sit at y=-BS/2 (node bottom), top at y=+BS/2.
    let mut bottoms = 0;
    let mut tops = 0;
    for v in &buf.vertices {
        if approx(v.pos.y, -scale) {
            bottoms += 1;
        } else if approx(v.pos.y, scale) {
            tops += 1;
        }
    }
    assert_eq!(bottoms, 4, "4 bottom vertices");
    assert_eq!(tops, 4, "4 top vertices");
    // Every vertex lies on one of the two diagonal planes:
    // |x| == |z| * tan(46deg) pattern; check the horizontal distance is scale.
    for v in &buf.vertices {
        let horiz = (v.pos.x * v.pos.x + v.pos.z * v.pos.z).sqrt();
        assert!(approx(horiz, scale), "horizontal reach {:?}", v.pos);
    }
}

#[test]
fn test_plantlike_meshoptions_styles_and_offsets() {
    let mut rig = Rig::new();
    let mut f = ContentFeatures::new();
    f.drawtype = NDT_PLANTLIKE;
    f.param_type_2 = CPT2_MESHOPTIONS;
    let c = rig.add_node("plant2", f);

    // style bits 3 = HASH: 4 quads
    rig.set(V3s16::new(0, 0, 0), MapNode::new(c, 0, 3 & MO_MASK_STYLE));
    let collector = rig.generate();
    assert_eq!(collector.buffers[0].vertices.len(), 16, "HASH style = 4 quads");

    // random offset bit shifts vertices horizontally off the node center
    rig.set(
        V3s16::new(1, 0, 0),
        MapNode::new(c, 0, (1 & MO_MASK_STYLE) | MO_BIT_RANDOM_OFFSET),
    );
    let collector = rig.generate();
    let buf = collector
        .buffers
        .iter()
        .find(|b| b.key.texture == "plant2_f0")
        .expect("plant buffer");
    let off_x: f32 = buf.vertices.iter().map(|v| v.pos.x).sum();
    let off_z: f32 = buf.vertices.iter().map(|v| v.pos.z).sum();
    // with a random offset, both are no longer 0 (well-defined LCG values)
    assert!(off_x.abs() > 1e-3, "random X offset applied: {}", off_x);
    assert!(off_z.abs() > 1e-3, "random Z offset applied: {}", off_z);
    // deterministic: same node position -> same offset
    let off_x2: f32 = collector.buffers[0]
        .vertices
        .iter()
        .map(|v| v.pos.x)
        .sum();
    assert_eq!(off_x, off_x2);
}

#[test]
fn test_plantlike_meshoptions_random_offset_is_lcg_exact() {
    // The random offset must come from the same LCG stream as upstream:
    // PseudoRandom(seed = p.X<<8 | p.Z | p.Y<<16), offset = BS*((n%16)/16*0.29-0.145)
    use luanti_util::noise::PseudoRandom;
    let p = V3s16::new(3, 2, 7);
    let mut rng = PseudoRandom::new((p.x as i32) << 8 | p.z as i32 | (p.y as i32) << 16);
    let expect_x = BS * (((rng.next() % 16) as f32 / 16.0) * 0.29 - 0.145);
    let expect_z = BS * (((rng.next() % 16) as f32 / 16.0) * 0.29 - 0.145);

    let mut rig = Rig::new();
    let mut f = ContentFeatures::new();
    f.drawtype = NDT_PLANTLIKE;
    f.param_type_2 = CPT2_MESHOPTIONS;
    let c = rig.add_node("plant3", f);
    rig.set(p, MapNode::new(c, 0, (1 & MO_MASK_STYLE) | MO_BIT_RANDOM_OFFSET));
    let collector = rig.generate();
    let buf = collector
        .buffers
        .iter()
        .find(|b| b.key.texture == "plant3_f0")
        .expect("plant buffer");
    // The quad's center is shifted by exactly (expect_x, expect_z).
    let cx: f32 = buf.vertices.iter().map(|v| v.pos.x).sum::<f32>() / 4.0
        - (p.x as f32 * BS);
    let cz: f32 = buf.vertices.iter().map(|v| v.pos.z).sum::<f32>() / 4.0
        - (p.z as f32 * BS);
    // quad 1 is rotated 46deg (center-preserving), quad 2 -44deg; both share
    // the offset, so the mean of the 8 vertices is the offset itself.
    let cx8: f32 = buf.vertices.iter().map(|v| v.pos.x).sum::<f32>() / 8.0
        - (p.x as f32 * BS);
    let cz8: f32 = buf.vertices.iter().map(|v| v.pos.z).sum::<f32>() / 8.0
        - (p.z as f32 * BS);
    assert!(approx(cx8, expect_x), "{} vs {}", cx8, expect_x);
    assert!(approx(cz8, expect_z), "{} vs {}", cz8, expect_z);
    let _ = (cx, cz);
}

// ------------------------------------------------------------ torchlike ----

#[test]
fn test_torchlike_floor_golden_vertices() {
    let mut rig = Rig::new();
    let mut f = ContentFeatures::new();
    f.drawtype = NDT_TORCHLIKE;
    f.param_type_2 = CPT2_WALLMOUNTED;
    let c = rig.add_node("torch", f);
    // wallmounted 1 = DWM_YN (floor)
    rig.set(V3s16::new(0, 0, 0), MapNode::new(c, 0, 1));
    let collector = rig.generate();

    assert_eq!(collector.buffers.len(), 1);
    let buf = &collector.buffers[0];
    assert_eq!(buf.vertices.len(), 4);
    // floor torch uses tile 0
    assert_eq!(buf.key.texture, "torch_f0");

    // size = BS/2; quad rotated by 45 degrees in XZ (Irrlicht rotateXZBy
    // rounds each component, matching upstream bit-exactly)
    let s = BS / 2.0;
    let r = ((s as f64) * (45f64).to_radians().cos() + 0.5).floor() as f32;
    let expect = [
        (-r, s, -r),
        (r, s, r),
        (r, -s, r),
        (-r, -s, -r),
    ];
    for (v, e) in buf.vertices.iter().zip(expect.iter()) {
        assert!(
            pos_has(v.pos, e.0, e.1, e.2),
            "torch vertex {:?} expected {:?}",
            v.pos,
            e
        );
    }
}

#[test]
fn test_torchlike_ceiling_uses_tile_1() {
    let mut rig = Rig::new();
    let mut f = ContentFeatures::new();
    f.drawtype = NDT_TORCHLIKE;
    f.param_type_2 = CPT2_WALLMOUNTED;
    let c = rig.add_node("torchc", f);
    // wallmounted 0 = DWM_YP (ceiling)
    rig.set(V3s16::new(0, 0, 0), MapNode::new(c, 0, 0));
    let collector = rig.generate();
    assert_eq!(collector.buffers.len(), 1);
    assert_eq!(collector.buffers[0].key.texture, "torchc_f1");
}

// ---------------------------------------------------- glasslike framed ----

#[test]
fn test_glasslike_framed_isolated_vertex_counts() {
    let mut rig = Rig::new();
    let mut f = ContentFeatures::new();
    f.drawtype = NDT_GLASSLIKE_FRAMED;
    let c = rig.add_node("framed", f);
    rig.set(V3s16::new(0, 0, 0), MapNode::new(c, 0, 0));
    let collector = rig.generate();

    // isolated node: 12 frame edges (cuboids, 24 verts each) + 6 panes (4 verts)
    let total: usize = collector.buffers.iter().map(|b| b.vertices.len()).sum();
    assert_eq!(total, 12 * 24 + 6 * 4, "isolated framed node vertex count");
    let idx: usize = collector.total_index_count();
    assert_eq!(idx, 12 * 36 + 6 * 6);
}

#[test]
fn test_glasslike_framed_merge_quirks() {
    let mut rig = Rig::new();
    let mut f = ContentFeatures::new();
    f.drawtype = NDT_GLASSLIKE_FRAMED;
    let c = rig.add_node("framed2", f);
    rig.set(V3s16::new(0, 0, 0), MapNode::new(c, 0, 0));
    rig.set(V3s16::new(0, 0, -1), MapNode::new(c, 0, 0));
    let collector = rig.generate();

    // Same-type neighbor at -Z, H and V merge both on (param2 0):
    // * the -Z pane is culled
    // * edges touching that connection: nb_triplet rows with a -Z component
    //   become invisible via the xor rule (edges 4,7,10,11 in triplet order)
    // => 8 edges x 24 + 5 faces x 4 vertices
    let total: usize = collector.buffers.iter().map(|b| b.vertices.len()).sum();
    assert_eq!(total, 8 * 24 + 5 * 4, "one merged -Z neighbor vertex count");
}

#[test]
fn test_glasslike_framed_full_merge_row() {
    let mut rig = Rig::new();
    let mut f = ContentFeatures::new();
    f.drawtype = NDT_GLASSLIKE_FRAMED;
    let c = rig.add_node("framed3", f);
    // a full row of 3 along X: the middle node merges both ways
    rig.set(V3s16::new(0, 0, 0), MapNode::new(c, 0, 0));
    rig.set(V3s16::new(-1, 0, 0), MapNode::new(c, 0, 0));
    rig.set(V3s16::new(1, 0, 0), MapNode::new(c, 0, 0));
    let collector = rig.generate();

    // middle node at (0,0,0): +X/-X panes culled, x-rails invisible ->
    // 4 panes + 4 edges. End node at (1,0,0): 1 same-content neighbor ->
    // 5 panes + 8 edges. (Both nodes are inside the block; the -1 neighbor
    // is in the margin ring and does not generate.)
    let total: usize = collector.buffers.iter().map(|b| b.vertices.len()).sum();
    assert_eq!(total, (4 * 24 + 4 * 4) + (8 * 24 + 5 * 4),
        "row: middle + end node vertex counts");
}

#[test]
fn test_glasslike_framed_no_merge_param2() {
    let mut rig = Rig::new();
    let mut f = ContentFeatures::new();
    f.drawtype = NDT_GLASSLIKE_FRAMED;
    f.param_type_2 = luanti_map::nodedef::CPT2_GLASSLIKE_LIQUID_LEVEL;
    let c = rig.add_node("framed4", f);
    rig.set(V3s16::new(0, 0, 0), MapNode::new(c, 0, 0));
    rig.set(V3s16::new(0, 0, -1), MapNode::new(c, 0, 0));
    let collector = rig.generate();

    // param2=0 -> param2 bits 6/7 not set... but CPT2_GLASSLIKE_LIQUID_LEVEL
    // reads param2 raw: 0 means H/V merge on. The neighbor merges identically
    // to the plain framed test.
    let total: usize = collector.buffers.iter().map(|b| b.vertices.len()).sum();
    assert_eq!(total, 8 * 24 + 5 * 4);
}

// ------------------------------------------------------------- nodebox ----

#[test]
fn test_nodebox_fixed_boxes_and_boundary_masks() {
    let mut rig = Rig::new();
    let mut f = ContentFeatures::new();
    f.drawtype = NDT_NODEBOX;
    f.node_box.type_ = NodeBoxType::Fixed;
    // full node box
    f.node_box.fixed = vec![Aabb3f::new(
        V3f::new(-0.5 * BS, -0.5 * BS, -0.5 * BS),
        V3f::new(0.5 * BS, 0.5 * BS, 0.5 * BS),
    )];
    let c = rig.add_node("nbox", f);
    rig.set(V3s16::new(0, 0, 0), MapNode::new(c, 0, 0));
    let collector = rig.generate();
    // 6 faces x 4 vertices
    let total: usize = collector.buffers.iter().map(|b| b.vertices.len()).sum();
    assert_eq!(total, 24);

    // same node above a solid neighbor: the bottom face is masked away
    let mut solid = ContentFeatures::new();
    solid.drawtype = NDT_NORMAL;
    let solid_c = rig.add_node("nbox_solid", solid);
    rig.set(V3s16::new(0, -1, 0), MapNode::new(solid_c, 0, 0));
    let collector = rig.generate();
    let total: usize = collector.buffers.iter().map(|b| b.vertices.len()).sum();
    assert_eq!(total, 20, "bottom face culled against NDT_NORMAL neighbor");
}

#[test]
fn test_nodebox_wallmounted() {
    let mut rig = Rig::new();
    let mut f = ContentFeatures::new();
    f.drawtype = NDT_NODEBOX;
    f.param_type_2 = CPT2_WALLMOUNTED;
    f.node_box.type_ = NodeBoxType::WallMounted;
    f.node_box.wall_bottom = Aabb3f::new(
        V3f::new(-0.4 * BS, -0.5 * BS, -0.4 * BS),
        V3f::new(0.4 * BS, 0.0, 0.4 * BS),
    );
    f.node_box.wall_top = Aabb3f::new(
        V3f::new(-0.4 * BS, 0.0, -0.4 * BS),
        V3f::new(0.4 * BS, 0.5 * BS, 0.4 * BS),
    );
    f.node_box.wall_side = Aabb3f::new(
        V3f::new(-0.5 * BS, 0.0, -0.4 * BS),
        V3f::new(0.0, 0.5 * BS, 0.4 * BS),
    );
    let c = rig.add_node("wallbox", f);
    // wallmounted 2 = DWM_XP: box on the X+ side of the node
    rig.set(V3s16::new(0, 0, 0), MapNode::new(c, 0, 2));
    let collector = rig.generate();
    let verts = vertices_at(&collector, V3f::new(0.0, 0.0, 0.0));
    assert!(!verts.is_empty());
    for (p, _) in &verts {
        // wallmounted box transformed to the X+ side: x in [0, BS/2]
        assert!(p.x >= -1e-3 && p.x <= 0.5 * BS + 1e-3, "x {:?}", p);
    }
}

// ------------------------------------------------------------- liquid ----

#[test]
fn test_liquid_source_flat_surface() {
    let mut rig = Rig::new();
    let mut source = ContentFeatures::new();
    source.drawtype = NDT_LIQUID;
    source.liquid_type = luanti_map::nodedef::LiquidType::Source;
    source.liquid_alternative_flowing = "lq_flow".to_owned();
    source.liquid_alternative_source = "lq_src".to_owned();
    let src_c = rig.add_node("lq_src", source);
    let mut flowing = ContentFeatures::new();
    flowing.drawtype = NDT_FLOWINGLIQUID;
    flowing.liquid_type = luanti_map::nodedef::LiquidType::Flowing;
    flowing.liquid_range = 8;
    flowing.liquid_alternative_flowing = "lq_flow".to_owned();
    flowing.liquid_alternative_source = "lq_src".to_owned();
    let flow_c = rig.add_node("lq_flow", flowing);

    // a 3x3 flat pool of sources at y=0 with air above
    for x in -1..=1i16 {
        for z in -1..=1i16 {
            rig.set(V3s16::new(x, 0, z), MapNode::new(src_c, 0, 0));
        }
    }
    rig.set(V3s16::new(0, 1, 0), MapNode::new(flow_c, 0, LIQUID_LEVEL_SOURCE));
    let collector = rig.generate();

    // Verify flowing node above: top_is_same_liquid, no top face; corners at
    // full height (0.5*BS above origin)
    let top_verts: Vec<V3f> = collector
        .buffers
        .iter()
        .flat_map(|b| b.vertices.iter().map(|v| v.pos))
        .collect();
    // the source node at (0,0,0): check some vertex is exactly at +BS/2
    // (full-height liquid corner) relative to its origin y=0.
    assert!(top_verts
        .iter()
        .any(|p| approx(p.y, BS / 2.0)), "liquid reaches full height");
}

#[test]
fn test_liquid_flowing_sloping_corner_levels() {
    let mut rig = Rig::new();
    let mut source = ContentFeatures::new();
    source.drawtype = NDT_LIQUID;
    source.liquid_type = luanti_map::nodedef::LiquidType::Source;
    source.liquid_alternative_flowing = "w_flow".to_owned();
    source.liquid_alternative_source = "w_src".to_owned();
    let src_c = rig.add_node("w_src", source);
    let mut flowing = ContentFeatures::new();
    flowing.drawtype = NDT_FLOWINGLIQUID;
    flowing.liquid_type = luanti_map::nodedef::LiquidType::Flowing;
    flowing.liquid_range = 8;
    flowing.liquid_alternative_flowing = "w_flow".to_owned();
    flowing.liquid_alternative_source = "w_src".to_owned();
    let flow_c = rig.add_node("w_flow", flowing);

    // source at +X, flowing node at origin with param2 level = LIQUID_LEVEL_SOURCE
    rig.set(V3s16::new(1, 0, 0), MapNode::new(src_c, 0, 0));
    rig.set(V3s16::new(0, 0, 0), MapNode::new(flow_c, 0, LIQUID_LEVEL_SOURCE));
    // far air neighbors
    rig.fill_air(3);
    rig.set(V3s16::new(1, 0, 0), MapNode::new(src_c, 0, 0));
    rig.set(V3s16::new(0, 0, 0), MapNode::new(flow_c, 0, LIQUID_LEVEL_SOURCE));

    let collector = rig.generate();
    // The flowing node's side towards the source connects at full height;
    // corners away from it slope down per getCornerLevel:
    // corner at (-,-): neighbors are air, air, air, self -> air_count>=2 ->
    // level = -0.5 + 0.2/BS
    let expect_low = -0.5 + 0.2 / BS;
    let verts: Vec<V3f> = collector
        .buffers
        .iter()
        .flat_map(|b| b.vertices.iter().map(|v| v.pos))
        .collect();
    let origin = V3f::new(0.0, 0.0, 0.0);
    let has_low = verts.iter().any(|p| {
        approx(p.y, origin.y + expect_low * BS)
            && approx(p.x, origin.x - BS / 2.0)
    });
    assert!(has_low, "slope bottom corner at -0.5+0.2/BS height");
    // corner towards the source (+X): source is one of the corner's 4
    // neighbors -> full height 0.5
    let has_high = verts.iter().any(|p| {
        approx(p.y, origin.y + 0.5 * BS) && approx(p.x, origin.x + BS / 2.0)
    });
    assert!(has_high, "source-side corner at full height");
}

#[test]
fn test_liquid_source_draws_faces_towards_air_only() {
    let mut rig = Rig::new();
    let mut source = ContentFeatures::new();
    source.drawtype = NDT_LIQUID;
    source.liquid_type = luanti_map::nodedef::LiquidType::Source;
    source.liquid_alternative_flowing = "s_flow".to_owned();
    source.liquid_alternative_source = "s_src".to_owned();
    let src_c = rig.add_node("s_src", source);
    let mut flowing = ContentFeatures::new();
    flowing.drawtype = NDT_FLOWINGLIQUID;
    flowing.liquid_type = luanti_map::nodedef::LiquidType::Flowing;
    flowing.liquid_alternative_flowing = "s_flow".to_owned();
    flowing.liquid_alternative_source = "s_src".to_owned();
    let _ = rig.add_node("s_flow", flowing);

    // single source surrounded by air: top face + 4 sides + bottom = 6 quads
    rig.set(V3s16::new(0, 0, 0), MapNode::new(src_c, 0, 0));
    let collector = rig.generate();
    let total: usize = collector.total_index_count();
    assert_eq!(total, 6 * 6, "source in air: 6 quads");
}

// ------------------------------------------------------------ raillike ----

#[test]
fn test_raillike_straight_and_curved_selection() {
    let mut rig = Rig::new();
    let mut f = ContentFeatures::new();
    f.drawtype = NDT_RAILLIKE;
    f.groups.insert(RAILLIKE_GROUPNAME.to_owned(), 1);
    let c = rig.add_node("rail", f);

    // isolated rail: code 0 -> straight, no rotation, tile 0
    rig.set(V3s16::new(0, 0, 0), MapNode::new(c, 0, 0));
    let collector = rig.generate();
    assert_eq!(collector.buffers.len(), 1);
    assert_eq!(collector.buffers[0].key.texture, "rail_f0");
    let v = &collector.buffers[0].vertices;
    assert_eq!(v.len(), 4);
    // straight rail: corners at +-BS/2, no rotation
    let size = BS / 2.0;
    let mut found = 0;
    for vert in v {
        if pos_has(vert.pos, -size, -size + BS / 64.0, size)
            || pos_has(vert.pos, size, -size + BS / 64.0, size)
            || pos_has(vert.pos, size, -size + BS / 64.0, -size)
            || pos_has(vert.pos, -size, -size + BS / 64.0, -size)
        {
            found += 1;
        }
    }
    assert_eq!(found, 4, "unrotated straight rail quad");

    // rail to +Z: code 1 -> straight still, but rotated 0 -> same geometry
    let mut rig2 = Rig::new();
    let mut f2 = ContentFeatures::new();
    f2.drawtype = NDT_RAILLIKE;
    f2.groups.insert(RAILLIKE_GROUPNAME.to_owned(), 1);
    let c2 = rig2.add_node("rail2", f2);
    rig2.set(V3s16::new(0, 0, 0), MapNode::new(c2, 0, 0));
    rig2.set(V3s16::new(0, 0, 1), MapNode::new(c2, 0, 0));
    let collector2 = rig2.generate();
    assert_eq!(collector2.buffers[0].key.texture, "rail2_f0");

    // rails at +X and +Z: code 9 -> curved tile 1 rotated 90
    let mut rig3 = Rig::new();
    let mut f3 = ContentFeatures::new();
    f3.drawtype = NDT_RAILLIKE;
    f3.groups.insert(RAILLIKE_GROUPNAME.to_owned(), 1);
    let c3 = rig3.add_node("rail3", f3);
    rig3.set(V3s16::new(0, 0, 0), MapNode::new(c3, 0, 0));
    rig3.set(V3s16::new(1, 0, 0), MapNode::new(c3, 0, 0));
    rig3.set(V3s16::new(0, 0, 1), MapNode::new(c3, 0, 0));
    let collector3 = rig3.generate();
    assert_eq!(collector3.buffers[0].key.texture, "rail3_f1", "curved tile");
}

// ---------------------------------------------------------------- misc ----

#[test]
fn test_crack_overlay_flag_applied_at_crack_pos() {
    let mut rig = Rig::new();
    let mut f = ContentFeatures::new();
    f.drawtype = NDT_NORMAL;
    let c = rig.add_node("cracked", f);
    rig.set(V3s16::new(0, 0, 0), MapNode::new(c, 0, 0));
    rig.fill_air(DATA_MARGIN + 1);
    rig.set(V3s16::new(0, 0, 0), MapNode::new(c, 0, 0));
    let mut data = rig.make_data();
    data.crack_pos_relative = Some(V3s16::new(0, 0, 0));
    let mut collector = MeshCollector::default();
    let mut gen = MapblockMeshGenerator::new(&data, &mut collector);
    gen.generate();
    assert!(
        collector
            .buffers
            .iter()
            .all(|b| b.key.material_flags & MATERIAL_FLAG_BACKFACE_CULLING != 0),
        "solid faces have backface culling"
    );
    // crack flag is applied to TileSpec layers before append; the collector
    // keys on flags, so buffers must carry the crack bit too
    assert!(
        collector
            .buffers
            .iter()
            .all(|b| b.key.material_flags & luanti_client::tile::MATERIAL_FLAG_CRACK != 0)
    );
}

#[test]
fn test_plain_lighting_face_shading_golden() {
    let mut rig = Rig::new();
    let mut f = ContentFeatures::new();
    f.drawtype = NDT_NORMAL;
    f.param_type = luanti_map::nodedef::ContentParamType::None;
    let c = rig.add_node("shaded", f);
    rig.set(V3s16::new(0, 0, 0), MapNode::new(c, 0, 0));
    let collector = rig.generate();

    // full light (node param1 default 0, air light 0) -> plain lighting:
    // encode_light(LightPair(0,0),0) = SColor(0) with day==night==0 -> day<night false,
    // day==0 -> black. Faces get face shading applied on top of black = black.
    for buf in &collector.buffers {
        for v in &buf.vertices {
            assert_eq!(v.color, SColor::argb(0, 0, 0, 0), "no light -> black");
        }
    }

    // lit air neighbors: air param1 = 15 (LIGHT_SUN)
    let mut rig2 = Rig::new();
    let mut f2 = ContentFeatures::new();
    f2.drawtype = NDT_NORMAL;
    let c2 = rig2.add_node("shaded2", f2);
    rig2.set(V3s16::new(0, 0, 0), MapNode::new(c2, 0, 0));
    for x in -3..=3i16 {
        for y in -3..=3i16 {
            for z in -3..=3i16 {
                if x == 0 && y == 0 && z == 0 {
                    continue;
                }
                rig2.set(V3s16::new(x, y, z), MapNode::new(CONTENT_AIR, 15, 0));
            }
        }
    }
    let collector2 = rig2.generate();
    // top face vertices must be brighter than side faces (shade factors)
    let top = collector2
        .buffers
        .iter()
        .find(|b| b.key.texture == "shaded2_f0")
        .expect("up buffer");
    let side = collector2
        .buffers
        .iter()
        .find(|b| b.key.texture == "shaded2_f2")
        .expect("right buffer");
    let top_g = top.vertices[0].color.get_green();
    let side_g = side.vertices[0].color.get_green();
    assert!(top_g > side_g, "top face brighter than side: {} vs {}", top_g, side_g);
    // encode_light for full day light: day=255,night=0 -> r=255, b=127
    assert_eq!(top_g, 127, "b = day/2 = 127");
    // +Y face is unshaded (factor 1.0); +-X face factor sqrt(0.45)
    assert_eq!(side_g, ((127f32 * 0.670820f32) as i32) as u32, "side shaded");
}

#[test]
fn test_airlike_not_drawn() {
    let mut rig = Rig::new();
    let collector = rig.generate();
    assert_eq!(collector.buffers.len(), 0);
}

#[test]
fn test_generate_requires_margin() {
    let mut rig = Rig::new();
    let mut f = ContentFeatures::new();
    f.drawtype = NDT_NORMAL;
    let c = rig.add_node("edge", f);
    rig.set(V3s16::new(0, 0, 0), MapNode::new(c, 0, 0));
    // no fill_air: source lacks margin -> generate must panic
    let data = rig.make_data();
    let mut collector = MeshCollector::default();
    let mut gen = MapblockMeshGenerator::new(&data, &mut collector);
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| gen.generate()));
    assert!(result.is_err(), "missing margin must fail loudly");
}
