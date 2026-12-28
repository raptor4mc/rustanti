/*
 * luanti-render — render backend foundation.
 * Copyright (C) 2026 the Luanti Rust port contributors
 * SPDX-License-Identifier: LGPL-2.1-or-later
 *
 * One device/swapchain-agnostic submission API shared by the Vulkan and
 * OpenGL 3.3 core backends, plus the error taxonomy and capability query.
 */

//! Backend trait, error taxonomy, capability query, format table.

use core::fmt;

/// Opaque texture handle returned by [`RenderBackend::create_texture`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TextureHandle(pub u64);

/// Opaque buffer handle returned by [`RenderBackend::upload_buffer`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BufferHandle(pub u64);

/// Opaque pipeline handle returned by [`RenderBackend::build_pipeline`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PipelineHandle(pub u64);

/// Error taxonomy shared by every backend.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RenderError {
    /// No usable device/adapter (missing driver, wrong feature set,
    /// headless machine, feature compiled out). Triggers the factory
    /// fallback path.
    BackendUnavailable(String),
    /// Device was lost after successful creation (TDR, context reset).
    DeviceLost,
    /// Shader compilation or reflection failed.
    ShaderCompile(String),
    /// Host or device allocation failed.
    OutOfMemory,
    /// Swapchain/surface no longer valid; caller re-creates it.
    SurfaceLost,
    /// Handle passed in was never issued by this backend instance.
    InvalidHandle(&'static str),
    /// Requested format is not supported by this backend.
    FormatUnsupported(&'static str),
    /// Request exceeds a reported device limit.
    LimitExceeded { what: &'static str, limit: u64 },
    /// Backend-specific error text.
    Other(String),
}

impl RenderError {
    /// Convenience constructor used by backends compiled out of the build.
    pub fn unavailable(what: &'static str) -> Self {
        RenderError::BackendUnavailable(what.to_string())
    }
}

impl fmt::Display for RenderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RenderError::BackendUnavailable(m) => write!(f, "backend unavailable: {m}"),
            RenderError::DeviceLost => write!(f, "device lost"),
            RenderError::ShaderCompile(m) => write!(f, "shader compile error: {m}"),
            RenderError::OutOfMemory => write!(f, "out of memory"),
            RenderError::SurfaceLost => write!(f, "surface lost"),
            RenderError::InvalidHandle(h) => write!(f, "invalid {h} handle"),
            RenderError::FormatUnsupported(f2) => write!(f, "format unsupported: {f2}"),
            RenderError::LimitExceeded { what, limit } => {
                write!(f, "limit exceeded: {what} max {limit}")
            }
            RenderError::Other(m) => write!(f, "render error: {m}"),
        }
    }
}

impl std::error::Error for RenderError {}

/// Texture formats exposed through the submission API. Backends map these
/// to their native tables (see `vulkan::vk_format` / `opengl::gl_format`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TextureFormat {
    R8Unorm,
    Rg8Unorm,
    Rgba8Unorm,
    /// sRGB-encoded RGBA. On GL 3.3 core this is the internal format
    /// `SRGB8_ALPHA8`; note the known quirk that legacy `GL_FRAMEBUFFER`
    /// sRGB rendering is only enabled for the *default* framebuffer with
    /// `GL_FRAMEBUFFER_SRGB` — FBO sRGB decode is automatic in core.
    Rgba8Srgb,
    /// Vulkan's preferred opaque swapchain format.
    Bgra8Unorm,
    /// sRGB variant of BGRA8 (`VK_FORMAT_B8G8R8A8_SRGB`). Many Windows
    /// drivers only list the sRGB variant for swapchains, so present-path
    /// views must use it while sampling views use the linear one — this
    /// double-view quirk is why both are listed.
    Bgra8Srgb,
    Depth16,
    Depth24,
    Depth32F,
    /// Packed depth+stencil (GL `DEPTH24_STENCIL8`, Vulkan `D24_UNORM_S8_UINT`).
    Depth24Stencil8,
    R16Float,
    Rgba16Float,
    Rgba32Float,
}

