/*
 * luanti-render — client-view e2e test.
 * Copyright (C) 2026 the Luanti Rust port contributors
 * SPDX-License-Identifier: LGPL-2.1-or-later
 */

//! End-to-end: the client renderer bridge driven through
//! `luanti_client::render_loop::step` over a real generated map — blocks
//! are meshed by the content_mapblock pipeline, uploaded per-block by
//! ClientRenderer, drawn through the world pipeline (sky-colored clear =
//! fog target), and finished with the HUD overlay pass (crosshair +
//! hotbar), then read back and pixel-asserted. Screenshot:
//! `screenshots/client_view.png`.
//!
//! Runs on the real OpenGL device path (EGL surfaceless llvmpipe); skipped
//! with a printed reason when no driver is available.

#![cfg(all(test, feature = "opengl"))]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use luanti_client::content_mapblock::MapblockMeshGenerator;
use luanti_client::mesh_collector::MeshCollector;
use luanti_client::meshgen_data::{HashMapNodeSource, MeshMakeData, NodeSource};
use luanti_client::render_loop::{step, BlockMesher, ClientState};
use luanti_client::renderer::{
    ClientRenderer, FrameParams, CROSSHAIR_ARM, CROSSHAIR_THICK, HOTBAR_GAP, HOTBAR_MARGIN,
    HOTBAR_OUTLINE, HOTBAR_SLOT_SIZE,
};
use luanti_client::client_map::{ClientMap, MapDrawControl};
use luanti_irr::{Matrix4, Vector3d};
use luanti_map::irr_math::{V3f, V3s16};
use luanti_map::mapgen::{chunk_bounds, init_vmanip, make_test_nodedef, register_solid_node, BlockMakeData};
use luanti_map::mapnode::MapNode;
use luanti_map::mapgen_v5::{MapgenV5, MapgenV5Params};
use luanti_map::nodedef::NodeDefManager;
use luanti_map::voxel::VoxelManipulator;
use luanti_render::backend::{RenderBackend, RenderError};
use luanti_render::opengl::OpenGLBackend;
use luanti_util::numeric::MAP_BLOCKSIZE;

const SEED: i32 = 40_210_977;
const WATER_LEVEL: i16 = 1;
const BLOCKS: i16 = 2;
const WIDTH: u32 = 400;
const HEIGHT: u32 = 300;
const TIME_OF_DAY: f32 = 0.5;
const FOG_START: f32 = 500.0;
const FOG_TRANSITION: f32 = 1200.0;

// Hotbar slot-center positions (pixel coordinates), matching
// renderer::hotbar_quads for WIDTH×HEIGHT.
fn slot_inner_center(slot: usize) -> (f32, f32) {
    let total = HOTBAR_SLOTS_TOTAL;
    let left = WIDTH as f32 / 2.0 - total / 2.0;
    let x0 = left + slot as f32 * (HOTBAR_SLOT_SIZE + HOTBAR_GAP);
    let top = HEIGHT as f32 - HOTBAR_MARGIN - HOTBAR_SLOT_SIZE;
    (
        x0 + HOTBAR_OUTLINE + (HOTBAR_SLOT_SIZE - 2.0 * HOTBAR_OUTLINE) / 2.0,
        top + HOTBAR_OUTLINE + (HOTBAR_SLOT_SIZE - 2.0 * HOTBAR_OUTLINE) / 2.0,
    )
}
const HOTBAR_SLOTS_TOTAL: f32 = 8.0 * HOTBAR_SLOT_SIZE + 7.0 * HOTBAR_GAP;

// ---------------------------------------------------------------------------
// Terrain: same pattern as tests/world_scene.rs, trimmed to 2×2×2 blocks.
// ---------------------------------------------------------------------------

fn world_nodedef() -> NodeDefManager {
    let mut ndef = make_test_nodedef();
    register_solid_node(&mut ndef, "mapgen_dirt");
    register_solid_node(&mut ndef, "mapgen_grass");
    let id = ndef.get_id("mapgen_stone").expect("stone registered");
    let mut f = ndef.get(id).clone();
    for (i, td) in f.tiledef.iter_mut().enumerate() {
        td.name = format!("mapgen_stone_f{i}");
    }
    ndef.set("mapgen_stone", f);
    let id = ndef.get_id("mapgen_grass").expect("grass registered");
    let mut f = ndef.get(id).clone();
    for (i, td) in f.tiledef.iter_mut().enumerate() {
        td.name = format!("mapgen_grass_f{i}");
    }
    ndef.set("mapgen_grass", f);
    let id = ndef.get_id("mapgen_dirt").expect("dirt registered");
    let mut f = ndef.get(id).clone();
    for (i, td) in f.tiledef.iter_mut().enumerate() {
        td.name = format!("mapgen_dirt_f{i}");
    }
    ndef.set("mapgen_dirt", f);
    ndef
}

