// Client renderer bridge: per-mapblock GPU buffer cache + draw path
// (upstream: src/client/client.cpp renderMap / the ClientMap scene-node
// draw loop, reduced to the data + submission plane for this slice).
//
// What is ported here:
// * ClientRenderer — owns the render target pair and the world + HUD
//   pipelines; keeps one vertex/index buffer pair per mapblock (cache keyed
//   by block position), uploads on (re)mesh, evicts on unload, and issues
//   one indexed draw per visible block.
// * Sky — time-of-day-interpolated sky color from the upstream sky.cpp
//   defaults (skyparams.h SkyColor day/dawn/night constants), used as the
//   frame clear color AND the fog target color (fog-to-sky blend).
// * HUD — minimal 2D overlay pass: crosshair (two quads) + 8-slot hotbar
//   outlined bottom-center, flat per-slot item colors (no textures yet).
// * Frustum culling hookup: the `BlockCuller` trait. The default
//   implementation is all-pass; C1a's camera slice plugs in a real frustum.
//
// SPDX-License-Identifier: LGPL-2.1-or-later

use std::collections::HashMap;

use luanti_map::irr_math::V3s16;
use luanti_render::backend::{
    BufferDesc, BufferHandle, BufferUsage, ClearColor, PipelineDesc, PipelineHandle,
    RenderBackend, RenderError, RenderPassBegin, TextureDesc, TextureFormat, TextureHandle,
};
use luanti_render::shaders::{
    HUD_FRAG_GLSL, HUD_VERT_GLSL, WORLD_FRAG_GLSL, WORLD_VERT_GLSL,
};

/// One mapblock's flattened GPU mesh: interleaved stride-28 vertices
/// (pos 3×f32 world-space + rgba 4×f32) and triangle-list u32 indices.
/// Produced by meshing a block through the content_mapblock pipeline
/// (see `render_loop::step` and the `BlockMesher` trait there).
#[derive(Debug, Clone, Default)]
pub struct BlockGpuMesh {
    /// Vertex bytes (multiple of 28).
    pub vertices: Vec<u8>,
    /// Triangle-list indices (multiple of 3).
    pub indices: Vec<u32>,
}

impl BlockGpuMesh {
    pub fn is_empty(&self) -> bool {
        self.indices.is_empty()
    }

    fn validate(&self) -> Result<(), RenderError> {
        if self.vertices.is_empty() || !self.vertices.len().is_multiple_of(28) {
            return Err(RenderError::Other(format!(
                "block vertex buffer must be non-empty with 28-byte stride (got {} bytes)",
                self.vertices.len()
            )));
        }
        if self.indices.is_empty() || !self.indices.len().is_multiple_of(3) {
            return Err(RenderError::Other(
                "block index buffer must be non-empty, multiple of 3".into(),
            ));
        }
        let max_index = self.vertices.len() / 28;
        if self.indices.iter().any(|&i| i as usize >= max_index) {
            return Err(RenderError::Other("block mesh index out of vertex range".into()));
        }
        Ok(())
    }
}

/// Frustum-culling hookup point (C1a wires the camera frustum here later).
/// One call per mapblock AABB (world space, node*BS units) before its draw.
///
/// The blanket default is all-pass: without an implementation every cached
/// block is drawn, which is correct (depth test still sorts) and is what
/// the headless tests use.
pub trait BlockCuller {
    /// True when the block's world-space AABB may intersect the frustum.
    fn block_visible(&self, block_min: [f32; 3], block_max: [f32; 3]) -> bool {
        let _ = (block_min, block_max);
        true
    }
}

/// All-pass culler — the explicit no-frustum default.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoCull;

impl BlockCuller for NoCull {}

// ---------------------------------------------------------------------------
// Sky: upstream skyparams.h SkyboxDefaults::getSkyColorDefaults() constants,
// normalized to [0, 1] floats (upstream src/client/sky.cpp update() blends
// these by time-of-day brightness bands).
// ---------------------------------------------------------------------------

