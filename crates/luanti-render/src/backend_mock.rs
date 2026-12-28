/*
 * luanti-render — render backend foundation.
 * Copyright (C) 2026 the Luanti Rust port contributors
 * SPDX-License-Identifier: LGPL-2.1-or-later
 */

// Recording mock backend used by the trait contract tests (test-only).

use crate::backend::{
    BufferDesc, BufferHandle, Capabilities, PipelineDesc, PipelineHandle, RenderBackend,
    RenderError, RenderPassBegin, SurfaceProvider, TextureDesc, TextureHandle,
};

/// What the mock recorded, so contract tests assert the exact call order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecordedCall {
    CreateTexture { width: u32, height: u32 },
    UploadBuffer { size: u64 },
    UpdateBuffer { handle: u64, offset: u64, size: u64 },
    BuildPipeline { blend_enabled: bool },
    CreateSwapchain { surface: &'static str },
    BeginPass { width: u32, height: u32 },
    EndPass,
    BindPipeline { index: u64 },
    DrawIndexed { index_count: u32, instance_count: u32, push_bytes: usize },
    BindGeometry { vertex: u64, index: u64 },
    ReadPixels { texture: u64 },
    Present,
}

/// Mock implementing the full trait, recording every call in order.
pub struct RecordingBackend {
    pub calls: Vec<RecordedCall>,
    pub name_override: &'static str,
    pub in_pass: bool,
    pub bound: Option<PipelineHandle>,
    /// Number of texture handles issued (for handle validation).
    issued_textures: Vec<TextureHandle>,
    /// Sizes of the issued buffer handles (for update-buffer validation).
    issued_buffers: Vec<u64>,
    fail_on: fn(&RecordedCall) -> bool,
}

impl RecordingBackend {
    pub fn new() -> Self {
        RecordingBackend {
            calls: Vec::new(),
            name_override: "mock",
            in_pass: false,
            bound: None,
            issued_textures: Vec::new(),
            issued_buffers: Vec::new(),
            fail_on: |_| false,
        }
    }

    /// Make specific recorded calls fail (contract tests for the failure
    /// contract, e.g. draw without bind).
    pub fn fail_on(mut self, pred: fn(&RecordedCall) -> bool) -> Self {
        self.fail_on = pred;
        self
    }

    fn record(&mut self, call: RecordedCall) -> Result<(), RenderError> {
        if (self.fail_on)(&call) {
            return Err(RenderError::Other(format!("mock failure: {call:?}")));
        }
        self.calls.push(call);
        Ok(())
    }
}

