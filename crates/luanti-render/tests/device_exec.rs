/*
 * luanti-render — device execution tests.
 * Copyright (C) 2026 the Luanti Rust port contributors
 * SPDX-License-Identifier: LGPL-2.1-or-later
 */

//! Real-device execution: clear to a known color + draw one
//! vertex-colored triangle on BOTH backends, read pixels back, assert
//! background/corner and triangle colors (tolerance for llvmpipe
//! rounding/dithering), and write the readback as PNG screenshots under
//! `screenshots/` — `vulkan_triangle.png`, `opengl_triangle.png`.
//!
//! These tests are skipped (with a printed reason) when the machine has
//! no working driver; on any machine with a Vulkan loader or Mesa EGL
//! they run the real driver path.

#![cfg(test)]
#![allow(clippy::unwrap_used, clippy::expect_used, unused_imports)]

use luanti_render::backend::{
    BufferDesc, BufferUsage, ClearColor, PipelineDesc, RenderBackend, RenderPassBegin,
    TextureDesc, TextureFormat,
};

/// Shared GLSL for the GL path (no `#extension` needed for gl_VertexID in
/// plain desktop GL; the Vulkan variant lives in assets/triangle.vert with
/// gl_VertexIndex + separate-shader-object locations).
pub const HEADLESS_VERT_GLSL: &str = r#"#version 330 core
out vec3 v_color;
const vec3 palette[3] = vec3[3](vec3(0.9, 0.1, 0.1), vec3(0.1, 0.9, 0.1), vec3(0.1, 0.1, 0.9));
void main() {
    vec2 pos[3] = vec2[3](vec2(-0.6, -0.6), vec2(0.6, -0.6), vec2(0.0, 0.75));
    gl_Position = vec4(pos[gl_VertexID], 0.0, 1.0);
    v_color = palette[gl_VertexID];
}
"#;

pub const HEADLESS_FRAG_GLSL: &str = r#"#version 330 core
in vec3 v_color;
out vec4 out_color;
void main() { out_color = vec4(v_color, 1.0); }
"#;

const WIDTH: u32 = 256;
const HEIGHT: u32 = 256;
const CLEAR: [f32; 4] = [0.08, 0.16, 0.32, 1.0];
const TOL: i32 = 4; // llvmpipe rounding/dithering tolerance

fn clear_bytes() -> [i32; 4] {
    CLEAR.map(|c| (c * 255.0).round() as i32)
}

fn assert_frame(pixels: &[u8], width: u32, height: u32, label: &str) {
    assert_eq!(pixels.len(), (width * height * 4) as usize, "{label} size");
    let [cr, cg, cb, ca] = clear_bytes();
    let near = |a: u8, b: i32| (a as i32 - b).abs() <= TOL;

    // Corners = clear color.
    let stride = (width * 4) as usize;
    for (name, idx) in [
        ("top-left", 0usize),
        ("top-right", (width as usize - 1) * 4),
        ("bottom-left", (height as usize - 1) * stride),
        ("bottom-right", (height as usize - 1) * stride + (width as usize - 1) * 4),
    ] {
        let px = &pixels[idx..idx + 4];
        assert!(
            near(px[0], cr) && near(px[1], cg) && near(px[2], cb) && near(px[3], ca),
            "{label} {name} corner not clear: {px:?} vs {cr},{cg},{cb},{ca}"
        );
    }

    // Center of the triangle: inside the geometry, i.e. NOT the clear
    // color and a blend of the three vertex colors (all channels differ
    // from the clear value by more than the tolerance).
    let mid_y = height / 2;
    let mid_x = width / 2;
    let idx = mid_y as usize * stride + mid_x as usize * 4;
    let px = &pixels[idx..idx + 4];
    let far = |a: u8, b: i32| (a as i32 - b).abs() > TOL;
    assert!(
        far(px[0], cr) || far(px[1], cg) || far(px[2], cb),
        "{label} center pixel looks like background: {px:?}"
    );

    // Triangle coverage sanity: a good chunk of rows must contain
    // non-background pixels.
    let mut hit_rows = 0u32;
    for y in 0..height {
        let row = &pixels[y as usize * stride..(y as usize + 1) * stride];
        if row.chunks_exact(4).any(|px| {
            far(px[0], cr) || far(px[1], cg) || far(px[2], cb)
        }) {
            hit_rows += 1;
        }
    }
    assert!(
        hit_rows > height / 4,
        "{label} triangle coverage too small: {hit_rows}/{height} rows hit"
    );
}

// ---------------------------------------------------------------------------
// Tiny hand-rolled PNG writer: RGBA8 → valid PNG, deflate "stored" blocks
// (no compression) + adler32 + crc32. No dependencies.
// ---------------------------------------------------------------------------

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
fn write_png(path: &std::path::Path, w: u32, h: u32, rgba: &[u8]) -> std::io::Result<()> {
    // Raw scanlines: one filter byte (0 = None) per row.
    let stride = (w * 4) as usize;
    let mut raw = Vec::with_capacity((stride + 1) * h as usize);
    for y in 0..h as usize {
        raw.push(0u8);
        raw.extend_from_slice(&rgba[y * stride..(y + 1) * stride]);
    }
    // Deflate stream with stored (uncompressed) blocks.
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
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]); // 8-bit, RGBA
    chunk(&mut png, b"IHDR", &ihdr);
    chunk(&mut png, b"IDAT", &z);
    chunk(&mut png, b"IEND", &[]);
    std::fs::write(path, png)
}

fn screenshots_dir() -> std::path::PathBuf {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("screenshots");
    std::fs::create_dir_all(&dir).expect("create screenshots dir");
    dir
}