/// Sky zenith colors (day / dawn / night), from `getSkyColorDefaults()`.
pub const SKY_DAY: [f32; 3] = [97.0 / 255.0, 181.0 / 255.0, 245.0 / 255.0];
pub const SKY_DAWN: [f32; 3] = [180.0 / 255.0, 186.0 / 255.0, 250.0 / 255.0];
pub const SKY_NIGHT: [f32; 3] = [0.0, 107.0 / 255.0, 1.0];

/// Horizon colors (day / dawn / night) — kept for the optional horizon
/// gradient pass; the base clear uses the zenith colors above.
pub const HORIZON_DAY: [f32; 3] = [144.0 / 255.0, 211.0 / 255.0, 246.0 / 255.0];
pub const HORIZON_DAWN: [f32; 3] = [186.0 / 255.0, 193.0 / 255.0, 240.0 / 255.0];
pub const HORIZON_NIGHT: [f32; 3] = [64.0 / 255.0, 144.0 / 255.0, 1.0];

/// Upstream brightness bands (sky.cpp update()): night below 0.13, dawn in
/// [0.20, 0.35), day above.
const BRIGHTNESS_NIGHT: f32 = 0.13;
const BRIGHTNESS_DAWN_LO: f32 = 0.20;
const BRIGHTNESS_DAWN_HI: f32 = 0.35;

/// Time-of-day brightness in [0, 1]: 0 at midnight (tod 0.0), 1 at noon
/// (tod 0.5), sinusoidal sun elevation. Pure + deterministic so the sky
/// color is testable without a client environment.
pub fn time_brightness(time_of_day: f32) -> f32 {
    let tod = time_of_day.rem_euclid(1.0);
    // Sun elevation: sinusoid peaking at tod 0.5 (noon), trough at 0.0.
    let elevation = ((tod - 0.25) * core::f32::consts::TAU).sin();
    0.5 + 0.5 * elevation
}

fn lerp3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

/// Time-of-day-interpolated sky color (the frame clear color and the fog
/// target). Port of the sky.cpp band structure:
/// * brightness < 0.13 → night sky;
/// * night → dawn blend below the dawn band, dawn colors inside
///   [0.20, 0.35), dawn → day blend above;
/// * the whole thing is dimmed by a brightness factor (night is dark).
///
/// Horizon gradient is optional and not applied here (flat sky).
pub fn sky_color(time_of_day: f32) -> [f32; 3] {
    let b = time_brightness(time_of_day);
    let base = if b < BRIGHTNESS_NIGHT {
        SKY_NIGHT
    } else if b < BRIGHTNESS_DAWN_LO {
        let t = (b - BRIGHTNESS_NIGHT) / (BRIGHTNESS_DAWN_LO - BRIGHTNESS_NIGHT);
        lerp3(SKY_NIGHT, SKY_DAWN, t)
    } else if b < BRIGHTNESS_DAWN_HI {
        SKY_DAWN
    } else {
        let t = ((b - BRIGHTNESS_DAWN_HI) / 0.20).min(1.0);
        lerp3(SKY_DAWN, SKY_DAY, t)
    };
    // Day-night dimming (upstream multiplies the bright color by
    // m_brightness; floored so the night sky stays legible).
    let dim = 0.25 + 0.75 * ((b - 0.10) / 0.30).clamp(0.0, 1.0);
    [base[0] * dim, base[1] * dim, base[2] * dim]
}

// ---------------------------------------------------------------------------
// HUD: crosshair + hotbar geometry (flat colors, no textures yet).
// ---------------------------------------------------------------------------

/// Hotbar layout constants (pixels, screen space, y down).
pub const HOTBAR_SLOTS: usize = 8;
pub const HOTBAR_SLOT_SIZE: f32 = 40.0;
pub const HOTBAR_GAP: f32 = 6.0;
pub const HOTBAR_MARGIN: f32 = 8.0;
pub const HOTBAR_OUTLINE: f32 = 3.0;
pub const CROSSHAIR_ARM: f32 = 8.0;
pub const CROSSHAIR_THICK: f32 = 2.0;