fn generate_world() -> (NodeDefManager, HashMapNodeSource, i16) {
    let ndef = world_nodedef();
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
            BLOCKS * MAP_BLOCKSIZE,
            BLOCKS * MAP_BLOCKSIZE,
            BLOCKS * MAP_BLOCKSIZE,
        ),
    )
    .unwrap_or_else(|e| panic!("mapgen v5 init: {e}"));

    let block_min = V3s16::new(0, 0, 0);
    let block_max = V3s16::new(BLOCKS - 1, BLOCKS - 1, BLOCKS - 1);
    let (nmin, nmax, fmin, fmax) = chunk_bounds(block_min, block_max);
    let mut vm = VoxelManipulator::new();
    init_vmanip(&mut vm, fmin, fmax);
    let mut data = BlockMakeData::new(&mut vm, &ndef, block_min, block_max);
    let _ssm = mg.make_chunk(&mut data);

    let air = ndef.get_id("air").unwrap();
    let stone = ndef.get_id("mapgen_stone").unwrap();
    let grass = ndef.get_id("mapgen_grass").unwrap();
    let dirt = ndef.get_id("mapgen_dirt").unwrap();
    let mut src = HashMapNodeSource::new();
    for x in fmin.x..=fmax.x {
        for y in fmin.y..=fmax.y {
            for z in fmin.z..=fmax.z {
                let p = V3s16::new(x, y, z);
                let n = vm.get_node_no_ex_no_emerge(p);
                let mapped = if n.get_content() == luanti_map::mapnode::CONTENT_IGNORE {
                    MapNode::new(air, 0, 0)
                } else {
                    n
                };
                src.set_node(p, mapped);
            }
        }
    }
    // Surface dressing: exposed stone -> grass, then dirt.
    for x in nmin.x..=nmax.x {
        for z in nmin.z..=nmax.z {
            let mut depth = 0i16;
            for y in (nmin.y..=nmax.y).rev() {
                let p = V3s16::new(x, y, z);
                let c = src.get_node(p).get_content();
                if c == air {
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
    let mut surface_max = 0i16;
    for x in nmin.x..=nmax.x {
        for z in nmin.z..=nmax.z {
            for y in (nmin.y..=nmax.y).rev() {
                let c = src.get_node(V3s16::new(x, y, z)).get_content();
                if c != air {
                    surface_max = surface_max.max(y);
                    break;
                }
            }
        }
    }
    eprintln!("terrain surface max node y = {surface_max}");
    (ndef, src, surface_max)
}

// ---------------------------------------------------------------------------
// Mesher: content_mapblock per block → stride-28 GPU mesh (same vertex
// packing as tests/world_scene.rs).
// ---------------------------------------------------------------------------

fn base_color_for(texture: &str) -> [f32; 3] {
    if texture.starts_with("mapgen_grass") {
        [0.38, 0.63, 0.29]
    } else if texture.starts_with("mapgen_dirt") {
        [0.44, 0.31, 0.21]
    } else {
        [0.56, 0.56, 0.56] // stone gray
    }
}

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

struct TerrainMesher {
    ndef: NodeDefManager,
    src: HashMapNodeSource,
    meshed: usize,
}

impl BlockMesher for TerrainMesher {
    fn mesh_block(&mut self, blockpos: V3s16) -> Option<luanti_client::renderer::BlockGpuMesh> {
        let mut data = MeshMakeData::new(&self.ndef, &self.src);
        data.blockpos = blockpos;
        data.side_length = MAP_BLOCKSIZE;
        data.smooth_lighting = false;
        assert!(
            data.has_margin(luanti_client::content_mapblock::DATA_MARGIN),
            "node source must cover block ({},{},{}) plus margin",
            blockpos.x,
            blockpos.y,
            blockpos.z
        );
        let mut collector = MeshCollector::default();
        let mut gen = MapblockMeshGenerator::new(&data, &mut collector);
        gen.generate();

        let bs = luanti_map::nodedef::BS;
        let mut vertices = Vec::new();
        let mut indices = Vec::new();
        let mut vcount = 0usize;
        for buf in &collector.buffers {
            let base = base_color_for(&buf.key.texture);
            let off = V3f::new(
                (blockpos.x * MAP_BLOCKSIZE) as f32 * bs,
                (blockpos.y * MAP_BLOCKSIZE) as f32 * bs,
                (blockpos.z * MAP_BLOCKSIZE) as f32 * bs,
            );
            for v in &buf.vertices {
                let baked = v.color.get_blue() as f32 / 128.0;
                let shade = baked.max(face_shade(v.normal)).clamp(0.35, 1.0);
                for p in [off.x + v.pos.x, off.y + v.pos.y, off.z + v.pos.z] {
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
        self.meshed += 1;
        if indices.is_empty() {
            None
        } else {
            Some(luanti_client::renderer::BlockGpuMesh { vertices, indices })
        }
    }
}

// ---------------------------------------------------------------------------
// Camera (same construction as tests/world_scene.rs).
// ---------------------------------------------------------------------------

fn camera_mvp(surface_max_nodes: i16) -> [f32; 16] {
    let bs = luanti_map::nodedef::BS;
    let ground = surface_max_nodes as f32 * bs;
    let eye = Vector3d::new(16.0 * bs, ground + 24.0 * bs, -8.0 * bs);
    let target = Vector3d::new(16.0 * bs, ground * 0.3, 16.0 * bs);
    let up = Vector3d::new(0.0, 1.0, 0.0);
    let mut view = Matrix4::default();
    view.build_camera_look_at_matrix_rh(&eye, &target, &up);
    let mut proj = Matrix4::default();
    let near = 10.0f32;
    let far = 4000.0f32;
    let fov_rad = 70.0f32.to_radians();
    let height = 2.0 * near * (fov_rad / 2.0).tan();
    proj.build_projection_matrix_perspective_rh(height, height, near, far, false);
    proj.mul(&view).m
}

// ---------------------------------------------------------------------------
// Analysis + PNG (same stored-deflate writer as tests/world_scene.rs).
// ---------------------------------------------------------------------------

fn is_sky(px: &[u8]) -> bool {
    let sky = luanti_client::renderer::sky_color(TIME_OF_DAY);
    let near = |a: u8, b: f32| ((a as f32 / 255.0) - b).abs() < 0.06;
    near(px[0], sky[0]) && near(px[1], sky[1]) && near(px[2], sky[2])
}

fn px_at(pixels: &[u8], width: u32, x: u32, y: u32) -> &[u8] {
    let stride = (width * 4) as usize;
    &pixels[y as usize * stride + x as usize * 4..y as usize * stride + x as usize * 4 + 4]
}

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
// The e2e test
// ---------------------------------------------------------------------------

#[test]
fn client_view_headless_step_render() {
    let Some(backend) = (match OpenGLBackend::with_egl_headless() {
        Ok(b) => Some(b),
        Err(RenderError::BackendUnavailable(reason)) => {
            eprintln!("SKIP client_view e2e: {reason}");
            return;
        }
        Err(e) => panic!("opengl egl backend failed: {e}"),
    }) else {
        return;
    };
    eprintln!(
        "opengl device: GL {}.{}",
        backend.capabilities().api_version.0,
        backend.capabilities().api_version.1
    );

    let (ndef, src, surface_max) = generate_world();
    let renderer = ClientRenderer::new(Box::new(backend), WIDTH, HEIGHT)
        .unwrap_or_else(|e| panic!("client renderer init: {e}"));
    assert_eq!(renderer.backend_name(), "opengl");

    let known: Vec<V3s16> = (0..BLOCKS)
        .flat_map(|x| (0..BLOCKS).flat_map(move |y| (0..BLOCKS).map(move |z| V3s16::new(x, y, z))))
        .collect();
    let mut mesher = TerrainMesher { ndef, src, meshed: 0 };
    let mut state = ClientState::new(
        ClientMap::new(MapDrawControl {
            wanted_range: 100.0,
            range_all: true,
            ..MapDrawControl::default()
        }),
        renderer,
    );
    state.known_blocks = known.clone();
    state.frame = FrameParams {
        view_proj: camera_mvp(surface_max),
        time_of_day: TIME_OF_DAY,
        fog_start: FOG_START,
        fog_transition: FOG_TRANSITION,
        // Flat item colors standing in for itemdefs: red, green, rest empty.
        hotbar_items: vec![[0.85, 0.15, 0.15], [0.15, 0.75, 0.2]],
        selected_slot: 0,
    };

    let stats = step(&mut state, &mut mesher, &luanti_client::renderer::NoCull, 64)
        .unwrap_or_else(|e| panic!("client step failed: {e}"));
    eprintln!(
        "step: {} meshed ({} mesher calls), {} drawn, {} hud quads, {} cached",
        stats.meshed_blocks, mesher.meshed, stats.drawn_blocks, stats.hud_quads,
        state.renderer.cached_blocks()
    );
    assert_eq!(stats.meshed_blocks, known.len(), "every known block meshed in one step");
    assert!(stats.drawn_blocks > 0, "terrain blocks were drawn");

    let pixels = state
        .renderer
        .read_pixels()
        .unwrap_or_else(|e| panic!("readback failed: {e}"));

    let stride = (WIDTH * 4) as usize;
    assert_eq!(pixels.len(), stride * HEIGHT as usize);

    // 1. Terrain: plenty of distinct non-sky colors, lower half mostly
    //    terrain, top rows mostly sky.
    let mut palette = std::collections::HashSet::new();
    let mut sky_px = 0u32;
    let mut total = 0u32;
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let px = px_at(&pixels, WIDTH, x, y);
            total += 1;
            if is_sky(px) {
                sky_px += 1;
            } else {
                palette.insert((px[0] >> 2, px[1] >> 2, px[2] >> 2));
            }
        }
    }
    eprintln!(
        "client_view: sky {:.2}, distinct non-sky colors {}",
        sky_px as f32 / total as f32,
        palette.len()
    );
    assert!(palette.len() >= 8, "terrain did not render ({} colors)", palette.len());

    let mut top_sky = 0u32;
    let top_rows = (HEIGHT as f32 * 0.15) as u32;
    for y in 0..top_rows {
        for x in 0..WIDTH {
            if is_sky(px_at(&pixels, WIDTH, x, y)) {
                top_sky += 1;
            }
        }
    }
    assert!(
        top_sky as f32 / (top_rows * WIDTH) as f32 > 0.5,
        "top rows are not mostly sky"
    );
    let mut ground = 0u32;
    for y in (HEIGHT / 2)..(HEIGHT - 80) {
        for x in 0..WIDTH {
            if !is_sky(px_at(&pixels, WIDTH, x, y)) {
                ground += 1;
            }
        }
    }
    assert!(
        ground as f32 / ((HEIGHT / 2 - 80).max(1) as f32 * WIDTH as f32) > 0.4,
        "mid-lower screen is not mostly terrain"
    );

    // 2. Crosshair: the exact center pixel is the crosshair white (not the
    //    sky), and its neighbors along both arms too.
    let (cx, cy) = (WIDTH / 2, HEIGHT / 2);
    for (x, y) in [(cx, cy), (cx + 4, cy), (cx - 4, cy), (cx, cy + 4), (cx, cy - 4)] {
        let px = px_at(&pixels, WIDTH, x, y);
        let bright = (px[0] as u32 + px[1] as u32 + px[2] as u32) > 600;
        assert!(bright, "crosshair arm pixel ({x},{y}) not bright: {px:?}");
    }

    // 3. Hotbar: slot inner centers carry the item colors (slot 0 red,
    //    slot 1 green, slot 2 dark-empty), outlines bright.
    let (sx0, sy0) = slot_inner_center(0);
    let px0 = px_at(&pixels, WIDTH, sx0 as u32, sy0 as u32);
    assert!(
        px0[0] > 150 && px0[1] < 90 && px0[2] < 90,
        "slot 0 not red: {px0:?}"
    );
    let (sx1, sy1) = slot_inner_center(1);
    let px1 = px_at(&pixels, WIDTH, sx1 as u32, sy1 as u32);
    assert!(
        px1[1] > 130 && px1[0] < 90,
        "slot 1 not green: {px1:?}"
    );
    let (sx2, sy2) = slot_inner_center(2);
    let px2 = px_at(&pixels, WIDTH, sx2 as u32, sy2 as u32);
    assert!(
        px2[0] < 80 && px2[1] < 80 && px2[2] < 80,
        "slot 2 not dark-empty: {px2:?}"
    );
    // Outline band: 3 px tall directly above the inner quad; sample its
    // middle (inner top edge is at sy0 - (SLOT-2*OUTLINE)/2, outline spans
    // [inner_top - OUTLINE, inner_top]).
    let inner_top = sy0 - (HOTBAR_SLOT_SIZE - 2.0 * HOTBAR_OUTLINE) / 2.0;
    let outline_y = (inner_top - HOTBAR_OUTLINE / 2.0) as u32;
    let outline_px = px_at(&pixels, WIDTH, sx0 as u32, outline_y);
    assert!(
        outline_px[0] > 150 && outline_px[1] > 150 && outline_px[2] > 150,
        "slot outline not bright: {outline_px:?}"
    );
    let _ = (CROSSHAIR_ARM, CROSSHAIR_THICK);

    // 4. Screenshot.
    let path = screenshots_dir().join("client_view.png");
    png::write(&path, WIDTH, HEIGHT, &pixels).expect("write client_view png");
    eprintln!("wrote {}", path.display());
}
