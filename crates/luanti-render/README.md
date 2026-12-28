# luanti-render

Render backend foundation for the Luanti Rust port.

## Device execution (CPU drivers, tested)

Both backends are **execution-tested on real CPU drivers** (Mesa llvmpipe),
not just compile-checked — `tests/device_exec.rs` clears to a known color,
draws one vertex-colored triangle through the real driver path, reads the
pixels back, asserts corner/background + triangle-coverage colors, and
writes PNG screenshots to `screenshots/` (`vulkan_triangle.png`,
`opengl_triangle.png`) with a tiny hand-rolled PNG writer (no deps).

* **Vulkan** (`headless_vulkan::HeadlessDevice`): the system loader
  (`Entry::load` → `libvulkan.so.1`, ICD set includes Mesa's lvp), real
  device on llvmpipe, fully offscreen: color-attachment image → render pass
  → `vkCmdCopyImageToBuffer` → host-visible readback. Shaders are the
  shared GLSL in `assets/triangle.{vert,frag}` compiled once with
  `glslangValidator -V` (Vulkan env: `gl_VertexIndex`) and embedded via
  `include_bytes!`.
* **OpenGL** (`opengl::OpenGLBackend::with_egl_headless` + `egl` module):
  EGL **surfaceless** platform (Mesa) via `eglGetPlatformDisplayEXT`
  resolved through `eglGetProcAddress`, context created with
  `EGL_NO_CONFIG_KHR` (Mesa surfaceless exposes **no configs** but supports
  `EGL_KHR_no_config_context`/configless contexts), `eglMakeCurrent` with
  `EGL_NO_SURFACE` — then the normal trait path (FBO, `glShaderSource`
  with the equivalent `gl_VertexID` GLSL, `glReadPixels`).
* Driver quirks hit on llvmpipe: tiny DEVICE_LOCAL heap (memory-type search
  prefers DEVICE_LOCAL but falls back), Vulkan NDC y-down vs GL (the two
  screenshots are vertical mirrors — pixel assertions are
  orientation-agnostic), GL core profile requires a bound VAO (backend
  owns one), `glReadPixels` returns bottom-to-top rows (backend flips to
  top-to-bottom for parity with the Vulkan copy path), and glvnd's EGL
  dispatches the surfaceless platform only via the `EGL_PLATFORM=surfaceless`
  environment (set by the backend when unset).
* The factory (`factory::real_constructors`) probes the real device: the
  Vulkan thunk opens the real loader/device and, because the general
  `VulkanBackend` resource path is still pending, reports
  `BackendUnavailable` (with the probed device name) which triggers the
  documented runtime fallback; the OpenGL thunk constructs a working
  headless EGL backend.

**User-locked decision:** Vulkan is the default renderer with an OpenGL 3.3
core fallback. Both backends implement **one submission API**
(`backend::RenderBackend`), and selection/fallback happens at runtime:

* `minetest.conf`: `render_backend = vulkan | opengl` (default `vulkan`)
* If the chosen backend reports `RenderError::BackendUnavailable` at device
  creation (no driver, wrong feature set, headless machine), the factory
  falls back to the other backend and records why
  (`factory::SelectionReport`). Any other error (`DeviceLost`,
  `ShaderCompile`, …) propagates — those are not fallback triggers.

## Modules

| Module        | Contents |
|---------------|----------|
| `backend`     | `RenderBackend` trait (create_texture / upload_buffer / build_pipeline / begin+end pass / bind pipeline / draw_indexed with push constants / present), error taxonomy, capability query, neutral texture-format enum |
| `spirv`       | GLSL shader sources + structural parser (stages, in/out interface, uniform blocks with explicit set/binding/std140) |
| `vulkan`      | ash 0.38 implementation (`vulkan` feature) with an **injectable loader** |
| `opengl`      | glow GL 3.3 core implementation (`opengl` feature) with an **injected context loader** |
| `factory`     | config parsing (`render_backend`), selection + runtime fallback |

## Shader compile story (GLSL → SPIR-V)

Upstream Minetest ships Irrlicht's GLSL for the GL path and HLSL→SPIR-V for
the Vulkan path. We lock a different contract:

* **One set of GLSL sources** (`spirv::TRIANGLE_VERT`, `TRIANGLE_FRAG`,
  `SOLID_VERT`) shared by both backends.
* **Vulkan** compiles them to SPIR-V at pipeline-build time via a runtime
  compiler (`shaderc-rs`/glslang on the user's machine). SPIR-V is a
  Vulkan-only intermediate, never a shipped artifact.
* **OpenGL 3.3 core** sends the same GLSL straight to `glShaderSource` — no
  SPIR-V (GL_ARB_gl_spirv is not guaranteed at 3.3).
* **No offline tooling is needed to build this crate.** What we validate
  headlessly is that every vendored shader is *structurally SPIR-V-ready*:
  declared `#pragma stage`, `#version 450`, every interface variable with an
  explicit `layout(location=…)`, every uniform block with explicit
  `set`/`binding` and `std140`/`std430` layout, matched vertex-out /
  fragment-in interface, and balanced braces. `spirv::parse_shader` is a
  real (small) parser and the test suite exercises it on every vendored
  source plus negative cases.
* When the shaderc slice lands, GLSL strings flow through
  `PipelineDesc::vertex_shader`/`fragment_shader` unchanged and compile
  failures map to `RenderError::ShaderCompile`.

## Headless development (no GPU on CI)

* The Vulkan loader is injected (`vulkan::VulkanBackend::with_loader`);
  tests pass a loader whose `vkGetInstanceProcAddr` hands back a stub
  returning `VK_ERROR_INITIALIZATION_FAILED`, so **instance creation runs
  the real ash path and honestly fails** to `BackendUnavailable` — the same
  `Result` path the factory fallback uses, not a stub.
* The GL backend takes an injected context loader; without a real context
  it reports `BackendUnavailable`.
* Everything below instance/context creation that is pure is tested
  directly: Vulkan PSO state structs, descriptor layout bindings, the
  format mapping table **including the sRGB quirks** (swapchain prefers
  `B8G8R8A8_SRGB`; GL's only FBO-attachable sRGB internal format is
  `SRGB8_ALPHA8`; GL has no BGRA internal format so BGRA uploads swizzle to
  `RGBA8`), queue-family and surface-format selection, uniform-block size
  budget, GL version parsing.
* The trait contract (call-order rules, nested-pass rejection, draw without
  bound pipeline, push-constant budget, buffer size mismatch, invalid
  handles) is enforced by `tests/contract.rs` against a recording mock
  (`testutil::RecordingBackend`); the same harness can be pointed at a real
  backend on a GPU machine.

## Windowing

No windowing library is linked here by design. The windowing slice (later)
injects a `backend::SurfaceProvider` (`Vulkan { raw_surface, extents,
required_extensions }` or `OpenGL { loader }`) and owns swap-buffers /
context creation.

## Licensing

LGPL-2.1-or-later, matching the workspace.