/// Per-frame draw parameters (camera + sky + HUD item colors).
#[derive(Debug, Clone)]
pub struct FrameParams {
    /// Projection × view, column-major (GLSL std mat4 byte order).
    pub view_proj: [f32; 16],
    /// Time of day in [0, 1) (0 = midnight, 0.5 = noon) — drives the sky
    /// color via [`sky_color`].
    pub time_of_day: f32,
    /// Distance (view units) where fog starts.
    pub fog_start: f32,
    /// Distance over which fog saturates.
    pub fog_transition: f32,
    /// Flat item colors per hotbar slot (up to [`HOTBAR_SLOTS`]; a slot
    /// beyond the slice, or `[0; 3]`, renders as an empty slot).
    pub hotbar_items: Vec<[f32; 3]>,
    /// Selected slot index (highlighted outline).
    pub selected_slot: usize,
}

impl Default for FrameParams {
    fn default() -> Self {
        FrameParams {
            view_proj: [0.0; 16],
            time_of_day: 0.5,
            fog_start: 500.0,
            fog_transition: 1200.0,
            hotbar_items: Vec::new(),
            selected_slot: 0,
        }
    }
}

/// One screen-space quad: min/max corners, y down, plus rgb color.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Quad {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
    pub color: [f32; 3],
}

impl Quad {
    /// Appends the 4 stride-28 vertices (z = 0) for this quad.
    fn write_vertices(&self, out: &mut Vec<u8>) {
        for (x, y) in [(self.x0, self.y0), (self.x1, self.y0), (self.x1, self.y1), (self.x0, self.y1)] {
            out.extend_from_slice(&x.to_le_bytes());
            out.extend_from_slice(&y.to_le_bytes());
            out.extend_from_slice(&0.0f32.to_le_bytes()); // z = 0 (stride-28 layout)
            for c in self.color {
                out.extend_from_slice(&c.to_le_bytes());
            }
            out.extend_from_slice(&1.0f32.to_le_bytes()); // alpha (unused)
        }
    }
}

/// Crosshair quads: horizontal + vertical arm centered on the screen.
pub fn crosshair_quads(width: u32, height: u32) -> Vec<Quad> {
    let cx = width as f32 / 2.0;
    let cy = height as f32 / 2.0;
    let white = [0.95, 0.95, 0.95];
    vec![
        Quad { x0: cx - CROSSHAIR_ARM, y0: cy - CROSSHAIR_THICK / 2.0, x1: cx + CROSSHAIR_ARM, y1: cy + CROSSHAIR_THICK / 2.0, color: white },
        Quad { x0: cx - CROSSHAIR_THICK / 2.0, y0: cy - CROSSHAIR_ARM, x1: cx + CROSSHAIR_THICK / 2.0, y1: cy + CROSSHAIR_ARM, color: white },
    ]
}

/// Hotbar quads: for each of the 8 slots an outline quad (bright, or
/// highlighted for the selected slot) plus an inner quad filled with the
/// slot's item color (dark when the slot is empty).
pub fn hotbar_quads(width: u32, height: u32, items: &[[f32; 3]], selected: usize) -> Vec<Quad> {
    let total = HOTBAR_SLOTS as f32 * HOTBAR_SLOT_SIZE
        + (HOTBAR_SLOTS as f32 - 1.0) * HOTBAR_GAP;
    let left = width as f32 / 2.0 - total / 2.0;
    let top = height as f32 - HOTBAR_MARGIN - HOTBAR_SLOT_SIZE;
    let mut quads = Vec::with_capacity(HOTBAR_SLOTS * 2);
    for slot in 0..HOTBAR_SLOTS {
        let x0 = left + slot as f32 * (HOTBAR_SLOT_SIZE + HOTBAR_GAP);
        let x1 = x0 + HOTBAR_SLOT_SIZE;
        let outline_color = if slot == selected { [1.0, 1.0, 1.0] } else { [0.75, 0.75, 0.75] };
        quads.push(Quad { x0, y0: top, x1, y1: top + HOTBAR_SLOT_SIZE, color: outline_color });
        let empty = [0.16, 0.16, 0.16];
        let color = items.get(slot).copied().unwrap_or([0.0; 3]);
        let color = if color == [0.0; 3] { empty } else { color };
        quads.push(Quad {
            x0: x0 + HOTBAR_OUTLINE,
            y0: top + HOTBAR_OUTLINE,
            x1: x1 - HOTBAR_OUTLINE,
            y1: top + HOTBAR_SLOT_SIZE - HOTBAR_OUTLINE,
            color,
        });
    }
    quads
}

