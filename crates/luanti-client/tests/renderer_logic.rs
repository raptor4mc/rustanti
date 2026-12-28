/*
 * luanti-client — ClientRenderer / render_loop logic tests.
 * Copyright (C) 2026 the Luanti Rust port contributors
 * SPDX-License-Identifier: LGPL-2.1-or-later
 */

//! The submission-order / cache-contract half of the renderer bridge,
//! driven against a recording backend (no GPU): cache keyed by block
//! position, dirty re-upload replaces the entry, evict drops it, exact
//! call order and push-constant payloads, HUD geometry, sky bands, and the
//! all-pass culler default.

#![cfg(test)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::{Arc, Mutex};

use luanti_client::client_map::{ClientMap, MapDrawControl};
use luanti_client::render_loop::{step, BlockMesher, ClientState, StepStats};
use luanti_client::renderer::{
    crosshair_quads, flatten_quads, hotbar_quads, sky_color, time_brightness, BlockCuller,
    BlockGpuMesh, ClientRenderer, FrameParams, NoCull, HORIZON_DAY, HOTBAR_SLOTS, SKY_DAWN,
    SKY_DAY, SKY_NIGHT,
};
use luanti_map::irr_math::V3s16;
use luanti_render::backend::{
    BufferDesc, BufferHandle, Capabilities, PipelineDesc, PipelineHandle, RenderBackend,
    RenderError, RenderPassBegin, SurfaceProvider, TextureDesc, TextureHandle,
};

const W: u32 = 160;
const H: u32 = 120;

// ---------------------------------------------------------------------------
// Recording backend (test-local): logs every call in order.
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
enum Call {
    CreateTexture { width: u32, height: u32 },
    UploadBuffer { size: u64 },
    UpdateBuffer { size: u64 },
    BuildPipeline { depth_test: bool, depth_write: bool },
    BeginPass { width: u32, height: u32, clear: Option<[u8; 3]> },
    BindPipeline { index: u64 },
    BindGeometry { vertex: u64, index: u64 },
    DrawIndexed { index_count: u32, push: Vec<u8> },
    EndPass,
    ReadPixels,
    Present,
}

#[derive(Clone)]
struct LogBackend {
    log: Arc<Mutex<Vec<Call>>>,
}

impl LogBackend {
    fn new() -> LogBackend {
        LogBackend { log: Arc::new(Mutex::new(Vec::new())) }
    }
    fn calls(&self) -> Vec<Call> {
        self.log.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }
    fn record(&self, call: Call) -> Result<(), RenderError> {
        self.log.lock().unwrap_or_else(|p| p.into_inner()).push(call);
        Ok(())
    }
}

