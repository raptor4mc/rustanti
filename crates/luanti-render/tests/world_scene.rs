/*
 * luanti-render — headless world-render wave test.
 * Copyright (C) 2026 the Luanti Rust port contributors
 * SPDX-License-Identifier: LGPL-2.1-or-later
 */

//! End-to-end vertical slice: real terrain (mapgen), real content meshes
//! (content_mapblock pipeline over the generated map), a world shader pair,
//! and an offscreen render through the real Vulkan (llvmpipe) and OpenGL
//! (EGL surfaceless llvmpipe) device paths with pixel readback and PNG
//! screenshots.
//!
//! Skipped (with a printed reason) when the machine has no working driver.

#![cfg(test)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::field_reassign_with_default)]

use luanti_client::content_mapblock::MapblockMeshGenerator;
use luanti_client::mesh_collector::MeshCollector;
use luanti_client::meshgen_data::{HashMapNodeSource, MeshMakeData, NodeSource};
use luanti_irr::{Matrix4, Vector3d};
use luanti_map::irr_math::{V3f, V3s16};
use luanti_map::mapgen::{chunk_bounds, init_vmanip, make_test_nodedef, register_solid_node, BlockMakeData};
use luanti_map::mapnode::MapNode;
use luanti_map::mapgen_v5::{MapgenV5, MapgenV5Params};
use luanti_map::nodedef::{
    ContentFeatures, NodeDefManager, LiquidType, NDT_FLOWINGLIQUID, NDT_LIQUID,
};
use luanti_map::voxel::VoxelManipulator;
use luanti_util::numeric::MAP_BLOCKSIZE;
use luanti_util::settings::Settings;

const SEED: i32 = 40_210_977;
const WATER_LEVEL: i16 = 1;
/// 3x3 mapblocks horizontally, 2 vertically around the origin.
const BLOCKS_X: i16 = 3;
const BLOCKS_Y: i16 = 2;
const BLOCKS_Z: i16 = 3;
const WIDTH: u32 = 320;
const HEIGHT: u32 = 240;
/// Sky/fog color (soft daylight blue).
const SKY: [f32; 3] = [0.62, 0.78, 0.95];
const FOG_START: f32 = 500.0;
const FOG_TRANSITION: f32 = 1200.0;

// ---------------------------------------------------------------------------
// Terrain: mapgen v5 over a 3x2x3 block area, then driver-side biome dressing
// (stone surface -> grass, shallow stone -> dirt) — the mapgen's own biome
// ground decoration is a later mapgen slice, and the mesh pipeline does not
// bake nodedef base colors yet, so the driver maps node ids to colors.
// ---------------------------------------------------------------------------

fn world_nodedef() -> NodeDefManager {
    let mut ndef = make_test_nodedef();
    register_solid_node(&mut ndef, "mapgen_dirt");
    register_solid_node(&mut ndef, "mapgen_grass");

    // Water needs its flowing/source alternatives wired for the liquid
    // draw path, plus per-face tile names so mesh buffers carry the node
    // name (the driver maps those names to colors — see vertex_color_for).
    decorate(&mut ndef, "mapgen_stone", false);
    decorate(&mut ndef, "mapgen_dirt", false);
    decorate(&mut ndef, "mapgen_grass", false);
    decorate(&mut ndef, "mapgen_water_source", true);
    decorate(&mut ndef, "mapgen_water_flowing", true);
    ndef
}

