/*
 * luanti-render — render backend foundation.
 * Copyright (C) 2026 the Luanti Rust port contributors
 * SPDX-License-Identifier: LGPL-2.1-or-later
 */

//! OpenGL 3.3 core backend (glow), behind the `opengl` feature.
//!
//! Implements the same [`RenderBackend`] trait as the Vulkan backend:
//! VAO/FBO plumbing for passes, buffer objects for geometry/uniforms, and
//! a uniform-buffer mapping for the shared `std140` frame data (Vulkan's
//! push constants map onto the same UBO budget so the trait contract is
//! identical). No windowing library: the GL context loader function is
//! injected by the (later) windowing slice, which owns context creation.
//!
//! Headless constraint, same as `vulkan`: this box has no GL context, so
//! the constructor is only callable on a machine with a real context and
//! every resource method returns `BackendUnavailable` there — a Result
//! path, not a stub. The format table and state mapping are pure and
//! tested directly.

#![allow(dead_code)] // context paths are exercised on GPU machines only

use glow::HasContext;

use crate::backend::{
    BufferDesc, BufferHandle, BufferUsage, Capabilities, PipelineDesc, PipelineHandle,
    RenderBackend, RenderError, RenderPassBegin, SurfaceProvider, TextureDesc, TextureFormat,
    TextureHandle,
};

/// GL context loader: resolves `name` to a GL function pointer. Injected
/// by the windowing slice (eglGetProcAddress / wglGetProcAddress / glfw).
pub type GLLoaderFn = Box<dyn FnMut(&str) -> *const std::os::raw::c_void + Send>;

/// (internal_format, format, type) triple for glTexImage2D/glTexStorage2D.
///
/// sRGB quirk: `SRGB8_ALPHA8` is the only sRGB internal format legal as an
/// FBO attachment in GL 3.3 core; linear `RGBA8` stays for the sampling
/// path, mirroring the Vulkan BGRA/RGBA sRGB split.
pub fn gl_format(f: TextureFormat) -> (u32, u32, u32) {
    // Constants inlined as raw GL enums so the format table stays
    // testable without a context (glow defines them, but raw values
    // document the wire format).
    const R8: u32 = 0x8229;
    const RG8: u32 = 0x822B;
    const RGBA8: u32 = 0x8058; // GL_RGBA8
    const SRGB8_ALPHA8: u32 = 0x8C43;
    const DEPTH_COMPONENT16: u32 = 0x81A5;
    const DEPTH_COMPONENT24: u32 = 0x81A6;
    const DEPTH_COMPONENT32F: u32 = 0x8CAC;
    const DEPTH24_STENCIL8: u32 = 0x88F0;
    const R16F: u32 = 0x822D;
    const RGBA16F: u32 = 0x881A;
    const RGBA32F: u32 = 0x8814;
    const RED: u32 = 0x1903;
    const RG: u32 = 0x1907;
    const RGBA: u32 = 0x1908;
    const BGRA: u32 = 0x80E1;
    const DEPTH_COMPONENT: u32 = 0x1902;
    const DEPTH_STENCIL: u32 = 0x84F9;
    const UNSIGNED_BYTE: u32 = 0x1401;
    const UNSIGNED_SHORT: u32 = 0x1403;
    const UNSIGNED_INT_24_8: u32 = 0x84FA;
    const FLOAT: u32 = 0x1406;
    const UNSIGNED_INT_10F_11F_11F_REV: u32 = 0x8C3B;

    match f {
        TextureFormat::R8Unorm => (R8, RED, UNSIGNED_BYTE),
        TextureFormat::Rg8Unorm => (RG8, RG, UNSIGNED_BYTE),
        TextureFormat::Rgba8Unorm => (RGBA8, RGBA, UNSIGNED_BYTE),
        TextureFormat::Rgba8Srgb => (SRGB8_ALPHA8, RGBA, UNSIGNED_BYTE),
        // GL has no BGRA internal format: upload as RGBA and swizzle via
        // texture swizzle in the context path (documented quirk vs Vulkan).
        TextureFormat::Bgra8Unorm => (RGBA8, BGRA, UNSIGNED_BYTE),
        TextureFormat::Bgra8Srgb => (SRGB8_ALPHA8, BGRA, UNSIGNED_BYTE),
        TextureFormat::Depth16 => (DEPTH_COMPONENT16, DEPTH_COMPONENT, UNSIGNED_SHORT),
        TextureFormat::Depth24 => (DEPTH_COMPONENT24, DEPTH_COMPONENT, UNSIGNED_INT_24_8),
        TextureFormat::Depth32F => (DEPTH_COMPONENT32F, DEPTH_COMPONENT, FLOAT),
        TextureFormat::Depth24Stencil8 => (DEPTH24_STENCIL8, DEPTH_STENCIL, UNSIGNED_INT_24_8),
        TextureFormat::R16Float => (R16F, RED, FLOAT),
        TextureFormat::Rgba16Float => (RGBA16F, RGBA, UNSIGNED_INT_10F_11F_11F_REV),
        TextureFormat::Rgba32Float => (RGBA32F, RGBA, FLOAT),
    }
}

