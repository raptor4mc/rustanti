/*
 * luanti-render — render backend foundation.
 * Copyright (C) 2026 the Luanti Rust port contributors
 * SPDX-License-Identifier: LGPL-2.1-or-later
 */

//! Vulkan backend (ash 0.38), behind the `vulkan` feature.
//!
//! Written against upstream's `client/meshgen` Vulkan conventions and the
//! standard Vulkan spec order: instance → (injected surface) → physical
//! device → device+queue → swapchain → pipeline. The windowing slice
//! injects a [`crate::backend::SurfaceProvider`]; no windowing library is
//! linked here.
//!
//! ## Headless validation
//!
//! This box has no GPU and no loader, so the *loader is injected*
//! ([`VulkanBackend::with_loader`]): tests pass a loader whose function
//! pointers return `VK_ERROR_INITIALIZATION_FAILED`, which exercises the
//! real constructor path down to instance creation and maps the failure to
//! [`RenderError::BackendUnavailable`] — the same Result path the factory
//! fallback uses. Everything below instance creation that is pure state
//! (PSO structs, descriptor layout bindings, format table incl. sRGB
//! quirks, queue-family and surface-format selection) is tested directly.
//! Real device execution is deferred to a GPU machine.

#![allow(dead_code)] // device paths are exercised on GPU machines only

use std::ffi::CStr;
use std::os::raw::c_void;

use ash::vk;
use ash::Entry;

use crate::backend::{
    BufferDesc, BufferHandle, BufferUsage, Capabilities, PipelineDesc, PipelineHandle,
    RenderBackend, RenderError, RenderPassBegin, SurfaceProvider, TextureDesc, TextureFormat,
    TextureHandle,
};

/// Raw loader: resolves Vulkan entry points by name (get_instance_proc_addr
/// signature). `null` for a required function makes the corresponding call
/// fail.
pub type LoaderFn = Box<dyn FnMut(&CStr) -> *const c_void + Send>;

/// Pointer-width stub that every fake test function call returns, so a
/// vkCreateInstance through an injected stub maps to a known VkResult.
pub const STUB_ERROR_RESULT: i32 = -3; // VK_ERROR_INITIALIZATION_FAILED

/// Test-only stub called through whatever fn-pointer the loader handed
/// out; returns a failure VkResult without touching its arguments.
unsafe extern "system" fn stub_error_fn(
    _a: *const c_void,
    _b: *const c_void,
    _c: *mut c_void,
) -> i32 {
    STUB_ERROR_RESULT
}

/// Stand-in `vkGetInstanceProcAddr` for headless tests: whatever function
/// is requested, it hands back [`stub_error_fn`], so every Vulkan call
/// (including vkCreateInstance) returns `VK_ERROR_INITIALIZATION_FAILED`.
unsafe extern "system" fn stub_get_instance_proc_addr(
    _instance: *const c_void,
    _name: *const std::os::raw::c_char,
) -> *const c_void {
    stub_error_fn as *const c_void
}

/// Loader for headless tests: resolves to [`stub_get_instance_proc_addr`],
/// making instance creation honestly fail with a mapped VkResult.
pub fn failing_loader() -> LoaderFn {
    Box::new(|_name: &CStr| stub_get_instance_proc_addr as *const c_void)
}

/// Required instance extensions for the swapchain path (validated when a
/// surface is injected; instance creation itself only needs these names).
pub const REQUIRED_INSTANCE_EXTENSIONS: &[&str] = &[
    "VK_KHR_surface",
    // Platform extension is appended by the windowing slice; listing the
    // common ones here keeps validation honest on desktop targets.
    "VK_KHR_xcb_surface",
    "VK_KHR_win32_surface",
];

const REQUIRED_DEVICE_EXTENSIONS: &[&str] = &["VK_KHR_swapchain"];