/// Re-register `name` with per-face tile names `name_f0..f5` and, for
/// liquids, the flowing/source alternative wiring (registers
/// `mapgen_water_flowing` as the flowing variant of the source).
fn decorate(ndef: &mut NodeDefManager, name: &str, liquid: bool) {
    let id = ndef.get_id(name).unwrap_or_else(|| panic!("{name} not registered"));
    let mut f = ndef.get(id).clone();
    for (i, td) in f.tiledef.iter_mut().enumerate() {
        td.name = format!("{name}_f{i}");
    }
    for td in f.tiledef_special.iter_mut() {
        td.name = format!("{name}_special");
    }
    if liquid {
        f.drawtype = NDT_LIQUID;
        f.liquid_type = LiquidType::Source;
        f.liquid_alternative_source = "mapgen_water_source".to_owned();
        f.liquid_alternative_flowing = "mapgen_water_flowing".to_owned();
    }
    ndef.set(name, f);

    if liquid {
        // The flowing companion node (NDT_FLOWINGLIQUID).
        let mut flow = ContentFeatures::new();
        flow.name = "mapgen_water_flowing".to_owned();
        flow.drawtype = NDT_FLOWINGLIQUID;
        flow.liquid_type = LiquidType::Flowing;
        flow.liquid_range = 8;
        flow.liquid_alternative_source = "mapgen_water_source".to_owned();
        flow.liquid_alternative_flowing = "mapgen_water_flowing".to_owned();
        for (i, td) in flow.tiledef.iter_mut().enumerate() {
            td.name = format!("mapgen_water_flowing_f{i}");
        }
        ndef.set("mapgen_water_flowing", flow);
    }
}

/// Generate terrain and return the filled node source + driver nodedef.
/// Also performs the grass/dirt surface dressing.
fn generate_world() -> (NodeDefManager, HashMapNodeSource, V3s16, V3s16, i16) {
    let ndef = world_nodedef();
    // Gentle rolling terrain that stays inside the 3x2x3 block window
    // (default v5 params produce mountains far above the window).
    let params = MapgenV5Params {
        np_height: luanti_util::noise::NoiseParams::new(
            4.0, 1.5, luanti_util::vector::Vector3::new(100.0, 100.0, 100.0), 84174, 3, 0.5, 2.0, 0,
        ),
        np_ground: luanti_util::noise::NoiseParams::new(
            0.0, 8.0, luanti_util::vector::Vector3::new(45.0, 45.0, 45.0), 983240, 3, 0.55, 2.0,
            0x02,
        ),
        ..MapgenV5Params::default()
    };
    let mut mg = MapgenV5::new(
        &params,
        &ndef,
        SEED,
        WATER_LEVEL,
        0,
        V3s16::new(
            BLOCKS_X * MAP_BLOCKSIZE,
            BLOCKS_Y * MAP_BLOCKSIZE,
            BLOCKS_Z * MAP_BLOCKSIZE,
        ),
    )
    .unwrap_or_else(|e| panic!("mapgen v5 init: {e}"));

    let block_min = V3s16::new(0, 0, 0);
    let block_max = V3s16::new(BLOCKS_X - 1, BLOCKS_Y - 1, BLOCKS_Z - 1);
    let (nmin, nmax, fmin, fmax) = chunk_bounds(block_min, block_max);
    let mut vm = VoxelManipulator::new();
    init_vmanip(&mut vm, fmin, fmax);
    let mut data = BlockMakeData::new(&mut vm, &ndef, block_min, block_max);
    let _ssm = mg.make_chunk(&mut data);

    // Copy the emerged volume into the pure node source (CONTENT_IGNORE at
    // the fringe of the emerge margin behaves like air for meshing).
    let stone = ndef.get_id("mapgen_stone").unwrap();
    let water = ndef.get_id("mapgen_water_source").unwrap();
    let air = ndef.get_id("air").unwrap();
    let grass = ndef.get_id("mapgen_grass").unwrap();
    let dirt = ndef.get_id("mapgen_dirt").unwrap();
    let mut src = HashMapNodeSource::new();
    for x in fmin.x..=fmax.x {
        for y in fmin.y..=fmax.y {
            for z in fmin.z..=fmax.z {
                let p = V3s16::new(x, y, z);
                let n = vm.get_node_no_ex_no_emerge(p);
                let c = n.get_content();
                let mapped = if c == luanti_map::mapnode::CONTENT_IGNORE {
                    MapNode::new(air, 0, 0)
                } else {
                    n
                };
                src.set_node(p, mapped);
            }
        }
    }

    // Driver-side dressing: exposed stone surface -> grass, next 3 nodes
    // -> dirt (below water stays bare stone).
    for x in nmin.x..=nmax.x {
        for z in nmin.z..=nmax.z {
            let mut depth = 0i16;
            for y in (nmin.y..=nmax.y).rev() {
                let p = V3s16::new(x, y, z);
                let n = src.get_node(p);
                let c = n.get_content();
                if c == air || c == water {
                    depth = 0;
                    continue;
                }
                if c == stone {
                    let repl = match depth {
                        0 => grass,
                        1..=3 => dirt,
                        _ => stone,
                    };
                    if repl != stone {
                        src.set_node(p, MapNode::new(repl, 0, 0));
                    }
                }
                depth += 1;
            }
        }
    }
    // Highest non-air, non-water node in the meshed region (world y in
    // nodes) — the camera places itself relative to the real surface.
    let mut surface_max = 0i16;
    for x in nmin.x..=nmax.x {
        for z in nmin.z..=nmax.z {
            for y in (nmin.y..=nmax.y).rev() {
                let c = src.get_node(V3s16::new(x, y, z)).get_content();
                if c != air && c != water {
                    surface_max = surface_max.max(y);
                    break;
                }
            }
        }
    }
    eprintln!("terrain surface max node y = {surface_max}");
    (ndef, src, nmin, nmax, surface_max)
}