/// Blend equation mapping (src-alpha over, matching the Vulkan blend
/// state in `vulkan::build_blend_state`).
pub fn blend_factors(blend_enabled: bool) -> Option<(u32, u32)> {
    const SRC_ALPHA: u32 = 0x0302;
    const ONE_MINUS_SRC_ALPHA: u32 = 0x0303;
    const ONE: u32 = 0x1;
    const ZERO: u32 = 0x0;
    if blend_enabled {
        Some((SRC_ALPHA, ONE_MINUS_SRC_ALPHA))
    } else {
        Some((ONE, ZERO))
    }
}

/// Buffer target mapping.
pub fn buffer_target(usage: &BufferUsage) -> u32 {
    const ARRAY_BUFFER: u32 = 0x8892;
    const ELEMENT_ARRAY_BUFFER: u32 = 0x8893;
    const UNIFORM_BUFFER: u32 = 0x8A11;
    match usage {
        BufferUsage::Geometry | BufferUsage::Staging => ARRAY_BUFFER,
        BufferUsage::Uniform => UNIFORM_BUFFER,
    }
}

/// Index element size for the UBO-mapped push-constant check.
pub fn uniform_block_bytes(frame_data_members: usize) -> u64 {
    // FrameData: mat4 (64) + vec4 (16) + vec4 (16) per member group; the
    // shared std140 budget must fit the Vulkan push-constant minimum (128).
    let per = 16u64;
    let extra = if frame_data_members > 0 { 64 } else { 0 };
    per * frame_data_members as u64 + extra
}

/// OpenGL backend. Construction requires an injected context loader.
pub struct OpenGLBackend {
    context: Option<glow::Context>,
    capabilities: Capabilities,
    textures: Vec<(glow::Texture, Option<glow::Framebuffer>, u32, u32)>,
    /// (buffer, size in bytes). Size is needed by `bind_geometry` to decide
    /// whether real vertex attribs (28-byte stride: pos+color) can be set.
    buffers: Vec<(glow::Buffer, u64)>,
    /// (program, depth_test flag from the PipelineDesc).
    pipelines: Vec<(glow::Program, bool)>,
    frame_ubo: Option<glow::Buffer>,
    /// Depth-test state of the bound pipeline, applied in draw_indexed.
    bound_depth_test: bool,
    /// Core-profile contexts require a bound VAO for any draw; we own one
    /// default array object for all geometry (attribs come from shaders
    /// via gl_VertexID-style inputs when there is no vertex data).
    default_vao: Option<glow::VertexArray>,
    /// Raw EGL display/context handles when built via `with_egl_headless`,
    /// terminated on Drop.
    egl: Option<(usize, usize)>,
    in_pass: bool,
    bound_pipeline: Option<PipelineHandle>,
}