/// Flattens HUD quads into stride-28 vertex bytes + u32 indices
/// (two triangles per quad, 4 vertices per quad).
pub fn flatten_quads(quads: &[Quad]) -> (Vec<u8>, Vec<u32>) {
    let mut vertices = Vec::new();
    let mut indices = Vec::with_capacity(quads.len() * 6);
    let mut base = 0u32;
    for q in quads {
        q.write_vertices(&mut vertices);
        for i in [0u32, 1, 2, 0, 2, 3] {
            indices.push(base + i);
        }
        base += 4;
    }
    (vertices, indices)
}

fn ortho_mvp(width: u32, height: u32) -> [f32; 16] {
    // Ortho over pixel coordinates, y down (screen space) → clip space.
    // Column-major mat4 for GLSL.
    let w = width as f32;
    let h = height as f32;
    let mut m = [0.0f32; 16];
    m[0] = 2.0 / w;
    m[5] = -2.0 / h;
    m[10] = 1.0;
    m[12] = -1.0;
    m[13] = 1.0;
    m[15] = 1.0;
    m
}

fn f32_bytes(vals: &[f32]) -> Vec<u8> {
    let mut b = Vec::with_capacity(vals.len() * 4);
    for v in vals {
        b.extend_from_slice(&v.to_le_bytes());
    }
    b
}

// ---------------------------------------------------------------------------
// ClientRenderer
// ---------------------------------------------------------------------------

struct CachedBlock {
    vertex: BufferHandle,
    index: BufferHandle,
    index_count: u32,
    /// World-space AABB (node*BS units) for the culling hookup.
    bounds_min: [f32; 3],
    bounds_max: [f32; 3],
}

/// The persistent HUD geometry buffers: created once, updated in place each
/// frame and re-created only when a payload outgrows the current allocation
/// (`RenderBackend::update_buffer`; upstream redraws its HUD elements each
/// frame into long-lived buffers).
struct HudBufferCache {
    vertex: BufferHandle,
    index: BufferHandle,
    vertex_capacity: u64,
    index_capacity: u64,
}

/// The client render bridge: per-block buffer cache + frame submission.
pub struct ClientRenderer {
    backend: Box<dyn RenderBackend>,
    width: u32,
    height: u32,
    color: TextureHandle,
    depth: TextureHandle,
    world_pipeline: PipelineHandle,
    hud_pipeline: PipelineHandle,
    hud_buffers: Option<HudBufferCache>,
    blocks: HashMap<V3s16, CachedBlock>,
}

impl ClientRenderer {
    /// Creates the render targets and the world + HUD pipelines.
    /// `backend` must be outside a pass; failure maps through
    /// [`RenderError`] (no stubs — an unavailable backend fails here).
    pub fn new(
        mut backend: Box<dyn RenderBackend>,
        width: u32,
        height: u32,
    ) -> Result<ClientRenderer, RenderError> {
        let color = backend.create_texture(&TextureDesc {
            width,
            height,
            format: TextureFormat::Rgba8Unorm,
            render_target: true,
            sampled: false,
        })?;
        let depth = backend.create_texture(&TextureDesc {
            width,
            height,
            format: TextureFormat::Depth32F,
            render_target: true,
            sampled: false,
        })?;
        let world_pipeline = backend.build_pipeline(&PipelineDesc {
            vertex_shader: WORLD_VERT_GLSL.to_string(),
            fragment_shader: WORLD_FRAG_GLSL.to_string(),
            blend_enabled: false,
            depth_test: true,
            depth_write: true,
            cull_back_faces: false,
            samplers: vec![],
        })?;
        let hud_pipeline = backend.build_pipeline(&PipelineDesc {
            vertex_shader: HUD_VERT_GLSL.to_string(),
            fragment_shader: HUD_FRAG_GLSL.to_string(),
            blend_enabled: false,
            depth_test: false,
            depth_write: false,
            cull_back_faces: false,
            samplers: vec![],
        })?;
        Ok(ClientRenderer {
            backend,
            width,
            height,
            color,
            depth,
            world_pipeline,
            hud_pipeline,
            hud_buffers: None,
            blocks: HashMap::new(),
        })
    }