// ---------------------------------------------------------------------------
// Meshing: content_mapblock over each block of the generated world.
// ---------------------------------------------------------------------------

/// Nodedef base colors (the mesh pipeline bakes plain-lighting shading but
/// not base colors yet — the driver maps the buffer texture key's node name
/// to the base color and multiplies in the baked shading).
fn base_color_for(texture: &str) -> [f32; 3] {
    if texture.starts_with("mapgen_grass") {
        [0.38, 0.63, 0.29] // grass green
    } else if texture.starts_with("mapgen_dirt") {
        [0.44, 0.31, 0.21] // dirt brown
    } else if texture.starts_with("mapgen_water") {
        [0.23, 0.42, 0.78] // water blue
    } else if texture.starts_with("mapgen_cobble") {
        [0.35, 0.35, 0.35]
    } else {
        [0.56, 0.56, 0.56] // stone gray
    }
}

/// Classic per-face brightness (lambert-ish), also used as a floor when the
/// mapgen's baked plain-lighting came out dark.
fn face_shade(normal: V3f) -> f32 {
    if normal.y > 0.5 {
        1.0
    } else if normal.y < -0.5 {
        0.55
    } else if normal.x.abs() > 0.5 {
        0.80
    } else {
        0.72
    }
}

struct WorldMesh {
    /// Interleaved: pos 3×f32 + color 4×f32 (stride 28).
    vertices: Vec<u8>,
    indices: Vec<u32>,
    vertex_count: usize,
    index_count: usize,
}

fn build_world_mesh(ndef: &NodeDefManager, src: &HashMapNodeSource) -> WorldMesh {
    let bs = luanti_map::nodedef::BS;
    let mut vertices: Vec<u8> = Vec::new();
    let mut indices: Vec<u32> = Vec::new();
    let mut vcount: usize = 0;

    for bx in 0..BLOCKS_X {
        for by in 0..BLOCKS_Y {
            for bz in 0..BLOCKS_Z {
                let mut data = MeshMakeData::new(ndef, src);
                data.blockpos = V3s16::new(bx, by, bz);
                data.side_length = MAP_BLOCKSIZE;
                data.smooth_lighting = false;
                assert!(
                    data.has_margin(luanti_client::content_mapblock::DATA_MARGIN),
                    "node source must cover block ({bx},{by},{bz}) plus margin"
                );
                let mut collector = MeshCollector::default();
                let mut gen = MapblockMeshGenerator::new(&data, &mut collector);
                gen.generate();

                for buf in &collector.buffers {
                    let base = base_color_for(&buf.key.texture);
                    // Mesh vertices are relative to the block origin; the
                    // generator does not add the block offset itself.
                    let off = V3f::new(
                        (bx * MAP_BLOCKSIZE) as f32 * bs,
                        (by * MAP_BLOCKSIZE) as f32 * bs,
                        (bz * MAP_BLOCKSIZE) as f32 * bs,
                    );
                    for v in &buf.vertices {
                        // Baked plain-lighting brightness (day channel) with
                        // the per-face shade as a floor.
                        let baked = v.color.get_blue() as f32 / 128.0;
                        let shade = baked.max(face_shade(v.normal)).clamp(0.35, 1.0);
                        let pos = [
                            off.x + v.pos.x,
                            off.y + v.pos.y,
                            off.z + v.pos.z,
                        ];
                        for p in pos {
                            vertices.extend_from_slice(&p.to_le_bytes());
                        }
                        for c in base.iter().map(|c| c * shade).chain([1.0f32]) {
                            vertices.extend_from_slice(&c.to_le_bytes());
                        }
                    }
                    for i in &buf.indices {
                        indices.push(vcount as u32 + u32::from(*i));
                    }
                    vcount += buf.vertices.len();
                }
            }
        }
    }
    WorldMesh {
        index_count: indices.len(),
        vertex_count: vcount,
        vertices,
        indices,
    }
}

