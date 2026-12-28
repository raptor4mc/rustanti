/*
 * luanti-render — render backend foundation.
 * Copyright (C) 2026 the Luanti Rust port contributors
 * SPDX-License-Identifier: LGPL-2.1-or-later
 */

//! Headless Vulkan device path: real driver execution, no surface.
//!
//! This is the execution-tested slice of the Vulkan backend. It runs on
//! any real loader (the system `libvulkan.so.1` via `Entry::load`, which
//! dlopen-resolves the loader — the ICD set then includes Mesa's llvmpipe
//! CPU driver, see `vulkaninfo`). The frame is entirely offscreen:
//! color-attachment image → render pass (clear + one vertex-colored
//! triangle, geometry generated from `gl_VertexIndex`, no vertex buffers
//! needed) → `vkCmdCopyImageToBuffer` → host-visible readback.
//!
//! SPIR-V: the shared GLSL sources in `assets/triangle.{vert,frag}` are
//! compiled once with `glslangValidator -V` (glslang ≥ 15) and the binaries
//! are embedded via `include_bytes!` — the same bytes a runtime shaderc
//! build would hand the driver. The GL path compiles the equivalent
//! `gl_VertexID` sources straight from string.
//!
//! llvmpipe quirks honoured here:
//! * no real device-local memory — the memory-type search prefers
//!   DEVICE_LOCAL but falls back to any usable type (llvmpipe reports a
//!   small DEVICE_LOCAL heap backed by host RAM);
//! * everything single-queue, single-sample, tiny frames — CPU
//!   rasterization is slow.

#![allow(dead_code)]

use std::ffi::CStr;

use ash::vk;
use ash::Entry;

use crate::backend::RenderError;

/// Compiled world shaders (glslangValidator -V, committed binaries).
const WORLD_VERT_SPV: &[u8] = include_bytes!("../assets/world.vert.spv");
const WORLD_FRAG_SPV: &[u8] = include_bytes!("../assets/world.frag.spv");

/// Compiled triangle shaders (Vulkan environment, glslangValidator -V).
const VERT_SPV: &[u8] = include_bytes!("../assets/triangle.vert.spv");
const FRAG_SPV: &[u8] = include_bytes!("../assets/triangle.frag.spv");

/// Clear color used by both backend device tests: (0.08, 0.16, 0.32, 1.0).
pub const CLEAR: [f32; 4] = [0.08, 0.16, 0.32, 1.0];

/// Result of one headless frame: RGBA8 pixels + what actually drove them.
#[derive(Debug, Clone)]
pub struct HeadlessFrame {
    /// Width × height × 4 bytes, RGBA8, top-to-bottom (same order the GL
    /// readback uses, so callers can treat both identically).
    pub pixels: Vec<u8>,
    pub width: u32,
    pub height: u32,
    /// Real `VkPhysicalDeviceProperties::deviceName`, e.g. "llvmpipe".
    pub device_name: String,
    /// Driver-reported Vulkan version (major, minor).
    pub api_version: (u32, u32),
}

fn vk_err(e: vk::Result, what: &'static str) -> RenderError {
    match e {
        vk::Result::ERROR_OUT_OF_HOST_MEMORY | vk::Result::ERROR_OUT_OF_DEVICE_MEMORY => {
            RenderError::OutOfMemory
        }
        vk::Result::ERROR_DEVICE_LOST => RenderError::DeviceLost,
        other => RenderError::Other(format!("{what}: vulkan error {other:?}")),
    }
}

/// Result of one headless world frame.
#[derive(Debug, Clone)]
pub struct MeshFrame {
    pub pixels: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub device_name: String,
    pub index_count: u32,
}

/// Input for one offscreen world frame (real vertex buffers + camera).
pub struct MeshFrameParams<'a> {
    /// Interleaved vertices, stride 28: pos 3×f32 + color 4×f32 (RGBA,
    /// linear 0..1).
    pub vertices: &'a [u8],
    /// Triangle-list indices (u32 LE).
    pub indices: &'a [u32],
    /// Projection × view, column-major (as GLSL std mat4 expects).
    pub mvp: [f32; 16],
    /// Fog/sky color rgb + fog start distance in `.a`.
    pub fog_color: [f32; 3],
    pub fog_start: f32,
    /// Distance over which fog saturates.
    pub fog_transition: f32,
    pub clear: [f32; 4],
}

fn find_memory_type(
    req_bits: u32,
    props: &vk::PhysicalDeviceMemoryProperties,
    flags: vk::MemoryPropertyFlags,
) -> Option<u32> {
    (0..props.memory_type_count).find(|&i| {
        req_bits & (1 << i) != 0
            && props.memory_types[i as usize].property_flags.contains(flags)
    })
}

/// Requires `must` flags, *prefers* `prefer` (llvmpipe fallback: the
/// DEVICE_LOCAL heap exists but is host RAM anyway).
fn find_memory_type_prefer(
    req_bits: u32,
    props: &vk::PhysicalDeviceMemoryProperties,
    must: vk::MemoryPropertyFlags,
    prefer: vk::MemoryPropertyFlags,
) -> Option<u32> {
    find_memory_type(req_bits, props, must | prefer)
        .or_else(|| find_memory_type(req_bits, props, must))
}

/// A live instance + device on the real loader. Drop destroys in order.
pub struct HeadlessDevice {
    entry: Entry,
    instance: ash::Instance,
    device: ash::Device,
    mem_props: vk::PhysicalDeviceMemoryProperties,
    queue_family: u32,
    pub device_name: String,
    pub api_version: (u32, u32),
}