impl RenderBackend for LogBackend {
    fn name(&self) -> &'static str {
        "log"
    }
    fn capabilities(&self) -> &Capabilities {
        static CAPS: std::sync::OnceLock<Capabilities> = std::sync::OnceLock::new();
        CAPS.get_or_init(Capabilities::minimum)
    }
    fn create_texture(&mut self, desc: &TextureDesc) -> Result<TextureHandle, RenderError> {
        let handle = TextureHandle(self.calls().len() as u64);
        self.record(Call::CreateTexture { width: desc.width, height: desc.height })?;
        Ok(handle)
    }
    fn upload_buffer(&mut self, desc: &BufferDesc, _data: &[u8]) -> Result<BufferHandle, RenderError> {
        let handle = BufferHandle(self.calls().len() as u64);
        self.record(Call::UploadBuffer { size: desc.size_bytes })?;
        Ok(handle)
    }
    fn update_buffer(
        &mut self,
        _handle: BufferHandle,
        _offset: u64,
        data: &[u8],
    ) -> Result<(), RenderError> {
        self.record(Call::UpdateBuffer { size: data.len() as u64 })
    }
    fn build_pipeline(&mut self, desc: &PipelineDesc) -> Result<PipelineHandle, RenderError> {
        let handle = PipelineHandle(self.calls().len() as u64);
        self.record(Call::BuildPipeline { depth_test: desc.depth_test, depth_write: desc.depth_write })?;
        Ok(handle)
    }
    fn create_swapchain(&mut self, _surface: &SurfaceProvider) -> Result<(), RenderError> {
        Err(RenderError::Other("log backend: no swapchain".into()))
    }
    fn begin_pass(&mut self, pass: &RenderPassBegin) -> Result<(), RenderError> {
        let clear = pass.clear_color.map(|c| {
            [
                (c.r * 255.0) as u8,
                (c.g * 255.0) as u8,
                (c.b * 255.0) as u8,
            ]
        });
        self.record(Call::BeginPass { width: pass.viewport_width, height: pass.viewport_height, clear })
    }
    fn end_pass(&mut self) -> Result<(), RenderError> {
        self.record(Call::EndPass)
    }
    fn bind_pipeline(&mut self, pipeline: PipelineHandle) -> Result<(), RenderError> {
        self.record(Call::BindPipeline { index: pipeline.0 })
    }
    fn draw_indexed(
        &mut self,
        index_count: u32,
        _instance_count: u32,
        push_constants: &[u8],
    ) -> Result<(), RenderError> {
        self.record(Call::DrawIndexed { index_count, push: push_constants.to_vec() })
    }
    fn bind_geometry(&mut self, vertex: BufferHandle, index: BufferHandle) -> Result<(), RenderError> {
        self.record(Call::BindGeometry { vertex: vertex.0, index: index.0 })
    }
    fn read_pixels(&mut self, _texture: TextureHandle) -> Result<Vec<u8>, RenderError> {
        self.record(Call::ReadPixels)?;
        Ok(Vec::new())
    }
    fn present(&mut self) -> Result<(), RenderError> {
        self.record(Call::Present)
    }
}

// ---------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------

fn block_mesh(seed: u32) -> BlockGpuMesh {
    let mut v = Vec::new();
    for i in 0..4u32 {
        let x = (seed + i) as f32;
        v.extend_from_slice(&x.to_le_bytes());
        v.extend_from_slice(&0.0f32.to_le_bytes());
        v.extend_from_slice(&0.0f32.to_le_bytes());
        v.extend_from_slice(&0.5f32.to_le_bytes());
        v.extend_from_slice(&0.5f32.to_le_bytes());
        v.extend_from_slice(&0.5f32.to_le_bytes());
        v.extend_from_slice(&1.0f32.to_le_bytes());
    }
    BlockGpuMesh { vertices: v, indices: vec![0, 1, 2, 0, 2, 3] }
}