// ---------------------------------------------------------------------------
// Camera: luanti-irr matrix4 (row-vector convention) → column-major bytes.
// ---------------------------------------------------------------------------

fn camera_mvp(surface_max_nodes: i16) -> [f32; 16] {
    let bs = luanti_map::nodedef::BS;
    // Eye ~30 nodes above the real surface and 10 nodes off the far edge,
    // pitched down toward spawn: terrain fills the lower two thirds, sky
    // strip on top. (World units are node*BS.)
    let ground = surface_max_nodes as f32 * bs;
    let eye = Vector3d::new(24.0 * bs, ground + 30.0 * bs, -10.0 * bs);
    let target = Vector3d::new(24.0 * bs, ground * 0.3, 24.0 * bs);
    let up = Vector3d::new(0.0, 1.0, 0.0);
    let mut view = Matrix4::default();
    view.build_camera_look_at_matrix_rh(&eye, &target, &up);
    let mut proj = Matrix4::default();
    let near = 10.0f32;
    let far = 4000.0f32;
    let fov_rad = 70.0f32.to_radians();
    let height = 2.0 * near * (fov_rad / 2.0).tan();
    proj.build_projection_matrix_perspective_rh(height, height, near, far, false);
    // Irrlicht's CMatrix4::mul computes (B·A)^T in row-major storage, so
    // proj.mul(&view) is exactly (view·proj)^T — and the row-major bytes of
    // that, uploaded verbatim as a column-major GLSL mat4, give the GLSL
    // matrix G with G[j][i] = data[4j+i] = (view·proj)[j][i], i.e.
    // G·v = the row-vector transform v·view·proj as a column.
    let m = proj.mul(&view);
    m.m
}

fn push_constants(surface_max_nodes: i16) -> Vec<u8> {
    let mut b = Vec::with_capacity(96);
    for v in camera_mvp(surface_max_nodes) {
        b.extend_from_slice(&v.to_le_bytes());
    }
    for v in [SKY[0], SKY[1], SKY[2], FOG_START] {
        b.extend_from_slice(&v.to_le_bytes());
    }
    for v in [FOG_TRANSITION, 0.0, 0.0, 0.0] {
        b.extend_from_slice(&v.to_le_bytes());
    }
    b
}

// GL variant of the world shaders: uniform block instead of push constants
// (same std140 layout / byte payload).
const WORLD_VERT_GLSL: &str = r#"#version 330 core
layout(location = 0) in vec3 in_pos;
layout(location = 1) in vec4 in_color;
uniform FrameData { mat4 mvp; vec4 fog; vec4 misc; };
out vec4 v_color;
out float v_dist;
void main() {
    vec4 clip = mvp * vec4(in_pos, 1.0);
    gl_Position = clip;
    v_color = in_color;
    v_dist = clip.w;
}
"#;

const WORLD_FRAG_GLSL: &str = r#"#version 330 core
in vec4 v_color;
in float v_dist;
uniform FrameData { mat4 mvp; vec4 fog; vec4 misc; };
out vec4 out_color;
void main() {
    float t = clamp((v_dist - fog.a) / max(misc.x, 1.0), 0.0, 1.0);
    out_color = vec4(mix(v_color.rgb, fog.rgb, t * t), 1.0);
}
"#;