impl Drop for HeadlessDevice {
    fn drop(&mut self) {
        unsafe {
            self.device.destroy_device(None);
            self.instance.destroy_instance(None);
        }
    }
}

impl HeadlessDevice {
    /// Open the real loader and create a device on the first physical
    /// device with a graphics queue (llvmpipe preferred by name, so CPU
    /// runs are deterministic when other ICDs are present but broken).
    pub fn open() -> Result<Self, RenderError> {
        // Real loader: dlopen libvulkan.so.1, resolve the ICD set.
        // SAFETY: loading the loader is `unsafe` per ash; resolution can
        // only misbehave with a corrupt system Vulkan library.
        let entry =
            unsafe { Entry::load() }.map_err(|e| RenderError::BackendUnavailable(format!("vulkan loader: {e}")))?;
        let app = vk::ApplicationInfo::default()
            .application_name(c"luanti-headless")
            .api_version(vk::make_api_version(0, 1, 3, 0));
        let instance = unsafe {
            entry
                .create_instance(
                    &vk::InstanceCreateInfo::default().application_info(&app),
                    None,
                )
                .map_err(|e| RenderError::BackendUnavailable(format!("instance: {e}")))?
        };
        let pick = (|| {
            let devices = unsafe {
                instance
                    .enumerate_physical_devices()
                    .map_err(|e| RenderError::BackendUnavailable(format!("enumerate: {e}")))?
            };
            let mut fallback: Option<(vk::PhysicalDevice, vk::PhysicalDeviceProperties)> = None;
            for pd in devices {
                let props = unsafe { instance.get_physical_device_properties(pd) };
                let name = unsafe { CStr::from_ptr(props.device_name.as_ptr()) }
                    .to_string_lossy()
                    .into_owned();
                let qfams = unsafe { instance.get_physical_device_queue_family_properties(pd) };
                let qfam = qfams
                    .iter()
                    .position(|q| q.queue_flags.contains(vk::QueueFlags::GRAPHICS));
                if let Some(qfam) = qfam {
                    if name.contains("llvmpipe") {
                        return Ok((pd, props, qfam as u32));
                    }
                    if fallback.is_none() {
                        fallback = Some((pd, props));
                    }
                }
            }
            match fallback {
                Some((pd, props)) => {
                    let qfams =
                        unsafe { instance.get_physical_device_queue_family_properties(pd) };
                    let qfam = qfams
                        .iter()
                        .position(|q| q.queue_flags.contains(vk::QueueFlags::GRAPHICS))
                        .unwrap_or_else(|| panic!("graphics queue vanished mid-pick"));
                    Ok((pd, props, qfam as u32))
                }
                None => Err(RenderError::BackendUnavailable(
                    "no physical device with a graphics queue".into(),
                )),
            }
        })();
        let (pd, props, queue_family) = pick.inspect_err(|_| unsafe {
            instance.destroy_instance(None);
        })?;
        let mem_props = unsafe { instance.get_physical_device_memory_properties(pd) };
        let device_name = unsafe { CStr::from_ptr(props.device_name.as_ptr()) }
            .to_string_lossy()
            .into_owned();
        let queue_info = [vk::DeviceQueueCreateInfo::default()
            .queue_family_index(queue_family)
            .queue_priorities(&[1.0])];
        let device = unsafe {
            instance
                .create_device(
                    pd,
                    &vk::DeviceCreateInfo::default().queue_create_infos(&queue_info),
                    None,
                )
                .inspect_err(|_| instance.destroy_instance(None))
                .map_err(|e| RenderError::BackendUnavailable(format!("device: {e}")))?
        };
        Ok(HeadlessDevice {
            entry,
            instance,
            device,
            mem_props,
            queue_family,
            device_name,
            api_version: (
                vk::api_version_major(props.api_version),
                vk::api_version_minor(props.api_version),
            ),
        })
    }

