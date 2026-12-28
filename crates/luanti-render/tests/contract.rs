/*
 * luanti-render — render backend foundation.
 * Copyright (C) 2026 the Luanti Rust port contributors
 * SPDX-License-Identifier: LGPL-2.1-or-later
 */

//! Trait contract tests: the submission API's lifecycle rules exercised
//! against the recording mock (and any backend that passes the same
//! harness on a GPU machine).

#![cfg(test)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use luanti_render::backend::{
    BufferDesc, BufferUsage, ClearColor, PipelineDesc, RenderBackend, RenderError,
    RenderPassBegin, SurfaceProvider, TextureDesc, TextureFormat,
};
use luanti_render::testutil::{RecordedCall, RecordingBackend};

fn tex_desc() -> TextureDesc {
    TextureDesc {
        width: 800,
        height: 600,
        format: TextureFormat::Rgba8Unorm,
        render_target: true,
        sampled: false,
    }
}

fn pipeline_desc() -> PipelineDesc {
    PipelineDesc {
        vertex_shader: "void main() {}".to_string(),
        fragment_shader: "void main() {}".to_string(),
        blend_enabled: true,
        depth_test: true,
        depth_write: true,
        cull_back_faces: true,
        samplers: vec![],
    }
}

fn pass_begin(color: luanti_render::backend::TextureHandle) -> RenderPassBegin {
    RenderPassBegin {
        color,
        color_format: TextureFormat::Rgba8Unorm,
        depth: None,
        clear_color: Some(ClearColor { r: 0.0, g: 0.2, b: 0.4, a: 1.0 }),
        viewport_width: 800,
        viewport_height: 600,
    }
}

/// The shared contract harness: a full frame of submission. Any backend
/// that satisfies the contract passes; the mock records the order.
#[test]
fn contract_full_frame_call_order() {
    let mut b = RecordingBackend::new();
    let tex = b.create_texture(&tex_desc()).expect("create_texture");
    let vbo = b
        .upload_buffer(
            &BufferDesc { usage: BufferUsage::Geometry, size_bytes: 48 },
            &[0u8; 48],
        )
        .expect("upload_buffer");
    let pipeline = b.build_pipeline(&pipeline_desc()).expect("build_pipeline");
    b.create_swapchain(&SurfaceProvider::OpenGL { loader_name: "test" })
        .expect("swapchain");

    b.begin_pass(&pass_begin(tex)).expect("begin_pass");
    b.bind_pipeline(pipeline).expect("bind_pipeline");
    b.draw_indexed(6, 1, &[1, 2, 3, 4]).expect("draw_indexed");
    b.end_pass().expect("end_pass");
    b.present().expect("present");

    use RecordedCall::*;
    assert_eq!(
        b.calls,
        vec![
            CreateTexture { width: 800, height: 600 },
            UploadBuffer { size: 48 },
            BuildPipeline { blend_enabled: true },
            CreateSwapchain { surface: "opengl" },
            BeginPass { width: 800, height: 600 },
            BindPipeline { index: pipeline.0 },
            DrawIndexed { index_count: 6, instance_count: 1, push_bytes: 4 },
            EndPass,
            Present,
        ]
    );
    let _ = vbo;
}

#[test]
fn contract_rejects_resource_creation_inside_pass() {
    let mut b = RecordingBackend::new();
    let tex = b.create_texture(&tex_desc()).expect("outside");
    b.begin_pass(&pass_begin(tex)).expect("begin");
    assert!(matches!(
        b.create_texture(&tex_desc()),
        Err(RenderError::Other(_))
    ));
    assert!(matches!(
        b.upload_buffer(&BufferDesc { usage: BufferUsage::Uniform, size_bytes: 16 }, &[0u8; 16]),
        Err(RenderError::Other(_))
    ));
}