// ---------------------------------------------------------------------------
// Analysis + PNG
// ---------------------------------------------------------------------------

fn is_sky(px: &[u8]) -> bool {
    let near = |a: u8, b: f32| ((a as f32 / 255.0) - b).abs() < 0.06;
    near(px[0], SKY[0]) && near(px[1], SKY[1]) && near(px[2], SKY[2])
}

fn analyze(pixels: &[u8], width: u32, height: u32, label: &str) {
    assert_eq!(pixels.len(), (width * height * 4) as usize, "{label} size");
    let stride = (width * 4) as usize;
    let px_at = |x: u32, y: u32| &pixels[y as usize * stride + x as usize * 4..y as usize * stride + x as usize * 4 + 4];

    // 1. Pixel variety: quantize to 6 bits/channel and count distinct
    //    non-sky colors — real terrain yields many.
    let mut palette = std::collections::HashSet::new();
    let mut sky_px = 0u32;
    let mut total = 0u32;
    for y in 0..height {
        for x in 0..width {
            let px = px_at(x, y);
            total += 1;
            if is_sky(px) {
                sky_px += 1;
            } else {
                let key = (px[0] >> 2, px[1] >> 2, px[2] >> 2);
                palette.insert(key);
            }
        }
    }
    let sky_frac = sky_px as f32 / total as f32;
    eprintln!("{label}: {total} px, sky {sky_frac:.2}, distinct non-sky colors {}", palette.len());
    assert!(
        palette.len() >= 8,
        "{label}: only {} distinct non-sky colors — terrain did not render",
        palette.len()
    );

    // 2. Sky-vs-ground sanity: the top 12% of rows are mostly sky (camera
    //    pitched 30° down leaves a sky strip above the horizon), the bottom
    //    half is mostly terrain.
    let top_rows = (height as f32 * 0.12) as u32;
    let mut top_sky = 0u32;
    let mut top_total = 0u32;
    for y in 0..top_rows {
        for x in 0..width {
            top_total += 1;
            if is_sky(px_at(x, y)) {
                top_sky += 1;
            }
        }
    }
    assert!(
        top_sky as f32 / top_total as f32 > 0.5,
        "{label}: top {top_rows} rows are not mostly sky ({} sky px / {top_total})",
        top_sky
    );
    let mut ground = 0u32;
    let mut ground_total = 0u32;
    for y in height / 2..height {
        for x in 0..width {
            ground_total += 1;
            if !is_sky(px_at(x, y)) {
                ground += 1;
            }
        }
    }
    assert!(
        ground as f32 / ground_total as f32 > 0.5,
        "{label}: bottom half is not mostly terrain ({} ground px / {ground_total})",
        ground
    );
}

// (same tiny PNG writer as tests/device_exec.rs — stored-deflate, no deps)
mod png {
    fn crc32(data: &[u8]) -> u32 {
        let mut table = [0u32; 256];
        for (i, t) in table.iter_mut().enumerate() {
            let mut c = i as u32;
            for _ in 0..8 {
                c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
            }
            *t = c;
        }
        data.iter().fold(0xFFFF_FFFFu32, |c, b| {
            table[((c ^ (*b as u32)) & 0xFF) as usize] ^ (c >> 8)
        }) ^ 0xFFFF_FFFF
    }

    fn adler32(data: &[u8]) -> u32 {
        let (mut a, mut b) = (1u32, 0u32);
        for byte in data {
            a = (a + *byte as u32) % 65521;
            b = (b + a) % 65521;
        }
        (b << 16) | a
    }

    fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], body: &[u8]) {
        out.extend_from_slice(&(body.len() as u32).to_be_bytes());
        let start = out.len();
        out.extend_from_slice(kind);
        out.extend_from_slice(body);
        out.extend_from_slice(&crc32(&out[start..]).to_be_bytes());
    }

    /// Write `rgba` (w*h*4, top-to-bottom) as an RGB PNG at `path`.
    pub fn write(path: &std::path::Path, w: u32, h: u32, rgba: &[u8]) -> std::io::Result<()> {
        let stride = (w * 4) as usize;
        let mut raw = Vec::with_capacity((stride + 1) * h as usize);
        for y in 0..h as usize {
            raw.push(0u8);
            raw.extend_from_slice(&rgba[y * stride..(y + 1) * stride]);
        }
        let mut z = vec![0x78, 0x01];
        let mut off = 0usize;
        while off < raw.len() {
            let n = (raw.len() - off).min(65535);
            let last = if off + n == raw.len() { 1u8 } else { 0u8 };
            z.push(last);
            z.extend_from_slice(&(n as u16).to_le_bytes());
            z.extend_from_slice(&(!(n as u16)).to_le_bytes());
            z.extend_from_slice(&raw[off..off + n]);
            off += n;
        }
        z.extend_from_slice(&adler32(&raw).to_be_bytes());

        let mut png = Vec::new();
        png.extend_from_slice(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);
        let mut ihdr = Vec::new();
        ihdr.extend_from_slice(&w.to_be_bytes());
        ihdr.extend_from_slice(&h.to_be_bytes());
        ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
        chunk(&mut png, b"IHDR", &ihdr);
        chunk(&mut png, b"IDAT", &z);
        chunk(&mut png, b"IEND", &[]);
        std::fs::write(path, png)
    }
}

fn screenshots_dir() -> std::path::PathBuf {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("screenshots");
    std::fs::create_dir_all(&dir).expect("create screenshots dir");
    dir
}

// ---------------------------------------------------------------------------
// The world-render tests
// ---------------------------------------------------------------------------

fn build_scene() -> (WorldMesh, i16) {
    let (ndef, src, _nmin, _nmax, surface_max) = generate_world();
    let mesh = build_world_mesh(&ndef, &src);
    eprintln!(
        "world mesh: {} vertices, {} indices ({} triangles)",
        mesh.vertex_count,
        mesh.index_count,
        mesh.index_count / 3
    );
    let mut colors = std::collections::HashSet::new();
    for v in mesh.vertices.chunks_exact(28) {
        let key = (v[12] >> 4, v[13] >> 4, v[14] >> 4);
        colors.insert(key);
    }
    assert!(colors.len() >= 4, "vertex colors: only {} distinct buckets", colors.len());
    (mesh, surface_max)
}

#[test]
fn world_mesh_from_real_terrain() {
    let (mesh, _surface_max) = build_scene();
    let _ = mesh;
}

#[cfg(feature = "vulkan")]
#[test]
fn vulkan_world_render_readback() {
    let (mesh, surface_max) = build_scene();
    let Some(device) = (match luanti_render::headless_vulkan::HeadlessDevice::open() {
        Ok(d) => Some(d),
        Err(luanti_render::backend::RenderError::BackendUnavailable(reason)) => {
            eprintln!("SKIP vulkan world render: {reason}");
            None
        }
        Err(e) => panic!("vulkan device open failed: {e}"),
    }) else {
        return;
    };
    let frame = device
        .render_mesh(
            WIDTH,
            HEIGHT,
            &luanti_render::headless_vulkan::MeshFrameParams {
                vertices: &mesh.vertices,
                indices: &mesh.indices,
                mvp: camera_mvp(surface_max),
                fog_color: SKY,
                fog_start: FOG_START,
                fog_transition: FOG_TRANSITION,
                clear: [SKY[0], SKY[1], SKY[2], 1.0],
            },
        )
        .unwrap_or_else(|e| panic!("vulkan world render failed: {e}"));
    eprintln!(
        "vulkan device: {}, {}x{}, {} indices",
        frame.device_name, frame.width, frame.height, frame.index_count
    );
    analyze(&frame.pixels, frame.width, frame.height, "vulkan world");
    let path = screenshots_dir().join("world_vulkan.png");
    png::write(&path, frame.width, frame.height, &frame.pixels).expect("write vulkan world png");
    eprintln!("wrote {}", path.display());
}