    /// Render one offscreen cleared + triangle frame and read it back.
    pub fn render_triangle(&self, width: u32, height: u32) -> Result<HeadlessFrame, RenderError> {
        let device = &self.device;

        // Color attachment image (COLOR_ATTACHMENT | TRANSFER_SRC).
        let image = unsafe {
            device
                .create_image(
                    &vk::ImageCreateInfo::default()
                        .image_type(vk::ImageType::TYPE_2D)
                        .format(vk::Format::R8G8B8A8_UNORM)
                        .extent(vk::Extent3D { width, height, depth: 1 })
                        .mip_levels(1)
                        .array_layers(1)
                        .samples(vk::SampleCountFlags::TYPE_1)
                        .tiling(vk::ImageTiling::OPTIMAL)
                        .usage(
                            vk::ImageUsageFlags::COLOR_ATTACHMENT
                                | vk::ImageUsageFlags::TRANSFER_SRC,
                        )
                        .initial_layout(vk::ImageLayout::UNDEFINED),
                    None,
                )
                .map_err(|e| vk_err(e, "create_image"))?
        };
        let img_req = unsafe { device.get_image_memory_requirements(image) };
        let img_mem = self.alloc_bind(&img_req, vk::MemoryPropertyFlags::DEVICE_LOCAL, |m| {
            unsafe { device.bind_image_memory(image, m, 0) }
                .map_err(|e| vk_err(e, "bind_image_memory"))
        })?;
        let image_view = unsafe {
            device
                .create_image_view(
                    &vk::ImageViewCreateInfo::default()
                        .image(image)
                        .view_type(vk::ImageViewType::TYPE_2D)
                        .format(vk::Format::R8G8B8A8_UNORM)
                        .subresource_range(vk::ImageSubresourceRange {
                            aspect_mask: vk::ImageAspectFlags::COLOR,
                            level_count: 1,
                            layer_count: 1,
                            ..Default::default()
                        }),
                    None,
                )
                .map_err(|e| vk_err(e, "create_image_view"))?
        };

        // Render pass: clear load op, final layout TRANSFER_SRC so the
        // copy after the pass needs no manual barrier on the image.
        let attachment = vk::AttachmentDescription::default()
            .format(vk::Format::R8G8B8A8_UNORM)
            .samples(vk::SampleCountFlags::TYPE_1)
            .load_op(vk::AttachmentLoadOp::CLEAR)
            .store_op(vk::AttachmentStoreOp::STORE)
            .stencil_load_op(vk::AttachmentLoadOp::DONT_CARE)
            .stencil_store_op(vk::AttachmentStoreOp::DONT_CARE)
            .initial_layout(vk::ImageLayout::UNDEFINED)
            .final_layout(vk::ImageLayout::TRANSFER_SRC_OPTIMAL);
        let color_ref = vk::AttachmentReference::default()
            .attachment(0)
            .layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL);
        let color_refs = [color_ref];
        let subpass = vk::SubpassDescription::default()
            .pipeline_bind_point(vk::PipelineBindPoint::GRAPHICS)
            .color_attachments(&color_refs);
        let render_pass = unsafe {
            device
                .create_render_pass(
                    &vk::RenderPassCreateInfo::default()
                        .attachments(&[attachment])
                        .subpasses(&[subpass]),
                    None,
                )
                .map_err(|e| vk_err(e, "create_render_pass"))?
        };
        let framebuffer = unsafe {
            device
                .create_framebuffer(
                    &vk::FramebufferCreateInfo::default()
                        .render_pass(render_pass)
                        .attachments(&[image_view])
                        .width(width)
                        .height(height)
                        .layers(1),
                    None,
                )
                .map_err(|e| vk_err(e, "create_framebuffer"))?
        };

        // Pipeline: embedded SPIR-V, empty layout, no vertex buffers.
        let vs_module = self.spirv_module(VERT_SPV)?;
        let fs_module = self.spirv_module(FRAG_SPV)?;
        let stages = [
            vk::PipelineShaderStageCreateInfo::default()
                .stage(vk::ShaderStageFlags::VERTEX)
                .module(vs_module)
                .name(c"main"),
            vk::PipelineShaderStageCreateInfo::default()
                .stage(vk::ShaderStageFlags::FRAGMENT)
                .module(fs_module)
                .name(c"main"),
        ];
        let dynamic_states = [vk::DynamicState::VIEWPORT, vk::DynamicState::SCISSOR];
        let dynamic =
            vk::PipelineDynamicStateCreateInfo::default().dynamic_states(&dynamic_states);
        let blend_attachment = vk::PipelineColorBlendAttachmentState::default()
            .color_write_mask(vk::ColorComponentFlags::RGBA);
        let empty_layout_info = vk::PipelineLayoutCreateInfo::default();
        let pipeline_layout = unsafe {
            device
                .create_pipeline_layout(&empty_layout_info, None)
                .map_err(|e| vk_err(e, "create_pipeline_layout"))?
        };
        let vertex_input = vk::PipelineVertexInputStateCreateInfo::default();
        let input_assembly = vk::PipelineInputAssemblyStateCreateInfo::default()
            .topology(vk::PrimitiveTopology::TRIANGLE_LIST);
        let viewport_state = vk::PipelineViewportStateCreateInfo::default()
            .viewport_count(1)
            .scissor_count(1);
        let rasterization = vk::PipelineRasterizationStateCreateInfo::default()
            .polygon_mode(vk::PolygonMode::FILL)
            .cull_mode(vk::CullModeFlags::NONE)
            .line_width(1.0);
        let multisample = vk::PipelineMultisampleStateCreateInfo::default()
            .rasterization_samples(vk::SampleCountFlags::TYPE_1);
        let blend_attachments = [blend_attachment];
        let color_blend = vk::PipelineColorBlendStateCreateInfo::default()
            .attachments(&blend_attachments);
        let pipeline_info = vk::GraphicsPipelineCreateInfo::default()
            .stages(&stages)
            .vertex_input_state(&vertex_input)
            .input_assembly_state(&input_assembly)
            .viewport_state(&viewport_state)
            .rasterization_state(&rasterization)
            .multisample_state(&multisample)
            .color_blend_state(&color_blend)
            .dynamic_state(&dynamic)
            .layout(pipeline_layout)
            .render_pass(render_pass)
            .subpass(0);
        let pipeline = unsafe {
            device
                .create_graphics_pipelines(vk::PipelineCache::null(), &[pipeline_info], None)
                .map_err(|(_, e)| vk_err(e, "create_graphics_pipelines"))?
                .remove(0)
        };

        // Host-visible readback buffer.
        let px = (width as vk::DeviceSize) * (height as vk::DeviceSize) * 4;
        let buffer = unsafe {
            device
                .create_buffer(
                    &vk::BufferCreateInfo::default()
                        .size(px)
                        .usage(vk::BufferUsageFlags::TRANSFER_DST),
                    None,
                )
                .map_err(|e| vk_err(e, "create_buffer"))?
        };
        let buf_req = unsafe { device.get_buffer_memory_requirements(buffer) };
        let buf_mem = self.alloc_bind(
            &buf_req,
            vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT,
            |m| unsafe { device.bind_buffer_memory(buffer, m, 0) }
                .map_err(|e| vk_err(e, "bind_buffer_memory")),
        )?;