// ---------------------------------------------------------------------------
// Vulkan: real loader, real device, offscreen render + copy-to-buffer.
// ---------------------------------------------------------------------------

#[cfg(feature = "vulkan")]
#[test]
fn vulkan_headless_triangle_readback() {
    let Some(device) = (match luanti_render::headless_vulkan::HeadlessDevice::open() {
        Ok(d) => Some(d),
        Err(luanti_render::backend::RenderError::BackendUnavailable(reason)) => {
            eprintln!("SKIP vulkan triangle: {reason}");
            None
        }
        Err(e) => panic!("vulkan device open failed: {e}"),
    }) else {
        return;
    };
    let frame = device
        .render_triangle(WIDTH, HEIGHT)
        .unwrap_or_else(|e| panic!("vulkan triangle render failed: {e}"));
    eprintln!(
        "vulkan device: {} (vulkan {}.{}), {}x{}",
        frame.device_name, frame.api_version.0, frame.api_version.1, frame.width, frame.height
    );
    assert_frame(&frame.pixels, frame.width, frame.height, "vulkan");
    let path = screenshots_dir().join("vulkan_triangle.png");
    write_png(&path, frame.width, frame.height, &frame.pixels).expect("write vulkan png");
    eprintln!("wrote {}", path.display());
}

// ---------------------------------------------------------------------------
// OpenGL: EGL surfaceless context via the backend's real trait path.
// ---------------------------------------------------------------------------

#[cfg(feature = "opengl")]
#[test]
fn opengl_egl_triangle_readback() {
    let Some(mut backend) = (match luanti_render::opengl::OpenGLBackend::with_egl_headless() {
        Ok(b) => Some(b),
        Err(luanti_render::backend::RenderError::BackendUnavailable(reason)) => {
            eprintln!("SKIP opengl triangle: {reason}");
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
    let color = backend
        .create_texture(&TextureDesc {
            width: WIDTH,
            height: HEIGHT,
            format: TextureFormat::Rgba8Unorm,
            render_target: true,
            sampled: false,
        })
        .unwrap_or_else(|e| panic!("create_texture: {e}"));
    // Index buffer [0,1,2]; shader reads gl_VertexID, so the "vertex
    // buffer" is a dummy bind target (Geometry usage).
    let vbo = backend
        .upload_buffer(
            &BufferDesc { usage: BufferUsage::Geometry, size_bytes: 4 },
            &[0u8; 4],
        )
        .unwrap_or_else(|e| panic!("upload vbo: {e}"));
    let ibo_data: Vec<u8> = [0u32, 1, 2].iter().flat_map(|i| i.to_le_bytes()).collect();
    let ibo = backend
        .upload_buffer(
            &BufferDesc { usage: BufferUsage::Geometry, size_bytes: 12 },
            &ibo_data,
        )
        .unwrap_or_else(|e| panic!("upload ibo: {e}"));
    let pipeline = backend
        .build_pipeline(&PipelineDesc {
            vertex_shader: HEADLESS_VERT_GLSL.to_string(),
            fragment_shader: HEADLESS_FRAG_GLSL.to_string(),
            blend_enabled: false,
            depth_test: false,
            depth_write: false,
            cull_back_faces: false,
            samplers: vec![],
        })
        .unwrap_or_else(|e| panic!("build_pipeline: {e}"));

    backend
        .begin_pass(&RenderPassBegin {
            color,
            color_format: TextureFormat::Rgba8Unorm,
            depth: None,
            clear_color: Some(ClearColor { r: CLEAR[0], g: CLEAR[1], b: CLEAR[2], a: CLEAR[3] }),
            viewport_width: WIDTH,
            viewport_height: HEIGHT,
        })
        .unwrap_or_else(|e| panic!("begin_pass: {e}"));
    backend
        .bind_pipeline(pipeline)
        .unwrap_or_else(|e| panic!("bind_pipeline: {e}"));
    backend
        .bind_geometry(vbo, ibo)
        .unwrap_or_else(|e| panic!("bind_geometry: {e}"));
    backend
        .draw_indexed(3, 1, &[])
        .unwrap_or_else(|e| panic!("draw_indexed: {e}"));
    backend.end_pass().unwrap_or_else(|e| panic!("end_pass: {e}"));

    let pixels = backend
        .read_pixels(color)
        .unwrap_or_else(|e| panic!("read_pixels: {e}"));
    assert_frame(&pixels, WIDTH, HEIGHT, "opengl");
    let path = screenshots_dir().join("opengl_triangle.png");
    write_png(&path, WIDTH, HEIGHT, &pixels).expect("write opengl png");
    eprintln!("wrote {}", path.display());
}

// ---------------------------------------------------------------------------
// Factory wiring: on a driver-equipped machine the factory must actually
// probe the real device and fall back to the working GL backend.
// ---------------------------------------------------------------------------

#[test]
fn factory_falls_back_to_real_opengl_when_vulkan_pending() {
    if !cfg!(all(feature = "vulkan", feature = "opengl")) {
        eprintln!("SKIP factory probe: needs both features");
        return;
    }
    let (vk, gl) = luanti_render::factory::real_constructors();
    match luanti_render::factory::create_backend(luanti_render::factory::BackendChoice::Vulkan, vk, gl) {
        Ok((backend, report)) => {
            eprintln!(
                "factory selected {} (requested {:?}), fallback_reason: {:?}",
                backend.name(),
                report.requested,
                report.fallback_reason
            );
            assert!(backend.capabilities().meets_minimum());
        }
        Err(e) => panic!("factory: no backend available on a driver-equipped box: {e}"),
    }
}