fn frame_params() -> FrameParams {
    FrameParams {
        view_proj: [0.0; 16],
        time_of_day: 0.5,
        fog_start: 500.0,
        fog_transition: 1200.0,
        hotbar_items: vec![[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
        selected_slot: 1,
    }
}

/// Renderer + retained log handle. The mock is boxed inside the renderer,
/// but the log Arc outlives the box, so assertions read it directly.
fn renderer_on_log() -> (ClientRenderer, Arc<Mutex<Vec<Call>>>) {
    let backend = LogBackend::new();
    let log = backend.log.clone();
    let renderer = ClientRenderer::new(Box::new(backend), W, H).unwrap();
    (renderer, log)
}

fn calls(log: &Arc<Mutex<Vec<Call>>>) -> Vec<Call> {
    log.lock().unwrap_or_else(|p| p.into_inner()).clone()
}

// ---------------------------------------------------------------------------
// Sky
// ---------------------------------------------------------------------------

#[test]
fn sky_bands_match_upstream_constants() {
    let day = sky_color(0.5); // noon
    for (a, b) in day.iter().zip(SKY_DAY.iter()) {
        assert!((a - b).abs() < 0.02, "noon {a} vs day {b}");
    }
    let night = sky_color(0.0); // midnight
    let night_mag = night.iter().map(|c| c * c).sum::<f32>().sqrt();
    assert!(night_mag < 0.35, "midnight sky too bright: {night:?}");
    // Sunset band: blue-dominant dawn tint (dawn_sky = 180,186,250).
    let sunset = sky_color(0.82);
    assert!(sunset[2] > sunset[0], "sunset {sunset:?} not blue-dominant");
    assert!((sunset[0] - SKY_DAWN[0] * 0.8).abs() < 0.15);
    // Time brightness ordering: noon bright, midnight dark, evening dim.
    assert!(time_brightness(0.5) > 0.95);
    assert!(time_brightness(0.0) < 0.05);
    assert!(time_brightness(0.85) < 0.35); // evening band
    // Periodic over the day.
    assert!((sky_color(0.0)[2] - sky_color(1.0)[2]).abs() < 1e-6);
}

#[test]
fn horizon_constants_match_upstream_defaults() {
    // skyparams.h getSkyColorDefaults(): day_horizon (144,211,246),
    // night_sky blue (0,107,255), dawn_sky red (180,186,250).
    assert!((HORIZON_DAY[0] - 144.0 / 255.0).abs() < 1e-6);
    assert!((SKY_NIGHT[1] - 107.0 / 255.0).abs() < 1e-6);
    assert!((SKY_DAWN[0] - 180.0 / 255.0).abs() < 1e-6);
}

// ---------------------------------------------------------------------------
// HUD geometry
// ---------------------------------------------------------------------------

#[test]
fn crosshair_is_two_centered_quads() {
    let quads = crosshair_quads(200, 100);
    assert_eq!(quads.len(), 2);
    let (cx, cy) = (100.0, 50.0);
    let horizontal = &quads[0];
    assert!(horizontal.y1 - horizontal.y0 < horizontal.x1 - horizontal.x0);
    assert!((horizontal.x0 + horizontal.x1) / 2.0 - cx < 1e-4);
    assert!((horizontal.y0 + horizontal.y1) / 2.0 - cy < 1e-4);
    let vertical = &quads[1];
    assert!(vertical.x1 - vertical.x0 < vertical.y1 - vertical.y0);
    assert!((vertical.x0 + vertical.x1) / 2.0 - cx < 1e-4);
}

#[test]
fn hotbar_is_eight_outlined_slots_bottom_center() {
    let items = vec![[1.0, 0.0, 0.0]; HOTBAR_SLOTS];
    let quads = hotbar_quads(400, 300, &items, 2);
    assert_eq!(quads.len(), HOTBAR_SLOTS * 2);
    let left = quads[0].x0;
    let right = quads[quads.len() - 2].x1;
    assert!(((left + right) / 2.0 - 200.0).abs() < 1e-4, "hotbar not centered");
    let bottom = quads.iter().map(|q| q.y1).fold(f32::MIN, f32::max);
    assert!((bottom - (300.0 - 8.0)).abs() < 1e-4, "hotbar not at the bottom");
    for (i, pair) in quads.chunks(2).enumerate() {
        let (outline, inner) = (&pair[0], &pair[1]);
        assert!(inner.x0 > outline.x0 && inner.x1 < outline.x1, "inner inset");
        if i == 2 {
            assert_eq!(outline.color, [1.0, 1.0, 1.0], "selected highlighted");
        } else {
            assert_eq!(outline.color, [0.75, 0.75, 0.75]);
        }
    }
    // Item color lands in the inner quad of slot 0.
    assert_eq!(quads[1].color, [1.0, 0.0, 0.0]);
}

#[test]
fn flatten_quads_produces_stride28_and_indices() {
    let quads = crosshair_quads(160, 120);
    let (vertices, indices) = flatten_quads(&quads);
    assert_eq!(vertices.len(), quads.len() * 4 * 28);
    assert_eq!(indices.len(), quads.len() * 6);
    let vx = f32::from_le_bytes(vertices[0..4].try_into().unwrap());
    assert!(vx < 80.0); // left of center
    let vz = f32::from_le_bytes(vertices[8..12].try_into().unwrap());
    assert_eq!(vz, 0.0);
    assert_eq!(&indices[..6], &[0, 1, 2, 0, 2, 3]);
    assert_eq!(indices[6], 4);
}

// ---------------------------------------------------------------------------
// Renderer construction + frame submission contract
// ---------------------------------------------------------------------------

#[test]
fn construction_order_targets_then_pipelines() {
    let (_renderer, log) = renderer_on_log();
    assert_eq!(
        calls(&log),
        vec![
            Call::CreateTexture { width: W, height: H },      // color
            Call::CreateTexture { width: W, height: H },      // depth
            Call::BuildPipeline { depth_test: true, depth_write: true }, // world
            Call::BuildPipeline { depth_test: false, depth_write: false }, // hud
        ]
    );
}

#[test]
fn frame_call_order_world_then_hud() {
    let (mut renderer, log) = renderer_on_log();
    renderer
        .upload_block(V3s16::new(0, 0, 0), &block_mesh(0), [0.0; 3], [10.0; 3])
        .unwrap();
    log.lock().unwrap_or_else(|p| p.into_inner()).clear();
    let drawn = renderer.draw_frame(&frame_params(), &NoCull).unwrap();
    assert_eq!(drawn, 1);

    let c = calls(&log);
    // World pass: begin (sky clear) → bind world pipeline → bind geom →
    // draw → end. HUD pass: uploads → begin (no clear) → bind hud pipeline
    // → bind geom → draw → end. Then present.
    assert!(matches!(c[0], Call::BeginPass { clear: Some(_), width: W, height: H }));
    assert!(matches!(c[1], Call::BindPipeline { index: 2 })); // world pipeline
    assert!(matches!(c[2], Call::BindGeometry { .. }));
    assert!(matches!(c[3], Call::DrawIndexed { index_count: 6, .. }));
    assert!(matches!(c[4], Call::EndPass));
    // HUD: two uploads (hud quads) then the overlay pass.
    assert!(matches!(c[5], Call::UploadBuffer { .. }));
    assert!(matches!(c[6], Call::UploadBuffer { .. }));
    assert!(matches!(c[7], Call::BeginPass { clear: None, .. }));
    assert!(matches!(c[8], Call::BindPipeline { index: 3 })); // hud pipeline
    assert!(matches!(c[9], Call::BindGeometry { .. }));
    assert!(matches!(c[10], Call::DrawIndexed { .. }));
    assert!(matches!(c[11], Call::EndPass));
    assert_eq!(c[12], Call::Present);
    assert_eq!(c.len(), 13);
}

#[test]
fn world_draw_push_constants_carry_mvp_fog_sky() {
    let (mut renderer, log) = renderer_on_log();
    renderer
        .upload_block(V3s16::new(0, 0, 0), &block_mesh(0), [0.0; 3], [10.0; 3])
        .unwrap();
    let frame = FrameParams {
        view_proj: [1.0; 16],
        time_of_day: 0.5,
        fog_start: 123.0,
        fog_transition: 456.0,
        hotbar_items: vec![],
        selected_slot: 0,
    };
    log.lock().unwrap_or_else(|p| p.into_inner()).clear();
    renderer.draw_frame(&frame, &NoCull).unwrap();
    let c = calls(&log);
    let draw = match &c[3] {
        Call::DrawIndexed { push, .. } => push.clone(),
        other => panic!("expected draw, got {other:?}"),
    };
    assert_eq!(draw.len(), 96); // mat4 + fog vec4 + misc vec4
    let read = |i: usize| f32::from_le_bytes(draw[i * 4..i * 4 + 4].try_into().unwrap());
    for i in 0..16 {
        assert_eq!(read(i), 1.0, "mvp[{i}]");
    }
    let sky = sky_color(0.5);
    assert!((read(16) - sky[0]).abs() < 1e-6); // fog.rgb = sky
    assert!((read(17) - sky[1]).abs() < 1e-6);
    assert!((read(18) - sky[2]).abs() < 1e-6);
    assert_eq!(read(19), 123.0); // fog.a = fog start
    assert_eq!(read(20), 456.0); // misc.x = fog transition
}

#[test]
fn sky_clear_color_is_time_of_day_sky() {
    let (mut renderer, log) = renderer_on_log();
    log.lock().unwrap_or_else(|p| p.into_inner()).clear();
    let frame = FrameParams { time_of_day: 0.0, ..FrameParams::default() };
    renderer.draw_frame(&frame, &NoCull).unwrap();
    let c = calls(&log);
    let Call::BeginPass { clear: Some(clear), .. } = &c[0] else {
        panic!("expected clear pass");
    };
    let sky = sky_color(0.0);
    let expected = [
        (sky[0] * 255.0) as u8,
        (sky[1] * 255.0) as u8,
        (sky[2] * 255.0) as u8,
    ];
    assert_eq!(*clear, expected);
}

#[test]
fn hud_draw_push_constants_are_ortho_mvp() {
    let (mut renderer, log) = renderer_on_log();
    renderer
        .upload_block(V3s16::new(0, 0, 0), &block_mesh(0), [0.0; 3], [10.0; 3])
        .unwrap();
    log.lock().unwrap_or_else(|p| p.into_inner()).clear();
    let _ = renderer.draw_frame(&frame_params(), &NoCull).unwrap();
    let c = calls(&log);
    let Call::DrawIndexed { index_count, push } = &c[10] else {
        panic!("expected hud draw, got {:?}", c[10]);
    };
    // 18 quads (2 crosshair + 8×2 hotbar) → 108 indices; push = 64-byte
    // ortho mat4.
    assert_eq!(*index_count, 18 * 6);
    assert_eq!(push.len(), 64);
    let sx = f32::from_le_bytes(push[0..4].try_into().unwrap());
    let sy = f32::from_le_bytes(push[20..24].try_into().unwrap());
    assert!((sx - 2.0 / W as f32).abs() < 1e-6);
    assert!((sy + 2.0 / H as f32).abs() < 1e-6); // y-down ortho
}

// ---------------------------------------------------------------------------
// Cache contract
// ---------------------------------------------------------------------------

#[test]
fn upload_and_draw_count_matches_cache() {
    let (mut renderer, log) = renderer_on_log();
    for i in 0..3 {
        renderer
            .upload_block(V3s16::new(i, 0, 0), &block_mesh(i as u32 * 4), [0.0; 3], [10.0; 3])
            .unwrap();
    }
    assert_eq!(renderer.cached_blocks(), 3);
    log.lock().unwrap_or_else(|p| p.into_inner()).clear();
    let drawn = renderer.draw_frame(&frame_params(), &NoCull).unwrap();
    assert_eq!(drawn, 3);
    let draws = calls(&log)
        .into_iter()
        .filter(|c| matches!(c, Call::DrawIndexed { index_count: 6, .. }))
        .count();
    assert_eq!(draws, 3, "one world draw per cached block");
}

#[test]
fn culler_filters_draws_not_cache() {
    struct HideAll;
    impl BlockCuller for HideAll {
        fn block_visible(&self, _min: [f32; 3], _max: [f32; 3]) -> bool {
            false
        }
    }
    let (mut renderer, log) = renderer_on_log();
    for i in 0..3 {
        renderer
            .upload_block(V3s16::new(i, 0, 0), &block_mesh(i as u32 * 4), [0.0; 3], [10.0; 3])
            .unwrap();
    }
    let drawn = renderer.draw_frame(&frame_params(), &HideAll).unwrap();
    assert_eq!(drawn, 0);
    assert_eq!(renderer.cached_blocks(), 3, "culling must not evict");
    let world_draws = calls(&log)
        .iter()
        .take_while(|c| !matches!(c, Call::UploadBuffer { .. }))
        .filter(|c| matches!(c, Call::DrawIndexed { .. }))
        .count();
    assert_eq!(world_draws, 0);
}

#[test]
fn evict_drops_block_from_cache() {
    let (mut renderer, _log) = renderer_on_log();
    renderer
        .upload_block(V3s16::new(0, 0, 0), &block_mesh(0), [0.0; 3], [10.0; 3])
        .unwrap();
    renderer
        .upload_block(V3s16::new(1, 0, 0), &block_mesh(4), [0.0; 3], [10.0; 3])
        .unwrap();
    renderer.evict_block(V3s16::new(0, 0, 0));
    assert_eq!(renderer.cached_blocks(), 1);
    renderer.evict_block(V3s16::new(7, 7, 7)); // no-op
    assert_eq!(renderer.cached_blocks(), 1);
    let drawn = renderer.draw_frame(&frame_params(), &NoCull).unwrap();
    assert_eq!(drawn, 1);
}

#[test]
fn dirty_reupload_replaces_entry() {
    let (mut renderer, _log) = renderer_on_log();
    let pos = V3s16::new(0, 0, 0);
    renderer.upload_block(pos, &block_mesh(0), [0.0; 3], [10.0; 3]).unwrap();
    renderer.upload_block(pos, &block_mesh(8), [0.0; 3], [10.0; 3]).unwrap();
    assert_eq!(renderer.cached_blocks(), 1, "re-upload replaces, not duplicates");
    let drawn = renderer.draw_frame(&frame_params(), &NoCull).unwrap();
    assert_eq!(drawn, 1);
}

#[test]
fn invalid_mesh_rejected() {
    let (mut renderer, _log) = renderer_on_log();
    let bad_stride = BlockGpuMesh { vertices: vec![0u8; 20], indices: vec![0, 1, 2] };
    assert!(renderer
        .upload_block(V3s16::new(0, 0, 0), &bad_stride, [0.0; 3], [10.0; 3])
        .is_err());
    let out_of_range = BlockGpuMesh { vertices: vec![0u8; 28], indices: vec![0, 1, 2] };
    assert!(renderer
        .upload_block(V3s16::new(0, 0, 0), &out_of_range, [0.0; 3], [10.0; 3])
        .is_err());
    assert_eq!(renderer.cached_blocks(), 0);
}

// ---------------------------------------------------------------------------
// render_loop::step
// ---------------------------------------------------------------------------

struct CountingMesher {
    calls: usize,
    mesh_for: std::collections::HashMap<V3s16, Option<BlockGpuMesh>>,
}

impl BlockMesher for CountingMesher {
    fn mesh_block(&mut self, blockpos: V3s16) -> Option<BlockGpuMesh> {
        self.calls += 1;
        self.mesh_for.get(&blockpos).cloned().flatten()
    }
}

#[test]
fn step_meshes_queued_blocks_and_draws() {
    let mut known = Vec::new();
    let mut meshes = std::collections::HashMap::new();
    for i in 0..3i16 {
        let p = V3s16::new(i, 0, 0);
        known.push(p);
        meshes.insert(p, Some(block_mesh(i as u32 * 4)));
    }
    // One all-air block: meshed but no draw entry (inside the view range).
    let air = V3s16::new(5, 0, 0);
    known.push(air);
    meshes.insert(air, None);

    let mut mesher = CountingMesher { calls: 0, mesh_for: meshes };
    let (renderer, _log) = renderer_on_log();
    let mut state = ClientState::new(
        ClientMap::new(MapDrawControl { wanted_range: 100.0, range_all: true, ..MapDrawControl::default() }),
        renderer,
    );
    state.known_blocks = known;

    let stats: StepStats = step(&mut state, &mut mesher, &NoCull, 10).unwrap();
    assert_eq!(stats.meshed_blocks, 4);
    assert_eq!(stats.drawn_blocks, 3);
    assert_eq!(stats.hud_quads, 2 + HOTBAR_SLOTS * 2);
    assert_eq!(mesher.calls, 4);
    assert_eq!(state.renderer.cached_blocks(), 3);
    assert!(state.queue.is_empty());
    for p in &state.known_blocks {
        let st = state.map.get_block_mesh_state(p).unwrap();
        assert!(st.has_mesh && !st.dirty);
    }
    // Second step: nothing queued, nothing meshed, still draws.
    let stats2 = step(&mut state, &mut mesher, &NoCull, 10).unwrap();
    assert_eq!(stats2.meshed_blocks, 0);
    assert_eq!(stats2.drawn_blocks, 3);
    assert_eq!(mesher.calls, 4);
}

#[test]
fn step_respects_mesh_budget() {
    let (renderer, _log) = renderer_on_log();
    let mut state = ClientState::new(
        ClientMap::new(MapDrawControl { wanted_range: 100.0, range_all: true, ..MapDrawControl::default() }),
        renderer,
    );
    state.known_blocks = (0..5i16).map(|i| V3s16::new(i, 0, 0)).collect();
    let mut mesher = CountingMesher {
        calls: 0,
        mesh_for: state
            .known_blocks
            .iter()
            .map(|p| (*p, Some(block_mesh(p.x as u32 * 4))))
            .collect(),
    };
    assert_eq!(step(&mut state, &mut mesher, &NoCull, 2).unwrap().meshed_blocks, 2);
    assert_eq!(state.queue.len(), 3);
    assert_eq!(step(&mut state, &mut mesher, &NoCull, 2).unwrap().meshed_blocks, 2);
    assert_eq!(step(&mut state, &mut mesher, &NoCull, 2).unwrap().meshed_blocks, 1);
    assert!(state.queue.is_empty());
}

#[test]
fn step_unload_evicts_gpu_cache_and_bookkeeping() {
    let (renderer, _log) = renderer_on_log();
    let mut state = ClientState::new(
        ClientMap::new(MapDrawControl { wanted_range: 100.0, range_all: true, ..MapDrawControl::default() }),
        renderer,
    );
    let pos = V3s16::new(1, 2, 3);
    state.known_blocks = vec![pos];
    let mut mesher = CountingMesher {
        calls: 0,
        mesh_for: [(pos, Some(block_mesh(0)))].into_iter().collect(),
    };
    step(&mut state, &mut mesher, &NoCull, 10).unwrap();
    assert_eq!(state.renderer.cached_blocks(), 1);
    state.unload_block(pos);
    assert_eq!(state.renderer.cached_blocks(), 0);
    assert!(state.known_blocks.is_empty());
    assert!(state.map.get_block_mesh_state(&pos).is_none());
    assert_eq!(step(&mut state, &mut mesher, &NoCull, 10).unwrap().drawn_blocks, 0);
}

#[test]
fn hud_buffers_are_cached_across_frames() {
    let (mut renderer, log) = renderer_on_log();
    renderer
        .upload_block(V3s16::new(0, 0, 0), &block_mesh(0), [0.0; 3], [10.0; 3])
        .unwrap();
    let drawn = renderer.draw_frame(&frame_params(), &NoCull).unwrap();
    assert_eq!(drawn, 1);
    // First frame uploads (creates) the HUD buffers.
    let c = calls(&log);
    assert!(c.iter().any(|k| matches!(k, Call::UploadBuffer { .. })));
    log.lock().unwrap_or_else(|p| p.into_inner()).clear();

    // Second frame updates the same persistent buffers in place: no new
    // buffer allocations, exactly two in-place updates (vertex + index).
    let drawn = renderer.draw_frame(&frame_params(), &NoCull).unwrap();
    assert_eq!(drawn, 1);
    let c = calls(&log);
    assert!(
        !c.iter().any(|k| matches!(k, Call::UploadBuffer { .. })),
        "no re-upload on an unchanged HUD: {c:?}"
    );
    assert_eq!(
        c.iter()
            .filter(|k| matches!(k, Call::UpdateBuffer { .. }))
            .count(),
        2,
        "vertex + index updated in place: {c:?}"
    );
}