        let pool = unsafe {
            device
                .create_command_pool(
                    &vk::CommandPoolCreateInfo::default()
                        .flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER)
                        .queue_family_index(self.queue_family),
                    None,
                )
                .map_err(|e| vk_err(e, "create_command_pool"))?
        };
        let cmd = unsafe {
            device
                .allocate_command_buffers(
                    &vk::CommandBufferAllocateInfo::default()
                        .command_pool(pool)
                        .level(vk::CommandBufferLevel::PRIMARY)
                        .command_buffer_count(1),
                )
                .map_err(|e| vk_err(e, "allocate_command_buffers"))?
                .remove(0)
        };

        let submit = (|| unsafe {
            device
                .begin_command_buffer(
                    cmd,
                    &vk::CommandBufferBeginInfo::default()
                        .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT),
                )
                .map_err(|e| vk_err(e, "begin_command_buffer"))?;
            device.cmd_begin_render_pass(
                cmd,
                &vk::RenderPassBeginInfo::default()
                    .render_pass(render_pass)
                    .framebuffer(framebuffer)
                    .render_area(vk::Rect2D {
                        offset: vk::Offset2D { x: 0, y: 0 },
                        extent: vk::Extent2D { width, height },
                    })
                    .clear_values(&[vk::ClearValue {
                        color: vk::ClearColorValue { float32: CLEAR },
                    }]),
                vk::SubpassContents::INLINE,
            );
            device.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::GRAPHICS, pipeline);
            device.cmd_set_viewport(
                cmd,
                0,
                &[vk::Viewport {
                    x: 0.0,
                    y: 0.0,
                    width: width as f32,
                    height: height as f32,
                    min_depth: 0.0,
                    max_depth: 1.0,
                }],
            );
            device.cmd_set_scissor(
                cmd,
                0,
                &[vk::Rect2D {
                    offset: vk::Offset2D { x: 0, y: 0 },
                    extent: vk::Extent2D { width, height },
                }],
            );
            device.cmd_draw(cmd, 3, 1, 0, 0);
            device.cmd_end_render_pass(cmd);
            device.cmd_copy_image_to_buffer(
                cmd,
                image,
                vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                buffer,
                &[vk::BufferImageCopy {
                    buffer_offset: 0,
                    buffer_row_length: 0,
                    buffer_image_height: 0,
                    image_subresource: vk::ImageSubresourceLayers {
                        aspect_mask: vk::ImageAspectFlags::COLOR,
                        mip_level: 0,
                        base_array_layer: 0,
                        layer_count: 1,
                    },
                    image_offset: vk::Offset3D { x: 0, y: 0, z: 0 },
                    image_extent: vk::Extent3D { width, height, depth: 1 },
                }],
            );
            // Make the transfer visible to the host before mapping.
            device.cmd_pipeline_barrier(
                cmd,
                vk::PipelineStageFlags::TRANSFER,
                vk::PipelineStageFlags::HOST,
                vk::DependencyFlags::empty(),
                &[vk::MemoryBarrier::default()
                    .src_access_mask(vk::AccessFlags::TRANSFER_WRITE)
                    .dst_access_mask(vk::AccessFlags::HOST_READ)],
                &[vk::BufferMemoryBarrier::default()
                    .src_access_mask(vk::AccessFlags::TRANSFER_WRITE)
                    .dst_access_mask(vk::AccessFlags::HOST_READ)
                    .buffer(buffer)
                    .size(vk::WHOLE_SIZE)],
                &[],
            );
            device
                .end_command_buffer(cmd)
                .map_err(|e| vk_err(e, "end_command_buffer"))?;
            device
                .queue_submit(
                    device.get_device_queue(self.queue_family, 0),
                    &[vk::SubmitInfo::default().command_buffers(&[cmd])],
                    vk::Fence::null(),
                )
                .map_err(|e| vk_err(e, "queue_submit"))?;
            device
                .device_wait_idle()
                .map_err(|e| vk_err(e, "device_wait_idle"))?;
            let ptr = device
                .map_memory(
                    buf_mem,
                    0,
                    px,
                    vk::MemoryMapFlags::empty(),
                )
                .map_err(|e| vk_err(e, "map_memory"))?;
            let pixels =
                std::slice::from_raw_parts(ptr.cast::<u8>(), px as usize).to_vec();
            device.unmap_memory(buf_mem);
            Ok(pixels)
        })();

        // Teardown regardless of outcome (no unwrap: ignore destroy-time).
        unsafe {
            device.free_command_buffers(pool, &[cmd]);
            device.destroy_command_pool(pool, None);
            device.destroy_buffer(buffer, None);
            device.free_memory(buf_mem, None);
            device.destroy_pipeline(pipeline, None);
            device.destroy_pipeline_layout(pipeline_layout, None);
            device.destroy_shader_module(fs_module, None);
            device.destroy_shader_module(vs_module, None);
            device.destroy_framebuffer(framebuffer, None);
            device.destroy_render_pass(render_pass, None);
            device.destroy_image_view(image_view, None);
            device.free_memory(img_mem, None);
            device.destroy_image(image, None);
        }
        let pixels = submit?;
        Ok(HeadlessFrame {
            pixels,
            width,
            height,
            device_name: self.device_name.clone(),
            api_version: self.api_version,
        })
    }

    /// Render one offscreen world frame: real vertex/index buffers (terrain
    /// meshes from the content_mapblock pipeline), view+projection push
    /// constants, depth-tested, fog in the fragment shader, copy-to-buffer
    /// readback. Same llvmpipe-friendly discipline as `render_triangle`.
    pub fn render_mesh(
        &self,
        width: u32,
        height: u32,
        params: &MeshFrameParams<'_>,
    ) -> Result<MeshFrame, RenderError> {
        if params.vertices.is_empty() || !params.vertices.len().is_multiple_of(28) {
            return Err(RenderError::Other(format!(
                "vertex buffer must be non-empty, 28-byte stride (got {} bytes)",
                params.vertices.len()
            )));
        }
        if params.indices.is_empty() || !params.indices.len().is_multiple_of(3) {
            return Err(RenderError::Other("index buffer must be non-empty, multiple of 3".into()));
        }
        let device = &self.device;
        let index_count = params.indices.len() as u32;

        // Color attachment (COLOR_ATTACHMENT | TRANSFER_SRC).
        let image = unsafe {
            device
                .create_image(
                    &vk::ImageCreateInfo::default()
                        .image_type(vk::ImageType::TYPE_2D)
                        .format(vk::Format::R8G8B8A8_UNORM)
                        .extent(vk::Extent3D { width, height, depth: 1 })
                        .mip_levels(1)
                        .array_layers(1)
                        .samples(vk::SampleCountFlags::TYPE_1)
                        .tiling(vk::ImageTiling::OPTIMAL)
                        .usage(vk::ImageUsageFlags::COLOR_ATTACHMENT | vk::ImageUsageFlags::TRANSFER_SRC)
                        .initial_layout(vk::ImageLayout::UNDEFINED),
                    None,
                )
                .map_err(|e| vk_err(e, "create_image"))?
        };
        let img_req = unsafe { device.get_image_memory_requirements(image) };
        let img_mem = self.alloc_bind(&img_req, vk::MemoryPropertyFlags::DEVICE_LOCAL, |m| {
            unsafe { device.bind_image_memory(image, m, 0) }
                .map_err(|e| vk_err(e, "bind_image_memory"))
        })?;
        let image_view = unsafe {
            device
                .create_image_view(
                    &vk::ImageViewCreateInfo::default()
                        .image(image)
                        .view_type(vk::ImageViewType::TYPE_2D)
                        .format(vk::Format::R8G8B8A8_UNORM)
                        .subresource_range(vk::ImageSubresourceRange {
                            aspect_mask: vk::ImageAspectFlags::COLOR,
                            level_count: 1,
                            layer_count: 1,
                            ..Default::default()
                        }),
                    None,
                )
                .map_err(|e| vk_err(e, "create_image_view"))?
        };

        // Depth attachment (D32, llvmpipe-supported).
        let depth = unsafe {
            device
                .create_image(
                    &vk::ImageCreateInfo::default()
                        .image_type(vk::ImageType::TYPE_2D)
                        .format(vk::Format::D32_SFLOAT)
                        .extent(vk::Extent3D { width, height, depth: 1 })
                        .mip_levels(1)
                        .array_layers(1)
                        .samples(vk::SampleCountFlags::TYPE_1)
                        .tiling(vk::ImageTiling::OPTIMAL)
                        .usage(vk::ImageUsageFlags::DEPTH_STENCIL_ATTACHMENT)
                        .initial_layout(vk::ImageLayout::UNDEFINED),
                    None,
                )
                .map_err(|e| vk_err(e, "create_depth_image"))?
        };
        let depth_req = unsafe { device.get_image_memory_requirements(depth) };
        let depth_mem = self.alloc_bind(&depth_req, vk::MemoryPropertyFlags::DEVICE_LOCAL, |m| {
            unsafe { device.bind_image_memory(depth, m, 0) }
                .map_err(|e| vk_err(e, "bind_depth_memory"))
        })?;
        let depth_view = unsafe {
            device
                .create_image_view(
                    &vk::ImageViewCreateInfo::default()
                        .image(depth)
                        .view_type(vk::ImageViewType::TYPE_2D)
                        .format(vk::Format::D32_SFLOAT)
                        .subresource_range(vk::ImageSubresourceRange {
                            aspect_mask: vk::ImageAspectFlags::DEPTH,
                            level_count: 1,
                            layer_count: 1,
                            ..Default::default()
                        }),
                    None,
                )
                .map_err(|e| vk_err(e, "create_depth_view"))?
        };

        let attachment = vk::AttachmentDescription::default()
            .format(vk::Format::R8G8B8A8_UNORM)
            .samples(vk::SampleCountFlags::TYPE_1)
            .load_op(vk::AttachmentLoadOp::CLEAR)
            .store_op(vk::AttachmentStoreOp::STORE)
            .stencil_load_op(vk::AttachmentLoadOp::DONT_CARE)
            .stencil_store_op(vk::AttachmentStoreOp::DONT_CARE)
            .initial_layout(vk::ImageLayout::UNDEFINED)
            .final_layout(vk::ImageLayout::TRANSFER_SRC_OPTIMAL);
        let depth_attachment = vk::AttachmentDescription::default()
            .format(vk::Format::D32_SFLOAT)
            .samples(vk::SampleCountFlags::TYPE_1)
            .load_op(vk::AttachmentLoadOp::CLEAR)
            .store_op(vk::AttachmentStoreOp::DONT_CARE)
            .stencil_load_op(vk::AttachmentLoadOp::DONT_CARE)
            .stencil_store_op(vk::AttachmentStoreOp::DONT_CARE)
            .initial_layout(vk::ImageLayout::UNDEFINED)
            .final_layout(vk::ImageLayout::DEPTH_STENCIL_ATTACHMENT_OPTIMAL);
        let color_ref = vk::AttachmentReference::default()
            .attachment(0)
            .layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL);
        let depth_ref = vk::AttachmentReference::default()
            .attachment(1)
            .layout(vk::ImageLayout::DEPTH_STENCIL_ATTACHMENT_OPTIMAL);
        let color_refs = [color_ref];
        let subpass = vk::SubpassDescription::default()
            .pipeline_bind_point(vk::PipelineBindPoint::GRAPHICS)
            .color_attachments(&color_refs)
            .depth_stencil_attachment(&depth_ref);
        let render_pass = unsafe {
            device
                .create_render_pass(
                    &vk::RenderPassCreateInfo::default()
                        .attachments(&[attachment, depth_attachment])
                        .subpasses(&[subpass]),
                    None,
                )
                .map_err(|e| vk_err(e, "create_render_pass"))?
        };
        let attachments = [image_view, depth_view];
        let framebuffer = unsafe {
            device
                .create_framebuffer(
                    &vk::FramebufferCreateInfo::default()
                        .render_pass(render_pass)
                        .attachments(&attachments)
                        .width(width)
                        .height(height)
                        .layers(1),
                    None,
                )
                .map_err(|e| vk_err(e, "create_framebuffer"))?
        };

        // Pipeline: world SPIR-V, vertex buffers + push constants, depth on.
        let vs_module = self.spirv_module(WORLD_VERT_SPV)?;
        let fs_module = self.spirv_module(WORLD_FRAG_SPV)?;
        let stages = [
            vk::PipelineShaderStageCreateInfo::default()
                .stage(vk::ShaderStageFlags::VERTEX)
                .module(vs_module)
                .name(c"main"),
            vk::PipelineShaderStageCreateInfo::default()
                .stage(vk::ShaderStageFlags::FRAGMENT)
                .module(fs_module)
                .name(c"main"),
        ];
        let push_range = vk::PushConstantRange::default()
            .stage_flags(vk::ShaderStageFlags::VERTEX | vk::ShaderStageFlags::FRAGMENT)
            .offset(0)
            .size(96); // mat4 + 2 vec4
        let push_ranges = [push_range];
        let layout_info = vk::PipelineLayoutCreateInfo::default().push_constant_ranges(&push_ranges);
        let pipeline_layout = unsafe {
            device
                .create_pipeline_layout(&layout_info, None)
                .map_err(|e| vk_err(e, "create_pipeline_layout"))?
        };
        let binding = vk::VertexInputBindingDescription::default()
            .binding(0)
            .stride(28)
            .input_rate(vk::VertexInputRate::VERTEX);
        let attribs = [
            vk::VertexInputAttributeDescription::default()
                .location(0)
                .binding(0)
                .format(vk::Format::R32G32B32_SFLOAT)
                .offset(0),
            vk::VertexInputAttributeDescription::default()
                .location(1)
                .binding(0)
                .format(vk::Format::R32G32B32A32_SFLOAT)
                .offset(12),
        ];
        let bindings = [binding];
        let vertex_input = vk::PipelineVertexInputStateCreateInfo::default()
            .vertex_binding_descriptions(&bindings)
            .vertex_attribute_descriptions(&attribs);
        let input_assembly = vk::PipelineInputAssemblyStateCreateInfo::default()
            .topology(vk::PrimitiveTopology::TRIANGLE_LIST);
        let viewport_state = vk::PipelineViewportStateCreateInfo::default()
            .viewport_count(1)
            .scissor_count(1);
        let rasterization = vk::PipelineRasterizationStateCreateInfo::default()
            .polygon_mode(vk::PolygonMode::FILL)
            .cull_mode(vk::CullModeFlags::NONE)
            .line_width(1.0);
        let multisample = vk::PipelineMultisampleStateCreateInfo::default()
            .rasterization_samples(vk::SampleCountFlags::TYPE_1);
        let blend_attachment = vk::PipelineColorBlendAttachmentState::default()
            .color_write_mask(vk::ColorComponentFlags::RGBA);
        let blend_attachments = [blend_attachment];
        let color_blend = vk::PipelineColorBlendStateCreateInfo::default()
            .attachments(&blend_attachments);
        let depth_stencil = vk::PipelineDepthStencilStateCreateInfo::default()
            .depth_test_enable(true)
            .depth_write_enable(true)
            .depth_compare_op(vk::CompareOp::LESS_OR_EQUAL);
        let dynamic_states = [vk::DynamicState::VIEWPORT, vk::DynamicState::SCISSOR];
        let dynamic = vk::PipelineDynamicStateCreateInfo::default().dynamic_states(&dynamic_states);
        let pipeline_info = vk::GraphicsPipelineCreateInfo::default()
            .stages(&stages)
            .vertex_input_state(&vertex_input)
            .input_assembly_state(&input_assembly)
            .viewport_state(&viewport_state)
            .rasterization_state(&rasterization)
            .multisample_state(&multisample)
            .depth_stencil_state(&depth_stencil)
            .color_blend_state(&color_blend)
            .dynamic_state(&dynamic)
            .layout(pipeline_layout)
            .render_pass(render_pass)
            .subpass(0);
        let pipeline = unsafe {
            device
                .create_graphics_pipelines(vk::PipelineCache::null(), &[pipeline_info], None)
                .map_err(|(_, e)| vk_err(e, "create_graphics_pipelines"))?
                .remove(0)
        };

        // Geometry buffers (host-visible is fine on llvmpipe).
        let vbuf = self.upload_host_buffer(params.vertices, vk::BufferUsageFlags::VERTEX_BUFFER)?;
        let ibuf = self.upload_host_buffer(
            &bytemuck_indices(params.indices),
            vk::BufferUsageFlags::INDEX_BUFFER,
        )?;

        // Host-visible readback buffer.
        let px = (width as vk::DeviceSize) * (height as vk::DeviceSize) * 4;
        let buffer = unsafe {
            device
                .create_buffer(
                    &vk::BufferCreateInfo::default()
                        .size(px)
                        .usage(vk::BufferUsageFlags::TRANSFER_DST),
                    None,
                )
                .map_err(|e| vk_err(e, "create_buffer"))?
        };
        let buf_req = unsafe { device.get_buffer_memory_requirements(buffer) };
        let buf_mem = self.alloc_bind(
            &buf_req,
            vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT,
            |m| unsafe { device.bind_buffer_memory(buffer, m, 0) }
                .map_err(|e| vk_err(e, "bind_buffer_memory")),
        )?;

        let pool = unsafe {
            device
                .create_command_pool(
                    &vk::CommandPoolCreateInfo::default()
                        .flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER)
                        .queue_family_index(self.queue_family),
                    None,
                )
                .map_err(|e| vk_err(e, "create_command_pool"))?
        };
        let cmd = unsafe {
            device
                .allocate_command_buffers(
                    &vk::CommandBufferAllocateInfo::default()
                        .command_pool(pool)
                        .level(vk::CommandBufferLevel::PRIMARY)
                        .command_buffer_count(1),
                )
                .map_err(|e| vk_err(e, "allocate_command_buffers"))?
                .remove(0)
        };

        // Push-constant payload: mat4 (column-major) + fog + misc, 96 bytes.
        let mut push = [0u8; 96];
        for (i, v) in params.mvp.iter().enumerate() {
            push[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
        }
        let fog = [params.fog_color[0], params.fog_color[1], params.fog_color[2], params.fog_start];
        let misc = [params.fog_transition, 0.0, 0.0, 0.0];
        for (i, v) in fog.iter().chain(misc.iter()).enumerate() {
            push[64 + i * 4..64 + i * 4 + 4].copy_from_slice(&v.to_le_bytes());
        }

        let clear_depth = vk::ClearValue {
            depth_stencil: vk::ClearDepthStencilValue { depth: 1.0, stencil: 0 },
        };
        let clear_color = vk::ClearValue {
            color: vk::ClearColorValue { float32: params.clear },
        };
        let submit = (|| unsafe {
            device
                .begin_command_buffer(
                    cmd,
                    &vk::CommandBufferBeginInfo::default()
                        .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT),
                )
                .map_err(|e| vk_err(e, "begin_command_buffer"))?;
            device.cmd_begin_render_pass(
                cmd,
                &vk::RenderPassBeginInfo::default()
                    .render_pass(render_pass)
                    .framebuffer(framebuffer)
                    .render_area(vk::Rect2D {
                        offset: vk::Offset2D { x: 0, y: 0 },
                        extent: vk::Extent2D { width, height },
                    })
                    .clear_values(&[clear_color, clear_depth]),
                vk::SubpassContents::INLINE,
            );
            device.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::GRAPHICS, pipeline);
            device.cmd_set_viewport(
                cmd,
                0,
                &[vk::Viewport {
                    x: 0.0,
                    y: 0.0,
                    width: width as f32,
                    height: height as f32,
                    min_depth: 0.0,
                    max_depth: 1.0,
                }],
            );
            device.cmd_set_scissor(
                cmd,
                0,
                &[vk::Rect2D {
                    offset: vk::Offset2D { x: 0, y: 0 },
                    extent: vk::Extent2D { width, height },
                }],
            );
            device.cmd_push_constants(
                cmd,
                pipeline_layout,
                vk::ShaderStageFlags::VERTEX | vk::ShaderStageFlags::FRAGMENT,
                0,
                &push,
            );
            device.cmd_bind_vertex_buffers(cmd, 0, &[vbuf.buffer], &[0]);
            device.cmd_bind_index_buffer(cmd, ibuf.buffer, 0, vk::IndexType::UINT32);
            device.cmd_draw_indexed(cmd, index_count, 1, 0, 0, 0);
            device.cmd_end_render_pass(cmd);
            device.cmd_copy_image_to_buffer(
                cmd,
                image,
                vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                buffer,
                &[vk::BufferImageCopy {
                    buffer_offset: 0,
                    buffer_row_length: 0,
                    buffer_image_height: 0,
                    image_subresource: vk::ImageSubresourceLayers {
                        aspect_mask: vk::ImageAspectFlags::COLOR,
                        mip_level: 0,
                        base_array_layer: 0,
                        layer_count: 1,
                    },
                    image_offset: vk::Offset3D { x: 0, y: 0, z: 0 },
                    image_extent: vk::Extent3D { width, height, depth: 1 },
                }],
            );
            device.cmd_pipeline_barrier(
                cmd,
                vk::PipelineStageFlags::TRANSFER,
                vk::PipelineStageFlags::HOST,
                vk::DependencyFlags::empty(),
                &[vk::MemoryBarrier::default()
                    .src_access_mask(vk::AccessFlags::TRANSFER_WRITE)
                    .dst_access_mask(vk::AccessFlags::HOST_READ)],
                &[vk::BufferMemoryBarrier::default()
                    .src_access_mask(vk::AccessFlags::TRANSFER_WRITE)
                    .dst_access_mask(vk::AccessFlags::HOST_READ)
                    .buffer(buffer)
                    .size(vk::WHOLE_SIZE)],
                &[],
            );
            device
                .end_command_buffer(cmd)
                .map_err(|e| vk_err(e, "end_command_buffer"))?;
            device
                .queue_submit(
                    device.get_device_queue(self.queue_family, 0),
                    &[vk::SubmitInfo::default().command_buffers(&[cmd])],
                    vk::Fence::null(),
                )
                .map_err(|e| vk_err(e, "queue_submit"))?;
            device
                .device_wait_idle()
                .map_err(|e| vk_err(e, "device_wait_idle"))?;
            let ptr = device
                .map_memory(buf_mem, 0, px, vk::MemoryMapFlags::empty())
                .map_err(|e| vk_err(e, "map_memory"))?;
            let pixels = std::slice::from_raw_parts(ptr.cast::<u8>(), px as usize).to_vec();
            device.unmap_memory(buf_mem);
            Ok(pixels)
        })();

        // Teardown regardless of outcome (no unwrap: ignore destroy-time).
        unsafe {
            device.free_command_buffers(pool, &[cmd]);
            device.destroy_command_pool(pool, None);
            device.destroy_buffer(buffer, None);
            device.free_memory(buf_mem, None);
            destroy_host_buffer(device, &vbuf);
            destroy_host_buffer(device, &ibuf);
            device.destroy_pipeline(pipeline, None);
            device.destroy_pipeline_layout(pipeline_layout, None);
            device.destroy_shader_module(fs_module, None);
            device.destroy_shader_module(vs_module, None);
            device.destroy_framebuffer(framebuffer, None);
            device.destroy_render_pass(render_pass, None);
            device.destroy_image_view(depth_view, None);
            device.free_memory(depth_mem, None);
            device.destroy_image(depth, None);
            device.destroy_image_view(image_view, None);
            device.free_memory(img_mem, None);
            device.destroy_image(image, None);
        }
        let pixels = submit?;
        Ok(MeshFrame {
            pixels,
            width,
            height,
            device_name: self.device_name.clone(),
            index_count,
        })
    }

    fn alloc_bind<F>(
        &self,
        req: &vk::MemoryRequirements,
        must: vk::MemoryPropertyFlags,
        bind: F,
    ) -> Result<vk::DeviceMemory, RenderError>
    where
        F: FnOnce(vk::DeviceMemory) -> Result<(), RenderError>,
    {
        let mtype = find_memory_type_prefer(
            req.memory_type_bits,
            &self.mem_props,
            must,
            vk::MemoryPropertyFlags::DEVICE_LOCAL,
        )
        .ok_or(RenderError::FormatUnsupported("no suitable memory type"))?;
        let mem = unsafe {
            self.device
                .allocate_memory(
                    &vk::MemoryAllocateInfo::default()
                        .allocation_size(req.size)
                        .memory_type_index(mtype),
                    None,
                )
                .map_err(|e| vk_err(e, "allocate_memory"))?
        };
        bind(mem).inspect_err(|_| unsafe { self.device.free_memory(mem, None) })?;
        Ok(mem)
    }

    fn spirv_module(&self, code: &[u8]) -> Result<vk::ShaderModule, RenderError> {
        if !code.len().is_multiple_of(4) || code.is_empty() {
            return Err(RenderError::ShaderCompile("embedded SPIR-V not 4-aligned".into()));
        }
        let words: Vec<u32> = code
            .chunks_exact(4)
            .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect();
        unsafe {
            self.device
                .create_shader_module(&vk::ShaderModuleCreateInfo::default().code(&words), None)
                .map_err(|e| vk_err(e, "create_shader_module"))
        }
    }

    /// Allocate a HOST_VISIBLE buffer, map, copy `data`, unmap.
    fn upload_host_buffer(
        &self,
        data: &[u8],
        usage: vk::BufferUsageFlags,
    ) -> Result<HostBuffer, RenderError> {
        let device = &self.device;
        let buffer = unsafe {
            device
                .create_buffer(
                    &vk::BufferCreateInfo::default()
                        .size(data.len() as vk::DeviceSize)
                        .usage(usage),
                    None,
                )
                .map_err(|e| vk_err(e, "create_geometry_buffer"))?
        };
        let req = unsafe { device.get_buffer_memory_requirements(buffer) };
        let mem = self.alloc_bind(
            &req,
            vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT,
            |m| unsafe { device.bind_buffer_memory(buffer, m, 0) }
                .map_err(|e| vk_err(e, "bind_geometry_memory")),
        )?;
        unsafe {
            let ptr = device
                .map_memory(mem, 0, data.len() as vk::DeviceSize, vk::MemoryMapFlags::empty())
                .map_err(|e| vk_err(e, "map_geometry_memory"))?;
            std::ptr::copy_nonoverlapping(data.as_ptr(), ptr.cast::<u8>(), data.len());
            device.unmap_memory(mem);
        }
        Ok(HostBuffer { buffer, memory: mem })
    }
}

/// A host-visible buffer bound to its memory (drop frees both).
struct HostBuffer {
    buffer: vk::Buffer,
    memory: vk::DeviceMemory,
}

fn destroy_host_buffer(device: &ash::Device, buf: &HostBuffer) {
    unsafe {
        device.destroy_buffer(buf.buffer, None);
        device.free_memory(buf.memory, None);
    }
}

/// Indices arrive as `&[u32]`; upload as little-endian bytes.
fn bytemuck_indices(indices: &[u32]) -> Vec<u8> {
    indices.iter().flat_map(|i| i.to_le_bytes()).collect()
}