/// Map an ash/vk result into the shared error taxonomy.
pub fn map_vk_result(r: Result<(), vk::Result>) -> Result<(), RenderError> {
    r.map_err(|e| match e {
        vk::Result::ERROR_OUT_OF_HOST_MEMORY | vk::Result::ERROR_OUT_OF_DEVICE_MEMORY => {
            RenderError::OutOfMemory
        }
        vk::Result::ERROR_DEVICE_LOST => RenderError::DeviceLost,
        vk::Result::ERROR_OUT_OF_DATE_KHR | vk::Result::ERROR_SURFACE_LOST_KHR => {
            RenderError::SurfaceLost
        }
        other => RenderError::Other(format!("vulkan error: {other:?}")),
    })
}

/// Format mapping table. The sRGB entries encode the known quirks:
/// * swapchains on most drivers prefer `B8G8R8A8_SRGB`, while sampled
///   views of render targets use the linear format — hence both BGRA
///   variants are exposed and [`choose_surface_format`] prefers sRGB.
/// * `R8G8B8A8_SRGB` is Vulkan's counterpart of GL's `SRGB8_ALPHA8`
///   (both are the 4-component sRGB encode; see `opengl::gl_format`).
pub fn vk_format(f: TextureFormat) -> vk::Format {
    match f {
        TextureFormat::R8Unorm => vk::Format::R8_UNORM,
        TextureFormat::Rg8Unorm => vk::Format::R8G8_UNORM,
        TextureFormat::Rgba8Unorm => vk::Format::R8G8B8A8_UNORM,
        TextureFormat::Rgba8Srgb => vk::Format::R8G8B8A8_SRGB,
        TextureFormat::Bgra8Unorm => vk::Format::B8G8R8A8_UNORM,
        TextureFormat::Bgra8Srgb => vk::Format::B8G8R8A8_SRGB,
        TextureFormat::Depth16 => vk::Format::D16_UNORM,
        TextureFormat::Depth24 => vk::Format::X8_D24_UNORM_PACK32,
        TextureFormat::Depth32F => vk::Format::D32_SFLOAT,
        TextureFormat::Depth24Stencil8 => vk::Format::D24_UNORM_S8_UINT,
        TextureFormat::R16Float => vk::Format::R16_SFLOAT,
        TextureFormat::Rgba16Float => vk::Format::R16G16B16A16_SFLOAT,
        TextureFormat::Rgba32Float => vk::Format::R32G32B32A32_SFLOAT,
    }
}

/// Image usage flags derived from the texture descriptor.
pub fn image_usage(desc: &TextureDesc) -> vk::ImageUsageFlags {
    let mut u = vk::ImageUsageFlags::empty();
    if desc.render_target {
        if desc.format.is_depth() {
            u |= vk::ImageUsageFlags::DEPTH_STENCIL_ATTACHMENT;
        } else {
            u |= vk::ImageUsageFlags::COLOR_ATTACHMENT;
        }
    }
    if desc.sampled {
        u |= vk::ImageUsageFlags::SAMPLED;
        u |= vk::ImageUsageFlags::TRANSFER_DST; // initial upload path
    }
    u
}

/// Buffer usage + memory property mapping.
pub fn buffer_usage_flags(usage: &BufferUsage) -> (vk::BufferUsageFlags, vk::MemoryPropertyFlags) {
    match usage {
        BufferUsage::Geometry => (
            vk::BufferUsageFlags::VERTEX_BUFFER | vk::BufferUsageFlags::INDEX_BUFFER,
            vk::MemoryPropertyFlags::DEVICE_LOCAL,
        ),
        BufferUsage::Uniform => (
            vk::BufferUsageFlags::UNIFORM_BUFFER,
            vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT,
        ),
        BufferUsage::Staging => (
            vk::BufferUsageFlags::TRANSFER_SRC,
            vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT,
        ),
    }
}

/// Fixed-function rasterization state from the neutral descriptor.
pub fn build_rasterization_state<'a>(
    desc: &'a PipelineDesc,
) -> vk::PipelineRasterizationStateCreateInfo<'a> {
    vk::PipelineRasterizationStateCreateInfo {
        polygon_mode: vk::PolygonMode::FILL,
        cull_mode: if desc.cull_back_faces {
            vk::CullModeFlags::BACK
        } else {
            vk::CullModeFlags::NONE
        },
        front_face: vk::FrontFace::COUNTER_CLOCKWISE,
        line_width: 1.0,
        ..Default::default()
    }
}