#[cfg(feature = "opengl")]
#[test]
fn opengl_world_render_readback() {
    let (mesh, surface_max) = build_scene();
    let Some(mut backend) = (match luanti_render::opengl::OpenGLBackend::with_egl_headless() {
        Ok(b) => Some(b),
        Err(luanti_render::backend::RenderError::BackendUnavailable(reason)) => {
            eprintln!("SKIP opengl world render: {reason}");
            None
        }
        Err(e) => panic!("opengl egl backend failed: {e}"),
    }) else {
        return;
    };
    eprintln!(
        "opengl device: GL {}.{}, {}",
        backend.capabilities().api_version.0,
        backend.capabilities().api_version.1,
        backend.capabilities().backend_name
    );
    use luanti_render::backend::{
        BufferDesc, BufferUsage, ClearColor, PipelineDesc, RenderBackend, RenderPassBegin,
        TextureDesc, TextureFormat,
    };
    let color = backend
        .create_texture(&TextureDesc {
            width: WIDTH,
            height: HEIGHT,
            format: TextureFormat::Rgba8Unorm,
            render_target: true,
            sampled: false,
        })
        .unwrap_or_else(|e| panic!("create_texture: {e}"));
    let depth = backend
        .create_texture(&TextureDesc {
            width: WIDTH,
            height: HEIGHT,
            format: TextureFormat::Depth32F,
            render_target: true,
            sampled: false,
        })
        .unwrap_or_else(|e| panic!("create depth: {e}"));
    let vbo = backend
        .upload_buffer(
            &BufferDesc { usage: BufferUsage::Geometry, size_bytes: mesh.vertices.len() as u64 },
            &mesh.vertices,
        )
        .unwrap_or_else(|e| panic!("upload vbo: {e}"));
    let ibo_bytes: Vec<u8> = mesh.indices.iter().flat_map(|i| i.to_le_bytes()).collect();
    let ibo = backend
        .upload_buffer(
            &BufferDesc { usage: BufferUsage::Geometry, size_bytes: ibo_bytes.len() as u64 },
            &ibo_bytes,
        )
        .unwrap_or_else(|e| panic!("upload ibo: {e}"));
    let pipeline = backend
        .build_pipeline(&PipelineDesc {
            vertex_shader: WORLD_VERT_GLSL.to_string(),
            fragment_shader: WORLD_FRAG_GLSL.to_string(),
            blend_enabled: false,
            depth_test: true,
            depth_write: true,
            cull_back_faces: false,
            samplers: vec![],
        })
        .unwrap_or_else(|e| panic!("build_pipeline: {e}"));

    backend
        .begin_pass(&RenderPassBegin {
            color,
            color_format: TextureFormat::Rgba8Unorm,
            depth: Some((depth, TextureFormat::Depth32F)),
            clear_color: Some(ClearColor { r: SKY[0], g: SKY[1], b: SKY[2], a: 1.0 }),
            viewport_width: WIDTH,
            viewport_height: HEIGHT,
        })
        .unwrap_or_else(|e| panic!("begin_pass: {e}"));
    backend.bind_pipeline(pipeline).unwrap_or_else(|e| panic!("bind_pipeline: {e}"));
    backend.bind_geometry(vbo, ibo).unwrap_or_else(|e| panic!("bind_geometry: {e}"));
    backend
        .draw_indexed(mesh.index_count as u32, 1, &push_constants(surface_max))
        .unwrap_or_else(|e| panic!("draw_indexed: {e}"));
    backend.end_pass().unwrap_or_else(|e| panic!("end_pass: {e}"));

    let pixels = backend.read_pixels(color).unwrap_or_else(|e| panic!("read_pixels: {e}"));
    analyze(&pixels, WIDTH, HEIGHT, "opengl world");
    let path = screenshots_dir().join("world_opengl.png");
    png::write(&path, WIDTH, HEIGHT, &pixels).expect("write opengl world png");
    eprintln!("wrote {}", path.display());
}

// Settings import is used only to keep parity with other mapgen tests; keep
// the compiler happy without an unused-import deny.
#[allow(unused)]
fn _settings_parity() -> Settings {
    Settings::new("")
}