impl Default for RecordingBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl RenderBackend for RecordingBackend {
    fn name(&self) -> &'static str {
        self.name_override
    }

    fn capabilities(&self) -> &Capabilities {
        static CAPS: std::sync::OnceLock<Capabilities> = std::sync::OnceLock::new();
        CAPS.get_or_init(Capabilities::minimum)
    }

    fn create_texture(&mut self, desc: &TextureDesc) -> Result<TextureHandle, RenderError> {
        if self.in_pass {
            return Err(RenderError::Other("create_texture inside a pass".into()));
        }
        self.record(RecordedCall::CreateTexture {
            width: desc.width,
            height: desc.height,
        })?;
        let handle = TextureHandle((self.calls.len() - 1) as u64);
        self.issued_textures.push(handle);
        Ok(handle)
    }

    fn upload_buffer(
        &mut self,
        desc: &BufferDesc,
        data: &[u8],
    ) -> Result<BufferHandle, RenderError> {
        if self.in_pass {
            return Err(RenderError::Other("upload_buffer inside a pass".into()));
        }
        if data.len() as u64 != desc.size_bytes {
            return Err(RenderError::Other("buffer size mismatch".into()));
        }
        self.issued_buffers.push(desc.size_bytes);
        self.record(RecordedCall::UploadBuffer {
            size: desc.size_bytes,
        })?;
        Ok(BufferHandle((self.issued_buffers.len() - 1) as u64))
    }

    fn update_buffer(
        &mut self,
        handle: BufferHandle,
        offset: u64,
        data: &[u8],
    ) -> Result<(), RenderError> {
        if self.in_pass {
            return Err(RenderError::Other("update_buffer inside a pass".into()));
        }
        let size = self
            .issued_buffers
            .get(handle.0 as usize)
            .copied()
            .ok_or_else(|| RenderError::Other("update_buffer: unknown handle".into()))?;
        if offset + data.len() as u64 > size {
            return Err(RenderError::Other(
                "update_buffer: out of bounds for the original buffer".into(),
            ));
        }
        self.record(RecordedCall::UpdateBuffer {
            handle: handle.0,
            offset,
            size: data.len() as u64,
        })
    }

    fn build_pipeline(&mut self, desc: &PipelineDesc) -> Result<PipelineHandle, RenderError> {
        self.record(RecordedCall::BuildPipeline {
            blend_enabled: desc.blend_enabled,
        })?;
        Ok(PipelineHandle((self.calls.len() - 1) as u64))
    }

    fn create_swapchain(&mut self, surface: &SurfaceProvider) -> Result<(), RenderError> {
        let kind = match surface {
            SurfaceProvider::Vulkan { .. } => "vulkan",
            SurfaceProvider::OpenGL { .. } => "opengl",
        };
        self.record(RecordedCall::CreateSwapchain { surface: kind })
    }

    fn begin_pass(&mut self, pass: &RenderPassBegin) -> Result<(), RenderError> {
        if self.in_pass {
            return Err(RenderError::Other("nested begin_pass".into()));
        }
        // Track issued texture handles to validate pass targets.
        if self.issued_textures.get(pass.color.0 as usize).is_none() {
            return Err(RenderError::InvalidHandle("texture"));
        }
        self.record(RecordedCall::BeginPass {
            width: pass.viewport_width,
            height: pass.viewport_height,
        })?;
        self.in_pass = true;
        self.bound = None;
        Ok(())
    }

    fn end_pass(&mut self) -> Result<(), RenderError> {
        if !self.in_pass {
            return Err(RenderError::Other("end_pass outside a pass".into()));
        }
        self.in_pass = false;
        self.record(RecordedCall::EndPass)
    }

    fn bind_pipeline(&mut self, pipeline: PipelineHandle) -> Result<(), RenderError> {
        if !self.in_pass {
            return Err(RenderError::Other("bind_pipeline outside a pass".into()));
        }
        self.record(RecordedCall::BindPipeline { index: pipeline.0 })?;
        self.bound = Some(pipeline);
        Ok(())
    }

    fn draw_indexed(
        &mut self,
        index_count: u32,
        instance_count: u32,
        push_constants: &[u8],
    ) -> Result<(), RenderError> {
        if push_constants.len() as u32 > self.capabilities().max_push_constants_bytes {
            return Err(RenderError::LimitExceeded {
                what: "push constants",
                limit: self.capabilities().max_push_constants_bytes as u64,
            });
        }
        if self.bound.is_none() {
            return Err(RenderError::Other("draw without bound pipeline".into()));
        }
        self.record(RecordedCall::DrawIndexed {
            index_count,
            instance_count,
            push_bytes: push_constants.len(),
        })
    }

    fn bind_geometry(
        &mut self,
        vertex: BufferHandle,
        index: BufferHandle,
    ) -> Result<(), RenderError> {
        if !self.in_pass {
            return Err(RenderError::Other("bind_geometry outside a pass".into()));
        }
        self.record(RecordedCall::BindGeometry {
            vertex: vertex.0,
            index: index.0,
        })
    }

    fn read_pixels(&mut self, texture: TextureHandle) -> Result<Vec<u8>, RenderError> {
        if self.in_pass {
            return Err(RenderError::Other("read_pixels inside a pass".into()));
        }
        if self.issued_textures.iter().all(|t| *t != texture) {
            return Err(RenderError::InvalidHandle("texture"));
        }
        self.record(RecordedCall::ReadPixels { texture: texture.0 })?;
        Ok(Vec::new())
    }

    fn present(&mut self) -> Result<(), RenderError> {
        if self.in_pass {
            return Err(RenderError::Other("present inside a pass".into()));
        }
        self.record(RecordedCall::Present)
    }
}