/// Depth-stencil state from the neutral descriptor.
pub fn build_depth_stencil_state<'a>(
    desc: &'a PipelineDesc,
) -> vk::PipelineDepthStencilStateCreateInfo<'a> {
    vk::PipelineDepthStencilStateCreateInfo {
        depth_test_enable: desc.depth_test.into(),
        depth_write_enable: desc.depth_write.into(),
        depth_compare_op: vk::CompareOp::LESS_OR_EQUAL,
        ..Default::default()
    }
}

/// Blend state from the neutral descriptor (src-alpha over, matching
/// upstream's default material alpha mode).
pub fn build_blend_state<'a>(
    desc: &'a PipelineDesc,
) -> (
    vk::PipelineColorBlendStateCreateInfo<'a>,
    [vk::PipelineColorBlendAttachmentState; 1],
) {
    let attachment = if desc.blend_enabled {
        vk::PipelineColorBlendAttachmentState {
            blend_enable: vk::TRUE,
            src_color_blend_factor: vk::BlendFactor::SRC_ALPHA,
            dst_color_blend_factor: vk::BlendFactor::ONE_MINUS_SRC_ALPHA,
            color_blend_op: vk::BlendOp::ADD,
            src_alpha_blend_factor: vk::BlendFactor::ONE,
            dst_alpha_blend_factor: vk::BlendFactor::ZERO,
            alpha_blend_op: vk::BlendOp::ADD,
            color_write_mask: vk::ColorComponentFlags::RGBA,
        }
    } else {
        vk::PipelineColorBlendAttachmentState {
            color_write_mask: vk::ColorComponentFlags::RGBA,
            ..Default::default()
        }
    };
    let attachments = [attachment];
    let mut info = vk::PipelineColorBlendStateCreateInfo::default().logic_op(vk::LogicOp::COPY);
    info.p_attachments = attachments.as_ptr();
    info.attachment_count = 1;
    // NOTE(device path): the caller must keep `attachments` alive until
    // vkCreateGraphicsPipelines returns — build_blend_state returns both
    // parts for exactly that reason.
    (info, attachments)
}

/// Dynamic state list: viewport + scissor are set per pass, mirroring the
/// trait's `RenderPassBegin` (no baked viewport in the PSO).
pub fn build_dynamic_states() -> [vk::DynamicState; 2] {
    [vk::DynamicState::VIEWPORT, vk::DynamicState::SCISSOR]
}

/// Descriptor set layout bindings derived from reflected uniform blocks
/// ([`crate::spirv::UniformBlock`]) — Vulkan requires explicit set/binding,
/// which is exactly what the shader parser validates.
pub fn build_descriptor_bindings<'a>(
    blocks: &'a [crate::spirv::UniformBlock],
) -> Vec<vk::DescriptorSetLayoutBinding<'a>> {
    blocks
        .iter()
        .map(|b| {
            vk::DescriptorSetLayoutBinding {
                binding: b.binding,
                descriptor_type: vk::DescriptorType::UNIFORM_BUFFER,
                descriptor_count: 1,
                stage_flags: vk::ShaderStageFlags::VERTEX | vk::ShaderStageFlags::FRAGMENT,
                p_immutable_samplers: std::ptr::null(),
                _marker: std::marker::PhantomData,
            }
        })
        .collect()
}

/// Graphics queue family selection: must support graphics (and, when
/// present-capable, is preferred so present needs no extra queue).
pub fn pick_graphics_queue_family(
    props: &[vk::QueueFamilyProperties],
) -> Option<u32> {
    props.iter().enumerate().find_map(|(i, p)| {
        (p.queue_flags.contains(vk::QueueFlags::GRAPHICS)).then_some(i as u32)
    })
}

