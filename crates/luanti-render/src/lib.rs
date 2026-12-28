/*
 * luanti-render — render backend foundation.
 * Copyright (C) 2026 the Luanti Rust port contributors
 * SPDX-License-Identifier: LGPL-2.1-or-later
 *
 * This library is free software; you can redistribute it and/or modify it
 * under the terms of the GNU Lesser General Public License as published by
 * the Free Software Foundation; either version 2.1 of the License, or (at
 * your option) any later version.  See the crate README for the full text
 * and the design notes (Vulkan default + OpenGL fallback, one submission
 * API, injected surface provider — no windowing in this slice).
 */

//! Render backend foundation for the Luanti Rust port.
//!
//! One submission API ([`backend::RenderBackend`]) implemented by the
//! `vulkan` (ash 0.38) and `opengl` (glow, GL 3.3 core) backends. Backends
//! are selected in `factory` from `render_backend = vulkan | opengl` in
//! `minetest.conf` (default `vulkan`), with a runtime fallback to OpenGL
//! when Vulkan device creation returns
//! [`backend::RenderError::BackendUnavailable`].
//!
//! GLSL shader sources are vendored as strings in [`spirv`] and validated
//! structurally by tests; compilation to SPIR-V happens on machines that
//! have a runtime compiler (see the README).

pub mod backend;
pub mod factory;
#[cfg(feature = "vulkan")]
pub mod headless_vulkan;
#[cfg(feature = "opengl")]
pub mod egl;
#[cfg(feature = "opengl")]
pub mod opengl;
pub mod shaders;
pub mod spirv;
#[cfg(feature = "vulkan")]
pub mod vulkan;

/// Recording mock backend used by the trait contract tests. Public (but
/// doc-hidden) so the integration tests in `tests/contract.rs` can drive
/// the trait contract harness against it.
#[doc(hidden)]
pub mod testutil {
    include!("backend_mock.rs");
}