impl TextureFormat {
    /// Bytes per texel for clear/layout math. Packed formats count
    /// depth+stencil together (GL exposes them as one attachment).
    pub fn bytes_per_texel(self) -> u32 {
        match self {
            TextureFormat::R8Unorm => 1,
            TextureFormat::Rg8Unorm => 2,
            TextureFormat::Rgba8Unorm | TextureFormat::Rgba8Srgb => 4,
            TextureFormat::Bgra8Unorm | TextureFormat::Bgra8Srgb => 4,
            TextureFormat::Depth16 => 2,
            TextureFormat::Depth24 => 3,
            TextureFormat::Depth32F => 4,
            TextureFormat::Depth24Stencil8 => 4,
            TextureFormat::R16Float => 2,
            TextureFormat::Rgba16Float => 8,
            TextureFormat::Rgba32Float => 16,
        }
    }

    pub fn is_depth(self) -> bool {
        matches!(
            self,
            TextureFormat::Depth16
                | TextureFormat::Depth24
                | TextureFormat::Depth32F
                | TextureFormat::Depth24Stencil8
        )
    }

    pub fn is_srgb(self) -> bool {
        matches!(self, TextureFormat::Rgba8Srgb | TextureFormat::Bgra8Srgb)
    }
}

/// What a backend supports. Populated from real device queries in
/// production; the capability *table* itself is testable headlessly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Capabilities {
    pub backend_name: &'static str,
    /// Major/minor, e.g. (1, 3) for Vulkan 1.3, (3, 3) for GL core 3.3.
    pub api_version: (u32, u32),
    /// Maximum texture dimension (maxImageExtent2D / GL_MAX_TEXTURE_SIZE).
    pub max_texture_size: u32,
    /// Max push constant bytes (Vulkan limit; GL maps to a UBO or
    /// glProgramUniform path of the same size budget).
    pub max_push_constants_bytes: u32,
    pub supports_geometry_shader: bool,
    pub supports_compute: bool,
    /// Number of samples guaranteed supported for RGBA8 render targets.
    pub max_msaa_samples: u32,
}

impl Capabilities {
    /// Conservative floor both backends must meet; contract tests assert
    /// every backend's capabilities satisfy this.
    pub fn minimum() -> Capabilities {
        Capabilities {
            backend_name: "",
            api_version: (3, 3),
            max_texture_size: 4096,
            max_push_constants_bytes: 128,
            supports_geometry_shader: true,
            supports_compute: false,
            max_msaa_samples: 4,
        }
    }

    pub fn meets_minimum(&self) -> bool {
        let min = Self::minimum();
        self.max_texture_size >= min.max_texture_size
            && self.max_push_constants_bytes >= min.max_push_constants_bytes
            && self.max_msaa_samples >= min.max_msaa_samples
    }
}

/// Texture creation descriptor.
#[derive(Debug, Clone)]
pub struct TextureDesc {
    pub width: u32,
    pub height: u32,
    pub format: TextureFormat,
    /// Render-target/depth attachment usage.
    pub render_target: bool,
    /// Sampled by shaders.
    pub sampled: bool,
}

/// Buffer creation + initial upload descriptor.
#[derive(Debug, Clone)]
pub enum BufferUsage {
    /// Vertex or index data, device-local.
    Geometry,
    /// Uniform data, host-visible, rewritten per frame.
    Uniform,
    /// Staging upload source.
    Staging,
}

#[derive(Debug, Clone)]
pub struct BufferDesc {
    pub usage: BufferUsage,
    pub size_bytes: u64,
}

/// Shader stage set for a pipeline. GLSL sources come from [`crate::spirv`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShaderStage {
    Vertex,
    Fragment,
}

/// One bound texture+sampler slot.
#[derive(Debug, Clone, Copy)]
pub struct SamplerBinding {
    pub texture: TextureHandle,
}

/// Full pipeline state: shaders + fixed-function state, expressed
/// backend-neutrally so both Vulkan PSO creation and GL state calls can be
/// derived from it (mirrors upstream's shader + material flags).
#[derive(Debug, Clone)]
pub struct PipelineDesc {
    pub vertex_shader: String,
    pub fragment_shader: String,
    /// Viewport-size-independent; the dynamic viewport is set per pass.
    pub blend_enabled: bool,
    pub depth_test: bool,
    pub depth_write: bool,
    pub cull_back_faces: bool,
    /// Texture slots in bind order (matches GLSL `layout(set=0, binding=N)`).
    pub samplers: Vec<SamplerBinding>,
}