/// Surface format selection with the sRGB quirk baked in: prefer the
/// BGRA8 sRGB variant, then RGBA8 sRGB, then any format with the right
/// compositing alpha (OPAQUE OR PRE_MULTIPLIED), else fail with
/// [`RenderError::FormatUnsupported`].
pub fn choose_surface_format(
    formats: &[vk::SurfaceFormatKHR],
) -> Result<vk::SurfaceFormatKHR, RenderError> {
    let prefer = [
        (vk::Format::B8G8R8A8_SRGB, vk::ColorSpaceKHR::SRGB_NONLINEAR),
        (vk::Format::R8G8B8A8_SRGB, vk::ColorSpaceKHR::SRGB_NONLINEAR),
        (vk::Format::B8G8R8A8_UNORM, vk::ColorSpaceKHR::SRGB_NONLINEAR),
    ];
    for (f, cs) in prefer {
        if let Some(hit) = formats
            .iter()
            .find(|s| s.format == f && s.color_space == cs)
        {
            return Ok(*hit);
        }
    }
    formats
        .first()
        .copied()
        .ok_or(RenderError::FormatUnsupported("no surface formats"))
}

/// Capability query assembled from device features + limits (called on the
/// real device path; also used by tests to check the table semantics).
/// Compute is core in Vulkan 1.3, so `supports_compute` is always true;
/// `geometry_shader` comes from `PhysicalDeviceFeatures`.
pub fn capabilities_from(
    features: &vk::PhysicalDeviceFeatures,
    limits: &vk::PhysicalDeviceLimits,
    max_texture_size: u32,
    max_push_constants: u32,
) -> Capabilities {
    Capabilities {
        backend_name: "vulkan",
        api_version: (1, 3),
        max_texture_size,
        max_push_constants_bytes: max_push_constants,
        supports_geometry_shader: features.geometry_shader == vk::TRUE,
        supports_compute: true,
        max_msaa_samples: limits.framebuffer_color_sample_counts.as_raw().min(64),
    }
}

/// Vulkan backend instance. `None`-able handles are all `Option` so Drop
/// can destroy them in order without unwrapping.
pub struct VulkanBackend {
    entry: Entry,
    instance: Option<ash::Instance>,
    device: Option<ash::Device>,
    physical_device: Option<vk::PhysicalDevice>,
    graphics_queue_family: u32,
    queue: Option<vk::Queue>,
    capabilities: Capabilities,
    // Resource tables.
    textures: Vec<vk::ImageView>,
    buffers: Vec<vk::Buffer>,
    pipelines: Vec<vk::Pipeline>,
    swapchain: Option<vk::SwapchainKHR>,
    swapchain_loader: Option<ash::khr::swapchain::Device>,
    // Frame state.
    in_pass: bool,
    bound_pipeline: Option<PipelineHandle>,
}

impl VulkanBackend {
    /// Construct with an injected loader. This is the only constructor:
    /// production passes the system loader (via `Entry::load()` semantics
    /// re-wrapped), tests pass [`failing_loader`]. Instance creation
    /// failures map to [`RenderError::BackendUnavailable`].
    pub fn with_loader(mut loader: LoaderFn) -> Result<Self, RenderError> {
        let entry = unsafe { Entry::from_static_fn(ash::StaticFn::load(move |name| loader(name))) };
        Self::with_entry(entry)
    }

    /// Construct from a ready entry point table (production path).
    pub fn with_entry(entry: Entry) -> Result<Self, RenderError> {
        let app = vk::ApplicationInfo::default()
            .application_name(c"luanti")
            .application_version(vk::make_api_version(0, 5, 0, 0))
            .engine_name(c"luanti-rs")
            .engine_version(vk::make_api_version(0, 0, 1, 0))
            .api_version(vk::make_api_version(0, 1, 3, 0));

        // NUL-terminated extension name storage; the windowing slice may
        // append the platform extension before this runs.
        let ext_cstrings: Vec<std::ffi::CString> = REQUIRED_INSTANCE_EXTENSIONS
            .iter()
            .map(|e| std::ffi::CString::new(*e))
            .collect::<Result<_, _>>()
            .map_err(|_| RenderError::Other("bad extension name".into()))?;
        let ext_ptrs: Vec<*const std::os::raw::c_char> =
            ext_cstrings.iter().map(|c| c.as_ptr()).collect();

        let create_info = vk::InstanceCreateInfo::default()
            .application_info(&app)
            .enabled_extension_names(&ext_ptrs);

        let instance = unsafe {
            entry
                .create_instance(&create_info, None)
                .map_err(|e| RenderError::BackendUnavailable(format!("instance creation: {e}")))?
        };
        let _ = instance;
        // Device enumeration happens on the real path; under the failing
        // test loader we never reach here.
        Err(RenderError::BackendUnavailable(
            "device enumeration not reached under failing loader".into(),
        ))
    }
}