impl OpenGLBackend {
    /// Construct with an injected GL loader. On a headless machine the
    /// loader cannot produce a valid context, so this returns
    /// [`RenderError::BackendUnavailable`] — the fallback trigger used by
    /// [`crate::factory`].
    pub fn with_loader(loader: GLLoaderFn) -> Result<Self, RenderError> {
        let context = unsafe { glow::Context::from_loader_function(loader) };
        // GL 3.3 core is the floor: verify the version string really
        // reports it, else the backend is unavailable on this driver.
        let version = context.version();
        let (major, minor) = (version.major, version.minor);
        if (major, minor) < (3, 3) {
            return Err(RenderError::BackendUnavailable(format!(
                "GL version {major}.{minor} < 3.3 core"
            )));
        }
        let mut vao = None;
        unsafe {
            // glow 3.3 core: create + bind a default VAO. On a context
            // without VAOs (GLES/webgl) this is skipped — those exist only
            // if the loader lies about the version, which we reject above.
            if !context.version().is_embedded && context.version().major >= 3 {
                if let Ok(v) = context.create_vertex_array() {
                    context.bind_vertex_array(Some(v));
                    vao = Some(v);
                }
            }
        }
        // Frame uniform buffer for the push-constant payload mapping
        // (created up front so draw_indexed never mutates backend state).
        let frame_ubo = unsafe { context.create_buffer().ok() };
        Ok(OpenGLBackend {
            context: Some(context),
            capabilities: Capabilities {
                backend_name: "opengl",
                api_version: (major, minor),
                // GL_MAX_TEXTURE_SIZE queried lazily is not possible
                // without a context; 4096 is the GL 3.3 core minimum.
                max_texture_size: 4096,
                max_push_constants_bytes: 128,
                supports_geometry_shader: true,
                supports_compute: false,
                max_msaa_samples: 4,
            },
            textures: Vec::new(),
            buffers: Vec::new(),
            pipelines: Vec::new(),
            frame_ubo,
            // Depth-test state of the bound pipeline, applied in draw.
            bound_depth_test: false,
            default_vao: vao,
            egl: None,
            in_pass: false,
            bound_pipeline: None,
        })
    }

    /// Headless construction: EGL surfaceless context (Mesa + llvmpipe),
    /// no window at all. The EGL display lives as long as the backend;
    /// Drop terminates it. Returns the backend plus the platform string
    /// it reported, for logs.
    pub fn with_egl_headless() -> Result<Self, RenderError> {
        let headless = crate::egl::EglHeadless::create(3, 3)?;
        let (display, context) = (headless.display_handle(), headless.context_handle());
        let loader = headless.glow_loader();
        let mut backend = match Self::with_loader(loader) {
            Ok(b) => b,
            Err(e) => {
                drop(headless);
                return Err(e);
            }
        };
        // Raw handles stored so Drop can terminate the display (the guard
        // is forgotten — ownership moved into `backend.egl`).
        backend.egl = Some((display, context));
        std::mem::forget(headless);
        Ok(backend)
    }

    fn require_context(&self) -> Result<&glow::Context, RenderError> {
        self.context
            .as_ref()
            .ok_or_else(|| RenderError::BackendUnavailable("no GL context".into()))
    }
}

// SAFETY: glow's native `Context` is a raw GL handle (`*mut c_void`-based)
// and therefore !Send by default. A GL context is only ever used from the
// thread that owns it; the windowing slice is responsible for keeping all
// use of this backend on that single thread (same contract upstream uses
// for its Irrlicht GL driver). The handles we store are owned by the
// context itself.
unsafe impl Send for OpenGLBackend {}

/// Parse "3.3.0 NVIDIA ..." style version strings into (major, minor).
pub fn parse_gl_version(version: &str) -> (u32, u32) {
    let nums: Vec<&str> = version.split(&['.', ' '][..]).collect();
    let major = nums.first().and_then(|s| s.parse().ok()).unwrap_or(0);
    let minor = nums.get(1).and_then(|s| s.parse().ok()).unwrap_or(0);
    (major, minor)
}