#[test]
fn contract_rejects_nested_pass_and_stray_end() {
    let mut b = RecordingBackend::new();
    assert!(matches!(b.end_pass(), Err(RenderError::Other(_))));
    let tex = b.create_texture(&tex_desc()).expect("tex");
    b.begin_pass(&pass_begin(tex)).expect("begin");
    assert!(matches!(b.begin_pass(&pass_begin(tex)), Err(RenderError::Other(_))));
}

#[test]
fn contract_rejects_draw_without_pipeline() {
    let mut b = RecordingBackend::new();
    let tex = b.create_texture(&tex_desc()).expect("tex");
    b.begin_pass(&pass_begin(tex)).expect("begin");
    assert!(matches!(
        b.draw_indexed(3, 1, &[]),
        Err(RenderError::Other(_))
    ));
}

#[test]
fn contract_push_constant_budget_enforced() {
    // 128-byte budget from Capabilities::minimum; 200 bytes must be a
    // LimitExceeded even on the mock.
    let mut b = RecordingBackend::new();
    let tex = b.create_texture(&tex_desc()).expect("tex");
    let pipeline = b.build_pipeline(&pipeline_desc()).expect("pipeline");
    b.begin_pass(&pass_begin(tex)).expect("begin");
    b.bind_pipeline(pipeline).expect("bind");
    let big = [0u8; 200];
    assert!(matches!(
        b.draw_indexed(6, 1, &big),
        Err(RenderError::LimitExceeded { .. })
    ));
    b.draw_indexed(6, 1, &[0u8; 128]).expect("exactly at budget");
}

#[test]
fn contract_present_outside_pass_only() {
    let mut b = RecordingBackend::new();
    let tex = b.create_texture(&tex_desc()).expect("tex");
    b.begin_pass(&pass_begin(tex)).expect("begin");
    assert!(matches!(b.present(), Err(RenderError::Other(_))));
    b.end_pass().expect("end");
    b.present().expect("present outside pass");
}

#[test]
fn contract_buffer_size_mismatch_is_error() {
    let mut b = RecordingBackend::new();
    assert!(matches!(
        b.upload_buffer(
            &BufferDesc { usage: BufferUsage::Staging, size_bytes: 4 },
            &[0u8; 5]
        ),
        Err(RenderError::Other(_))
    ));
}

#[test]
fn contract_invalid_handles_are_rejected() {
    let mut b = RecordingBackend::new();
    let tex = b.create_texture(&tex_desc()).expect("tex");
    let bogus = luanti_render::backend::TextureHandle(999);
    let mut begin = pass_begin(tex);
    begin.color = bogus;
    assert!(matches!(b.begin_pass(&begin), Err(RenderError::InvalidHandle(_))));
}

#[test]
fn contract_capabilities_meet_minimum() {
    let b = RecordingBackend::new();
    assert!(b.capabilities().meets_minimum());
    assert_eq!(b.name(), "mock");
}

#[test]
fn error_taxonomy_display() {
    assert!(RenderError::DeviceLost
        .to_string()
        .contains("device lost"));
    assert!(RenderError::ShaderCompile("x".into()).to_string().contains("shader"));
    assert!(RenderError::BackendUnavailable("no gpu".into())
        .to_string()
        .contains("no gpu"));
    // RenderError implements std::error::Error (dyn-compat for callers).
    let _: &dyn std::error::Error = &RenderError::OutOfMemory;
}

#[test]
fn surface_provider_kinds_round_trip() {
    let mut b = RecordingBackend::new();
    b.create_swapchain(&SurfaceProvider::Vulkan {
        raw_surface: 42,
        width: 800,
        height: 600,
        required_extensions: vec!["VK_KHR_surface".into()],
    })
    .expect("vulkan surface");
    b.create_swapchain(&SurfaceProvider::OpenGL { loader_name: "egl" })
        .expect("opengl surface");
    assert!(b
        .calls
        .iter()
        .any(|c| matches!(c, RecordedCall::CreateSwapchain { surface: "vulkan" })));
}