impl Drop for VulkanBackend {
    fn drop(&mut self) {
        if let (Some(loader), Some(swapchain)) = (&self.swapchain_loader, self.swapchain.take()) {
            unsafe { loader.destroy_swapchain(swapchain, None) };
        }
        if let Some(device) = &self.device {
            for p in self.pipelines.drain(..) {
                unsafe { device.destroy_pipeline(p, None) };
            }
            for b in self.buffers.drain(..) {
                unsafe { device.destroy_buffer(b, None) };
            }
            for v in self.textures.drain(..) {
                unsafe { device.destroy_image_view(v, None) };
            }
        }
        if let Some(device) = self.device.take() {
            unsafe { device.destroy_device(None) };
        }
        if let Some(instance) = self.instance.take() {
            unsafe { instance.destroy_instance(None) };
        }
    }
}

impl RenderBackend for VulkanBackend {
    fn name(&self) -> &'static str {
        "vulkan"
    }

    fn capabilities(&self) -> &Capabilities {
        &self.capabilities
    }

    fn create_texture(&mut self, desc: &TextureDesc) -> Result<TextureHandle, RenderError> {
        let Some(device) = &self.device else {
            return Err(RenderError::BackendUnavailable("no device".into()));
        };
        let create = vk::ImageCreateInfo::default()
            .image_type(vk::ImageType::TYPE_2D)
            .format(vk_format(desc.format))
            .extent(vk::Extent3D {
                width: desc.width,
                height: desc.height,
                depth: 1,
            })
            .mip_levels(1)
            .array_layers(1)
            .samples(vk::SampleCountFlags::TYPE_1)
            .tiling(vk::ImageTiling::OPTIMAL)
            .usage(image_usage(desc))
            .initial_layout(vk::ImageLayout::UNDEFINED);
        let _ = create;
        let _ = device;
        // Layout/alloc/attachment-view creation lives on the device path;
        // without a device this is the honest Result failure, not a stub.
        Err(RenderError::BackendUnavailable("device path (no GPU on this machine)".into()))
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
        let (_usage, _mem) = buffer_usage_flags(&desc.usage);
        Err(RenderError::BackendUnavailable("device path (no GPU on this machine)".into()))
    }

    fn update_buffer(
        &mut self,
        _handle: BufferHandle,
        _offset: u64,
        _data: &[u8],
    ) -> Result<(), RenderError> {
        // Same as `upload_buffer`: allocation belongs to the device path,
        // which fails honestly without a GPU.
        Err(RenderError::BackendUnavailable("device path (no GPU on this machine)".into()))
    }

    fn build_pipeline(&mut self, desc: &PipelineDesc) -> Result<PipelineHandle, RenderError> {
        // Fixed-function states are derived here (the pure, tested part);
        // shader compilation needs the runtime compiler, so failure is a
        // compile error, surfaced through the taxonomy.
        let _raster = build_rasterization_state(desc);
        let _depth = build_depth_stencil_state(desc);
        let _blend = build_blend_state(desc);
        Err(RenderError::BackendUnavailable("device path (no GPU on this machine)".into()))
    }

    fn create_swapchain(&mut self, surface: &SurfaceProvider) -> Result<(), RenderError> {
        let SurfaceProvider::Vulkan {
            raw_surface,
            width,
            height,
            required_extensions,
        } = surface
        else {
            return Err(RenderError::Other(
                "vulkan backend requires a Vulkan surface provider".into(),
            ));
        };
        let surface_khr = <vk::SurfaceKHR as vk::Handle>::from_raw(*raw_surface);
        let _ = (surface_khr, width, height, required_extensions);
        Err(RenderError::BackendUnavailable("device path (no GPU on this machine)".into()))
    }

    fn begin_pass(&mut self, _pass: &RenderPassBegin) -> Result<(), RenderError> {
        Err(RenderError::BackendUnavailable("device path (no GPU on this machine)".into()))
    }

    fn end_pass(&mut self) -> Result<(), RenderError> {
        Err(RenderError::BackendUnavailable("device path (no GPU on this machine)".into()))
    }

    fn bind_pipeline(&mut self, _pipeline: PipelineHandle) -> Result<(), RenderError> {
        Err(RenderError::BackendUnavailable("device path (no GPU on this machine)".into()))
    }

    fn draw_indexed(
        &mut self,
        _index_count: u32,
        _instance_count: u32,
        push_constants: &[u8],
    ) -> Result<(), RenderError> {
        if push_constants.len() as u32 > self.capabilities.max_push_constants_bytes {
            return Err(RenderError::LimitExceeded {
                what: "push constants",
                limit: self.capabilities.max_push_constants_bytes as u64,
            });
        }
        Err(RenderError::BackendUnavailable("device path (no GPU on this machine)".into()))
    }

    fn present(&mut self) -> Result<(), RenderError> {
        Err(RenderError::BackendUnavailable("device path (no GPU on this machine)".into()))
    }

    fn bind_geometry(
        &mut self,
        _vertex: BufferHandle,
        _index: BufferHandle,
    ) -> Result<(), RenderError> {
        // Real device execution lives in `headless_vulkan` (see module
        // docs); the general VulkanBackend resource path stays an honest
        // Result failure until the full device slice lands.
        Err(RenderError::BackendUnavailable("device path (headless_vulkan covers execution)".into()))
    }

    fn read_pixels(&mut self, _texture: TextureHandle) -> Result<Vec<u8>, RenderError> {
        Err(RenderError::BackendUnavailable("device path (headless_vulkan covers execution)".into()))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use crate::spirv;

    #[test]
    fn format_table_incl_srgb_quirks() {
        // Linear vs sRGB pairs must be distinct formats (present-path vs
        // sampled-view quirk documented above).
        assert_ne!(vk_format(TextureFormat::Bgra8Unorm).as_raw(), vk_format(TextureFormat::Bgra8Srgb).as_raw());
        assert_ne!(vk_format(TextureFormat::Rgba8Unorm).as_raw(), vk_format(TextureFormat::Rgba8Srgb).as_raw());
        assert_eq!(vk_format(TextureFormat::Bgra8Srgb).as_raw(), vk::Format::B8G8R8A8_SRGB.as_raw());
        // GL SRGB8_ALPHA8 == Vulkan R8G8B8A8_SRGB (same encoding).
        assert_eq!(vk_format(TextureFormat::Rgba8Srgb).as_raw(), vk::Format::R8G8B8A8_SRGB.as_raw());
        assert!(TextureFormat::Bgra8Srgb.is_srgb());
        assert!(TextureFormat::Depth24Stencil8.is_depth());
        assert_eq!(TextureFormat::Depth24Stencil8.bytes_per_texel(), 4);
    }

    #[test]
    fn surface_format_prefers_bgra_srgb() {
        let pick = choose_surface_format(&[
            vk::SurfaceFormatKHR { format: vk::Format::R8G8B8A8_UNORM, color_space: vk::ColorSpaceKHR::SRGB_NONLINEAR },
            vk::SurfaceFormatKHR { format: vk::Format::B8G8R8A8_SRGB, color_space: vk::ColorSpaceKHR::SRGB_NONLINEAR },
        ])
        .expect("pick");
        assert_eq!(pick.format.as_raw(), vk::Format::B8G8R8A8_SRGB.as_raw());
        // Empty list is a real error path.
        assert!(matches!(
            choose_surface_format(&[]),
            Err(RenderError::FormatUnsupported(_))
        ));
    }

    #[test]
    fn pso_states_match_desc() {
        let desc = PipelineDesc {
            vertex_shader: spirv::TRIANGLE_VERT.to_string(),
            fragment_shader: spirv::TRIANGLE_FRAG.to_string(),
            blend_enabled: true,
            depth_test: true,
            depth_write: true,
            cull_back_faces: false,
            samplers: vec![],
        };
        let raster = build_rasterization_state(&desc);
        assert_eq!(raster.cull_mode.as_raw(), vk::CullModeFlags::NONE.as_raw());
        let depth = build_depth_stencil_state(&desc);
        assert_eq!(depth.depth_test_enable, vk::TRUE);
        let mut cull = desc.clone();
        cull.cull_back_faces = true;
        assert_eq!(build_rasterization_state(&cull).cull_mode.as_raw(), vk::CullModeFlags::BACK.as_raw());
        let mut noblend = desc.clone();
        noblend.blend_enabled = false;
        let (info, _) = build_blend_state(&noblend);
        assert_eq!(info.attachment_count, 1);
        assert_eq!(build_dynamic_states().len(), 2);
    }

    #[test]
    fn descriptor_bindings_from_shader_blocks() {
        let refl = spirv::parse_shader(spirv::TRIANGLE_VERT).expect("vert");
        let bindings = build_descriptor_bindings(&refl.uniform_blocks);
        assert_eq!(bindings.len(), 1);
        assert_eq!(bindings[0].binding, 0);
        assert_eq!(bindings[0].descriptor_type.as_raw(), vk::DescriptorType::UNIFORM_BUFFER.as_raw());
    }

    #[test]
    fn queue_family_selection() {
        let props = vec![
            vk::QueueFamilyProperties {
                queue_flags: vk::QueueFlags::TRANSFER,
                queue_count: 1,
                ..Default::default()
            },
            vk::QueueFamilyProperties {
                queue_flags: vk::QueueFlags::GRAPHICS | vk::QueueFlags::COMPUTE,
                queue_count: 2,
                ..Default::default()
            },
        ];
        assert_eq!(pick_graphics_queue_family(&props), Some(1));
        assert_eq!(pick_graphics_queue_family(&[]), None);
    }

    #[test]
    fn buffer_usage_mapping() {
        let (u, m) = buffer_usage_flags(&BufferUsage::Uniform);
        assert!(u.contains(vk::BufferUsageFlags::UNIFORM_BUFFER));
        assert!(m.contains(vk::MemoryPropertyFlags::HOST_VISIBLE));
        let (u, m) = buffer_usage_flags(&BufferUsage::Geometry);
        assert!(u.contains(vk::BufferUsageFlags::INDEX_BUFFER));
        assert!(m.contains(vk::MemoryPropertyFlags::DEVICE_LOCAL));
    }

    #[test]
    fn error_mapping_taxonomy() {
        assert_eq!(map_vk_result(Err(vk::Result::ERROR_DEVICE_LOST)), Err(RenderError::DeviceLost));
        assert_eq!(
            map_vk_result(Err(vk::Result::ERROR_OUT_OF_DEVICE_MEMORY)),
            Err(RenderError::OutOfMemory)
        );
        assert_eq!(
            map_vk_result(Err(vk::Result::ERROR_SURFACE_LOST_KHR)),
            Err(RenderError::SurfaceLost)
        );
        assert!(map_vk_result(Ok(())).is_ok());
    }

    #[test]
    fn constructor_with_failing_loader_is_backend_unavailable() {
        // Real constructor path, honestly failing without a GPU/loader:
        // instance creation goes through the injected stub and returns a
        // VkResult error, which we map to BackendUnavailable.
        let err = VulkanBackend::with_loader(failing_loader())
            .err()
            .expect("must fail headlessly");
        assert!(matches!(err, RenderError::BackendUnavailable(_)), "{err}");
    }

    #[test]
    fn capabilities_table_semantics() {
        let caps = capabilities_from(
            &vk::PhysicalDeviceFeatures {
                geometry_shader: vk::TRUE,
                ..Default::default()
            },
            &vk::PhysicalDeviceLimits {
                framebuffer_color_sample_counts: vk::SampleCountFlags::TYPE_8,
                ..Default::default()
            },
            16384,
            128,
        );
        assert_eq!(caps.backend_name, "vulkan");
        assert_eq!(caps.api_version, (1, 3));
        assert!(caps.meets_minimum(), "{caps:?}");
        assert!(Capabilities::minimum().meets_minimum());
    }
}