    pub fn backend_name(&self) -> &'static str {
        self.backend.name()
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    /// Number of blocks currently in the GPU buffer cache.
    pub fn cached_blocks(&self) -> usize {
        self.blocks.len()
    }

    /// Uploads (or replaces, on a dirty re-mesh) one block's buffers.
    /// The cache is keyed by block position; re-uploading an existing key
    /// replaces the draw entry (upstream: invalidateMapBlockMesh + new
    /// mesh upload).
    pub fn upload_block(
        &mut self,
        blockpos: V3s16,
        mesh: &BlockGpuMesh,
        bounds_min: [f32; 3],
        bounds_max: [f32; 3],
    ) -> Result<(), RenderError> {
        mesh.validate()?;
        let vertex = self.backend.upload_buffer(
            &BufferDesc { usage: BufferUsage::Geometry, size_bytes: mesh.vertices.len() as u64 },
            &mesh.vertices,
        )?;
        let mut indices = Vec::with_capacity(mesh.indices.len() * 4);
        for i in &mesh.indices {
            indices.extend_from_slice(&i.to_le_bytes());
        }
        let index = self.backend.upload_buffer(
            &BufferDesc { usage: BufferUsage::Geometry, size_bytes: indices.len() as u64 },
            &indices,
        )?;
        self.blocks.insert(
            blockpos,
            CachedBlock {
                vertex,
                index,
                index_count: mesh.indices.len() as u32,
                bounds_min,
                bounds_max,
            },
        );
        Ok(())
    }

    /// Evicts a block from the GPU cache (upstream: block unloaded from the
    /// map — its mesh goes away with it). No-op for unknown blocks.
    pub fn evict_block(&mut self, blockpos: V3s16) {
        self.blocks.remove(&blockpos);
        // Note: the backend trait does not expose buffer destruction yet
        // (see the render-slice notes); eviction drops the draw entry and
        // the handles go stale — backend-side reclamation is a follow-up
        // slice (destroy_buffer on RenderBackend).
    }

    /// Renders one full frame: sky clear (time-of-day sky color), one
    /// indexed draw per frustum-visible cached block through the world
    /// pipeline (fog-to-sky blend toward the same sky color), then the HUD
    /// overlay pass (crosshair + hotbar), then present.
    pub fn draw_frame(&mut self, frame: &FrameParams, culler: &dyn BlockCuller) -> Result<usize, RenderError> {
        let sky = sky_color(frame.time_of_day);
        let drawn = self.draw_world(frame, culler, sky)?;
        self.draw_hud(frame)?;
        self.backend.present()?;
        Ok(drawn)
    }

    fn draw_world(
        &mut self,
        frame: &FrameParams,
        culler: &dyn BlockCuller,
        sky: [f32; 3],
    ) -> Result<usize, RenderError> {
        self.backend.begin_pass(&RenderPassBegin {
            color: self.color,
            color_format: TextureFormat::Rgba8Unorm,
            depth: Some((self.depth, TextureFormat::Depth32F)),
            clear_color: Some(ClearColor { r: sky[0], g: sky[1], b: sky[2], a: 1.0 }),
            viewport_width: self.width,
            viewport_height: self.height,
        })?;
        self.backend.bind_pipeline(self.world_pipeline)?;
        let mut push = f32_bytes(&frame.view_proj);
        push.extend_from_slice(&f32_bytes(&[sky[0], sky[1], sky[2], frame.fog_start]));
        push.extend_from_slice(&f32_bytes(&[frame.fog_transition, 0.0, 0.0, 0.0]));

        let mut drawn = 0usize;
        // Distance-independent order: the depth test sorts fragments; the
        // upstream draw list sorts far→near for early-z, which is a later
        // camera-slice concern (C1a).
        type DrawEntry = (BufferHandle, BufferHandle, u32, [f32; 3], [f32; 3]);
        let entries: Vec<(V3s16, DrawEntry)> = self
            .blocks
            .iter()
            .map(|(p, c)| (*p, (c.vertex, c.index, c.index_count, c.bounds_min, c.bounds_max)))
            .collect();
        for (_pos, (vertex, index, index_count, bmin, bmax)) in entries {
            if !culler.block_visible(bmin, bmax) {
                continue;
            }
            self.backend.bind_geometry(vertex, index)?;
            self.backend.draw_indexed(index_count, 1, &push)?;
            drawn += 1;
        }
        self.backend.end_pass()?;
        Ok(drawn)
    }