/// Clear values for a render pass.
#[derive(Debug, Clone, Copy)]
pub struct ClearColor {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

/// Begin-pass parameters: which color texture is the target, optional
/// depth attachment, and clear.
#[derive(Debug, Clone)]
pub struct RenderPassBegin {
    pub color: TextureHandle,
    pub color_format: TextureFormat,
    pub depth: Option<(TextureHandle, TextureFormat)>,
    pub clear_color: Option<ClearColor>,
    pub viewport_width: u32,
    pub viewport_height: u32,
}

/// Raw surface/window handles, injected by the (later) windowing slice.
/// No windowing library is linked here by design.
#[derive(Debug, Clone)]
pub enum SurfaceProvider {
    /// Vulkan: platform surface + extents. The backend only needs the
    /// encoded raw handle and extents for swapchain creation.
    Vulkan {
        /// Platform-specific encoded surface (e.g. `VkSurfaceKHR` as u64,
        /// or an `ash::vk::Handle` cast). Created by the window slice with
        /// ash's extension machinery, passed through opaquely here.
        raw_surface: u64,
        width: u32,
        height: u32,
        /// Required instance extension names the surface path validated.
        required_extensions: Vec<String>,
    },
    /// OpenGL: a GL context loader. The backend builds its context through
    /// this function pointer instead of linking windowing code.
    OpenGL {
        loader_name: &'static str,
    },
}

/// The one submission API. Implementations: `vulkan` (feature `vulkan`),
/// `opengl` (feature `opengl`), plus the recording mock used by contract
/// tests.
///
/// Contract (enforced by the shared contract tests in `tests/`):
/// * `create_texture` / `upload_buffer` / `build_pipeline` issue new
///   handles and must be called outside a pass.
/// * `begin_pass` … `end_pass` bracket `bind_pipeline` + `draw_indexed`
///   calls; `present` is called outside a pass after `end_pass`.
/// * All methods take `&mut self` — backends may internally batch/sync.
/// * When a feature is compiled out, the factory returns
///   [`RenderError::BackendUnavailable`] — never a stub.
pub trait RenderBackend: Send {
    /// Short backend name for logs ("vulkan", "opengl").
    fn name(&self) -> &'static str;

    /// Device capability query.
    fn capabilities(&self) -> &Capabilities;

    fn create_texture(&mut self, desc: &TextureDesc) -> Result<TextureHandle, RenderError>;

    /// Creates a buffer and uploads `data` (size must match the desc's).
    fn upload_buffer(
        &mut self,
        desc: &BufferDesc,
        data: &[u8],
    ) -> Result<BufferHandle, RenderError>;

    /// Replaces `data` at `offset` inside an existing buffer (persistent
    /// buffers are updated in place; `offset + data.len()` must stay within
    /// the buffer's original size).
    fn update_buffer(
        &mut self,
        handle: BufferHandle,
        offset: u64,
        data: &[u8],
    ) -> Result<(), RenderError>;

    fn build_pipeline(&mut self, desc: &PipelineDesc) -> Result<PipelineHandle, RenderError>;

    /// Creates the swapchain for an injected surface. Optional for
    /// offscreen-only use; `present` fails with [`RenderError::SurfaceLost`]
    /// until this succeeds.
    fn create_swapchain(&mut self, surface: &SurfaceProvider) -> Result<(), RenderError>;

    fn begin_pass(&mut self, pass: &RenderPassBegin) -> Result<(), RenderError>;
    fn end_pass(&mut self) -> Result<(), RenderError>;
    fn bind_pipeline(&mut self, pipeline: PipelineHandle) -> Result<(), RenderError>;
    /// Push constants are copied verbatim; backends validate the size
    /// budget against [`Capabilities::max_push_constants_bytes`].
    fn draw_indexed(
        &mut self,
        index_count: u32,
        instance_count: u32,
        push_constants: &[u8],
    ) -> Result<(), RenderError>;
    /// Binds the geometry to draw: vertex + index buffers. Must be called
    /// inside a pass before `draw_indexed`.
    fn bind_geometry(
        &mut self,
        vertex: BufferHandle,
        index: BufferHandle,
    ) -> Result<(), RenderError>;

    /// Reads back the given render-target texture as RGBA8, top-to-bottom
    /// (device copy on Vulkan, `glReadPixels` on GL). Outside a pass.
    fn read_pixels(&mut self, texture: TextureHandle) -> Result<Vec<u8>, RenderError>;
    fn present(&mut self) -> Result<(), RenderError>;
}