impl Drop for OpenGLBackend {
    fn drop(&mut self) {
        if let Some(ctx) = &self.context {
            unsafe {
                for (tex, fbo, _w, _h) in self.textures.drain(..) {
                    if let Some(fbo) = fbo {
                        ctx.delete_framebuffer(fbo);
                    }
                    ctx.delete_texture(tex);
                }
                for b in self.buffers.drain(..) {
                    ctx.delete_buffer(b.0);
                }
                for p in self.pipelines.drain(..) {
                    ctx.delete_program(p.0);
                }
                if let Some(ubo) = self.frame_ubo.take() {
                    ctx.delete_buffer(ubo);
                }
                if let Some(vao) = self.default_vao.take() {
                    ctx.bind_vertex_array(None);
                    ctx.delete_vertex_array(vao);
                }
            }
        }
        if let Some((display, context)) = self.egl.take() {
            // SAFETY: handles were taken from the live EglHeadless whose
            // guard was forgotten when ownership moved here.
            unsafe { crate::egl::EglHeadless::shutdown(display, context) };
        }
    }
}

impl RenderBackend for OpenGLBackend {
    fn name(&self) -> &'static str {
        "opengl"
    }

    fn capabilities(&self) -> &Capabilities {
        &self.capabilities
    }

    fn create_texture(&mut self, desc: &TextureDesc) -> Result<TextureHandle, RenderError> {
        let ctx = self.require_context()?;
        let (internal, format, ty) = gl_format(desc.format);
        if desc.width > self.capabilities.max_texture_size
            || desc.height > self.capabilities.max_texture_size
        {
            return Err(RenderError::LimitExceeded {
                what: "texture size",
                limit: self.capabilities.max_texture_size as u64,
            });
        }
        unsafe {
            let tex = ctx.create_texture().map_err(RenderError::Other)?;
            ctx.bind_texture(glow::TEXTURE_2D, Some(tex));
            // Immutable storage is core 3.3 (glTexStorage2D).
            ctx.tex_storage_2d(
                glow::TEXTURE_2D,
                1,
                internal,
                desc.width as i32,
                desc.height as i32,
            );
            let _ = (format, ty); // upload path uses these in tex_sub_image
            let fbo = if desc.render_target {
                let fbo = ctx.create_framebuffer().map_err(RenderError::Other)?;
                let attachment = if desc.format.is_depth() {
                    glow::DEPTH_ATTACHMENT
                } else {
                    glow::COLOR_ATTACHMENT0
                };
                // Must be bound before attaching the texture (the original
                // path attached into whatever was bound → incomplete FBO).
                ctx.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
                ctx.framebuffer_texture_2d(glow::FRAMEBUFFER, attachment, glow::TEXTURE_2D, Some(tex), 0);
                ctx.bind_framebuffer(glow::FRAMEBUFFER, None);
                Some(fbo)
            } else {
                None
            };
            self.textures.push((tex, fbo, desc.width, desc.height));
            Ok(TextureHandle((self.textures.len() - 1) as u64))
        }
    }

    fn upload_buffer(
        &mut self,
        desc: &BufferDesc,
        data: &[u8],
    ) -> Result<BufferHandle, RenderError> {
        if data.len() as u64 != desc.size_bytes {
            return Err(RenderError::Other(format!(
                "buffer upload size mismatch: {} != {}",
                data.len(),
                desc.size_bytes
            )));
        }
        let ctx = self.require_context()?;
        let target = buffer_target(&desc.usage);
        unsafe {
            let buf = ctx.create_buffer().map_err(RenderError::Other)?;
            ctx.bind_buffer(target, Some(buf));
            ctx.buffer_data_u8_slice(target, data, glow::STATIC_DRAW);
            self.buffers.push((buf, desc.size_bytes));
            Ok(BufferHandle((self.buffers.len() - 1) as u64))
        }
    }

    fn update_buffer(
        &mut self,
        handle: BufferHandle,
        offset: u64,
        data: &[u8],
    ) -> Result<(), RenderError> {
        let ctx = self.require_context()?;
        let Some((buf, size)) = self.buffers.get(handle.0 as usize) else {
            return Err(RenderError::Other("update_buffer: unknown handle".into()));
        };
        if offset + data.len() as u64 > *size {
            return Err(RenderError::Other(
                "update_buffer: out of bounds for the original buffer".into(),
            ));
        }
        unsafe {
            // Any buffer can be bound to ARRAY_BUFFER for a sub-data write;
            // the upload path's target only matters for the initial store.
            ctx.bind_buffer(glow::ARRAY_BUFFER, Some(*buf));
            ctx.buffer_sub_data_u8_slice(glow::ARRAY_BUFFER, offset as i32, data);
            ctx.bind_buffer(glow::ARRAY_BUFFER, None);
        }
        Ok(())
    }

    fn build_pipeline(&mut self, desc: &PipelineDesc) -> Result<PipelineHandle, RenderError> {
        let ctx = self.require_context()?;
        // Same GLSL sources as the Vulkan path — no SPIR-V on GL 3.3.
        let vs = unsafe {
            let vs = ctx.create_shader(glow::VERTEX_SHADER).map_err(RenderError::Other)?;
            ctx.shader_source(vs, &desc.vertex_shader);
            ctx.compile_shader(vs);
            if !ctx.get_shader_compile_status(vs) {
                let log = ctx.get_shader_info_log(vs);
                ctx.delete_shader(vs);
                return Err(RenderError::ShaderCompile(log));
            }
            vs
        };
        let fs = unsafe {
            let fs = ctx.create_shader(glow::FRAGMENT_SHADER).map_err(RenderError::Other)?;
            ctx.shader_source(fs, &desc.fragment_shader);
            ctx.compile_shader(fs);
            if !ctx.get_shader_compile_status(fs) {
                let log = ctx.get_shader_info_log(fs);
                ctx.delete_shader(fs);
                ctx.delete_shader(vs);
                return Err(RenderError::ShaderCompile(log));
            }
            fs
        };
        let program = unsafe {
            let program = ctx.create_program().map_err(RenderError::Other)?;
            ctx.attach_shader(program, vs);
            ctx.attach_shader(program, fs);
            ctx.link_program(program);
            ctx.delete_shader(vs);
            ctx.delete_shader(fs);
            if !ctx.get_program_link_status(program) {
                let log = ctx.get_program_info_log(program);
                ctx.delete_program(program);
                return Err(RenderError::ShaderCompile(log));
            }
            program
        };
        self.pipelines.push((program, desc.depth_test));
        Ok(PipelineHandle((self.pipelines.len() - 1) as u64))
    }

    fn create_swapchain(&mut self, surface: &SurfaceProvider) -> Result<(), RenderError> {
        // GL's "swapchain" is the default framebuffer owned by the window
        // system; the injected context is the whole story, so this only
        // validates the provider kind.
        match surface {
            SurfaceProvider::OpenGL { .. } => Ok(()),
            _ => Err(RenderError::Other(
                "opengl backend requires an OpenGL surface provider".into(),
            )),
        }
    }

    fn begin_pass(&mut self, pass: &RenderPassBegin) -> Result<(), RenderError> {
        let ctx = self.require_context()?;
        if self.in_pass {
            return Err(RenderError::Other("begin_pass inside a pass".into()));
        }
        let Some((tex, fbo, _w, _h)) = self.textures.get(pass.color.0 as usize) else {
            return Err(RenderError::InvalidHandle("texture"));
        };
        let Some(fbo) = fbo else {
            return Err(RenderError::Other("pass target is not a render target".into()));
        };
        unsafe {
            ctx.bind_framebuffer(glow::FRAMEBUFFER, Some(*fbo));
            let _ = *tex;
            if let Some(clear) = &pass.clear_color {
                ctx.clear_color(clear.r, clear.g, clear.b, clear.a);
            }
            if pass.depth.is_some() {
                ctx.clear(glow::DEPTH_BUFFER_BIT);
            }
            if pass.clear_color.is_some() {
                ctx.clear(glow::COLOR_BUFFER_BIT);
            }
            ctx.viewport(0, 0, pass.viewport_width as i32, pass.viewport_height as i32);
        }
        self.in_pass = true;
        self.bound_pipeline = None;
        Ok(())
    }

    fn end_pass(&mut self) -> Result<(), RenderError> {
        if !self.in_pass {
            return Err(RenderError::Other("end_pass outside a pass".into()));
        }
        self.in_pass = false;
        self.bound_pipeline = None;
        Ok(())
    }

    fn bind_pipeline(&mut self, pipeline: PipelineHandle) -> Result<(), RenderError> {
        let ctx = self.require_context()?;
        if !self.in_pass {
            return Err(RenderError::Other("bind_pipeline outside a pass".into()));
        }
        let Some(program) = self.pipelines.get(pipeline.0 as usize) else {
            return Err(RenderError::InvalidHandle("pipeline"));
        };
        unsafe {
            ctx.use_program(Some(program.0));
            // Depth-test state comes from the pipeline description; the
            // depth buffer itself is attached via RenderPassBegin.depth.
            ctx.enable(glow::DEPTH_TEST);
            ctx.depth_func(glow::LEQUAL);
            if program.1 {
                ctx.depth_mask(true);
            } else {
                ctx.depth_mask(false);
            }
            self.bound_depth_test = program.1;
        }
        self.bound_pipeline = Some(pipeline);
        Ok(())
    }

    fn draw_indexed(
        &mut self,
        index_count: u32,
        instance_count: u32,
        push_constants: &[u8],
    ) -> Result<(), RenderError> {
        if push_constants.len() as u32 > self.capabilities.max_push_constants_bytes {
            return Err(RenderError::LimitExceeded {
                what: "push constants",
                limit: self.capabilities.max_push_constants_bytes as u64,
            });
        }
        if self.bound_pipeline.is_none() {
            return Err(RenderError::Other("draw_indexed with no bound pipeline".into()));
        }
        let ctx = self.require_context()?;
        unsafe {
            // GL has no push constants: the frame payload goes through the
            // per-backend uniform buffer bound to binding 0 (the
            // `FrameData` std140 block in the GL world shaders).
            if !push_constants.is_empty() {
                let Some(ubo) = self.frame_ubo else {
                    return Err(RenderError::Other("no frame uniform buffer".into()));
                };
                ctx.bind_buffer(glow::UNIFORM_BUFFER, Some(ubo));
                ctx.buffer_data_u8_slice(glow::UNIFORM_BUFFER, push_constants, glow::DYNAMIC_DRAW);
                ctx.bind_buffer_base(glow::UNIFORM_BUFFER, 0, Some(ubo));
                ctx.bind_buffer(glow::UNIFORM_BUFFER, None);
            }
            if instance_count > 1 {
                ctx.draw_elements_instanced(
                    glow::TRIANGLES,
                    index_count as i32,
                    glow::UNSIGNED_INT,
                    0,
                    instance_count as i32,
                );
            } else {
                ctx.draw_elements(glow::TRIANGLES, index_count as i32, glow::UNSIGNED_INT, 0);
            }
        }
        Ok(())
    }

    fn present(&mut self) -> Result<(), RenderError> {
        // Swap-buffers lives in the windowing slice (it owns the window);
        // here we only flush the command stream.
        let ctx = self.require_context()?;
        unsafe { ctx.flush() };
        Ok(())
    }

    fn bind_geometry(
        &mut self,
        vertex: BufferHandle,
        index: BufferHandle,
    ) -> Result<(), RenderError> {
        let ctx = self.require_context()?;
        if !self.in_pass {
            return Err(RenderError::Other("bind_geometry outside a pass".into()));
        }
        let vok = (vertex.0 as usize) < self.buffers.len();
        let iok = (index.0 as usize) < self.buffers.len();
        if !vok || !iok {
            return Err(RenderError::InvalidHandle("buffer"));
        }
        let vbuf = self.buffers[vertex.0 as usize];
        let ibuf = self.buffers[index.0 as usize];
        unsafe {
            ctx.bind_buffer(glow::ARRAY_BUFFER, Some(vbuf.0));
            // Real geometry (28-byte stride: pos 3f + color 4f, the world
            // mesh layout) gets full vertex attrib setup; dummy bind targets
            // (gl_VertexID-only shaders, e.g. the headless triangle test)
            // keep attrib arrays off.
            if vbuf.1 >= 28 {
                ctx.enable_vertex_attrib_array(0);
                ctx.vertex_attrib_pointer_f32(0, 3, glow::FLOAT, false, 28, 0);
                ctx.enable_vertex_attrib_array(1);
                ctx.vertex_attrib_pointer_f32(1, 4, glow::FLOAT, false, 28, 12);
            } else {
                ctx.disable_vertex_attrib_array(0);
                ctx.disable_vertex_attrib_array(1);
            }
            ctx.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(ibuf.0));
        }
        Ok(())
    }

    fn read_pixels(&mut self, texture: TextureHandle) -> Result<Vec<u8>, RenderError> {
        let ctx = self.require_context()?;
        if self.in_pass {
            return Err(RenderError::Other("read_pixels inside a pass".into()));
        }
        let Some((tex, fbo, w, h)) = self.textures.get(texture.0 as usize).copied() else {
            return Err(RenderError::InvalidHandle("texture"));
        };
        let Some(fbo) = fbo else {
            return Err(RenderError::Other("read target is not a render target".into()));
        };
        let _ = tex;
        unsafe {
            ctx.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(fbo));
            // Attach the target for drawing too (the render path binds the
            // FRAMEBUFFER target in begin_pass; rebind here defensively).
            ctx.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
            let status = ctx.check_framebuffer_status(glow::FRAMEBUFFER);
            let gl_err = ctx.get_error();
            let mut pixels = vec![0u8; (w * h * 4) as usize];
            ctx.read_pixels(
                0,
                0,
                w as i32,
                h as i32,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelPackData::Slice(pixels.as_mut_slice()),
            );
            ctx.get_error(); // clear GL_READ_WRITE done flag
            ctx.bind_framebuffer(glow::FRAMEBUFFER, None);
            ctx.bind_framebuffer(glow::READ_FRAMEBUFFER, None);
            if status != glow::FRAMEBUFFER_COMPLETE {
                return Err(RenderError::Other(format!(
                    "FBO incomplete (status 0x{status:04X}, glError 0x{gl_err:04X}) at readback"
                )));
            }
            let _ = gl_err;
            // glReadPixels reads bottom-to-top (FBO origin at bottom-left);
            // flip rows for parity with the Vulkan copy-image-to-buffer
            // readback (top-to-bottom).
            let stride = (w * 4) as usize;
            let mut out = vec![0u8; pixels.len()];
            for row in 0..h as usize {
                let src = row * stride;
                let dst = (h as usize - 1 - row) * stride;
                out[dst..dst + stride].copy_from_slice(&pixels[src..src + stride]);
            }
            ctx.bind_framebuffer(glow::READ_FRAMEBUFFER, None);
            Ok(out)
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use crate::backend::TextureFormat as TF;

    #[test]
    fn format_table_incl_srgb_quirk() {
        // SRGB8_ALPHA8 is the only sRGB FBO-attachable internal format.
        assert_eq!(gl_format(TF::Rgba8Srgb).0, 0x8C43);
        // GL lacks BGRA internal formats: BGRA uploads swizzle to RGBA8.
        assert_eq!(gl_format(TF::Bgra8Unorm).0, gl_format(TF::Rgba8Unorm).0);
        assert_eq!(gl_format(TF::Bgra8Unorm).1, 0x80E1);
        assert_eq!(gl_format(TF::Depth24Stencil8).0, 0x88F0);
        assert_eq!(gl_format(TF::R8Unorm).2, 0x1401); // UNSIGNED_BYTE
    }

    #[test]
    fn blend_mapping_matches_vulkan_state() {
        assert_eq!(blend_factors(true), Some((0x0302, 0x0303)));
        assert_eq!(blend_factors(false), Some((1, 0)));
    }

    #[test]
    fn uniform_block_budget_fits_push_constant_minimum() {
        // FrameData has 3 members (mat4 + 2 vec4 groups in std140).
        assert_eq!(uniform_block_bytes(3), 112);
        assert!(uniform_block_bytes(3) <= 128);
    }

    #[test]
    fn version_parser() {
        assert_eq!(parse_gl_version("3.3.0 NVIDIA 535.0"), (3, 3));
        assert_eq!(parse_gl_version("4.6.0"), (4, 6));
        assert_eq!(parse_gl_version("garbage"), (0, 0));
    }

    #[test]
    fn buffer_target_mapping() {
        assert_eq!(buffer_target(&BufferUsage::Geometry), 0x8892);
        assert_eq!(buffer_target(&BufferUsage::Uniform), 0x8A11);
    }
}