    fn draw_hud(&mut self, frame: &FrameParams) -> Result<(), RenderError> {
        let quads = crosshair_quads(self.width, self.height)
            .into_iter()
            .chain(hotbar_quads(self.width, self.height, &frame.hotbar_items, frame.selected_slot))
            .collect::<Vec<_>>();
        let (vertices, indices) = flatten_quads(&quads);
        if indices.is_empty() {
            self.backend.begin_pass(&RenderPassBegin {
                color: self.color,
                color_format: TextureFormat::Rgba8Unorm,
                depth: None,
                clear_color: None,
                viewport_width: self.width,
                viewport_height: self.height,
            })?;
            return self.backend.end_pass();
        }
        // Persistent HUD buffers: update in place, re-create only when the
        // payload outgrows the current allocation (see `HudBufferCache`).
        let index_bytes: Vec<u8> = indices.iter().flat_map(|i| i.to_le_bytes()).collect();
        match &mut self.hud_buffers {
            Some(cache)
                if vertices.len() as u64 <= cache.vertex_capacity
                    && index_bytes.len() as u64 <= cache.index_capacity =>
            {
                self.backend.update_buffer(cache.vertex, 0, &vertices)?;
                self.backend.update_buffer(cache.index, 0, &index_bytes)?;
            }
            _ => {
                let vbuf = self.backend.upload_buffer(
                    &BufferDesc { usage: BufferUsage::Geometry, size_bytes: vertices.len() as u64 },
                    &vertices,
                )?;
                let ibuf = self.backend.upload_buffer(
                    &BufferDesc { usage: BufferUsage::Geometry, size_bytes: index_bytes.len() as u64 },
                    &index_bytes,
                )?;
                self.hud_buffers = Some(HudBufferCache {
                    vertex: vbuf,
                    index: ibuf,
                    vertex_capacity: vertices.len() as u64,
                    index_capacity: index_bytes.len() as u64,
                });
            }
        }
        let (vbuf, ibuf) = match &self.hud_buffers {
            Some(cache) => (cache.vertex, cache.index),
            None => unreachable!("HUD buffers are always set after the upload"),
        };
        self.backend.begin_pass(&RenderPassBegin {
            color: self.color,
            color_format: TextureFormat::Rgba8Unorm,
            depth: None,
            clear_color: None, // overlay: keep the world pass's pixels
            viewport_width: self.width,
            viewport_height: self.height,
        })?;
        self.backend.bind_pipeline(self.hud_pipeline)?;
        self.backend.bind_geometry(vbuf, ibuf)?;
        let mvp = ortho_mvp(self.width, self.height);
        let push = f32_bytes(&mvp);
        self.backend.draw_indexed(indices.len() as u32, 1, &push)?;
        self.backend.end_pass()?;
        Ok(())
    }

    /// Readback of the current frame's color target (RGBA8 top-to-bottom).
    pub fn read_pixels(&mut self) -> Result<Vec<u8>, RenderError> {
        self.backend.read_pixels(self.color)
    }

    /// Direct access to the underlying submission API (tests, and callers
    /// that need extra passes for overlays this slice does not model).
    pub fn backend_mut(&mut self) -> &mut dyn RenderBackend {
        self.backend.as_mut()
    }
}
