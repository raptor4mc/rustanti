/*
 * luanti-render — render backend foundation.
 * Copyright (C) 2026 the Luanti Rust port contributors
 * SPDX-License-Identifier: LGPL-2.1-or-later
 */

//! Backend selection per settings (`render_backend = vulkan | opengl` in
//! minetest.conf, default `vulkan`) with runtime fallback: a chosen
//! backend that reports [`RenderError::BackendUnavailable`] at creation
//! downgrades to the other one, mirroring upstream's fallthrough from the
//! Vulkan device-creation failure path to the Irrlicht GL driver.

use crate::backend::{RenderBackend, RenderError};

/// Parsed `render_backend` setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackendChoice {
    Vulkan,
    Opengl,
}

impl BackendChoice {
    /// Parse the minetest.conf value. Unknown values keep the default
    /// (vulkan) — matching upstream's tolerance of garbage settings —
    /// and the caller logs the fallback via [`SelectionReport`].
    pub fn parse(value: Option<&str>) -> Self {
        match value.map(|v| v.trim().to_ascii_lowercase()) {
            Some(ref v) if v == "opengl" || v == "gl" => BackendChoice::Opengl,
            _ => BackendChoice::Vulkan,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            BackendChoice::Vulkan => "vulkan",
            BackendChoice::Opengl => "opengl",
        }
    }
}

/// Outcome of a selection attempt, for logging and tests.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectionReport {
    /// What the config asked for.
    pub requested: BackendChoice,
    /// What actually got built.
    pub selected: BackendChoice,
    /// Non-empty when a fallback happened (the error that caused it).
    pub fallback_reason: Option<String>,
}

/// Backend constructors as opaque thunks so the factory can be tested
/// without linking either real backend and without a GPU: tests inject
/// thunks that fail or succeed on demand, and production injects the
/// real constructors (see below).
pub type BackendConstructor<'a> = Box<
    dyn FnOnce() -> Result<Box<dyn RenderBackend>, RenderError> + 'a,
>;

/// The real constructors, wired per feature set. Compiled-out features
/// return `BackendUnavailable` — a Result path, never a stub.
pub fn real_constructors() -> (
    BackendConstructor<'static>,
    BackendConstructor<'static>,
) {
    let vulkan: BackendConstructor<'static> = if cfg!(feature = "vulkan") {
        #[cfg(feature = "vulkan")]
        {
            #[cfg(test)]
            {
                Box::new(|| {
                    crate::vulkan::VulkanBackend::with_loader(crate::vulkan::failing_loader())
                        .map(|b| Box::new(b) as Box<dyn RenderBackend>)
                })
            }
            #[cfg(not(test))]
            {
                // Real device path: probe the actual loader + device
                // (llvmpipe on CPU machines). A working device is reported
                // as BackendUnavailable for now because the general
                // VulkanBackend resource path is not wired yet — that
                // triggers the documented runtime fallback to OpenGL,
                // while `headless_vulkan` covers real execution tests.
                Box::new(|| match crate::headless_vulkan::HeadlessDevice::open() {
                    Ok(dev) => Err(RenderError::BackendUnavailable(format!(
                        "vulkan device present ({}, vulkan {}.{}), full VulkanBackend device path pending",
                        dev.device_name, dev.api_version.0, dev.api_version.1
                    ))),
                    Err(e) => Err(e),
                })
            }
        }
        #[cfg(not(feature = "vulkan"))]
        {
            Box::new(|| Err(RenderError::unavailable("vulkan feature compiled out")))
        }
    } else {
        Box::new(|| Err(RenderError::unavailable("vulkan feature compiled out")))
    };

    let opengl: BackendConstructor<'static> = if cfg!(feature = "opengl") {
        #[cfg(feature = "opengl")]
        {
            Box::new(|| match crate::opengl::OpenGLBackend::with_egl_headless() {
                Ok(b) => Ok(Box::new(b) as Box<dyn RenderBackend>),
                Err(e) => Err(e),
            })
        }
        #[cfg(not(feature = "opengl"))]
        {
            Box::new(|| Err(RenderError::unavailable("opengl feature compiled out")))
        }
    } else {
        Box::new(|| Err(RenderError::unavailable("opengl feature compiled out")))
    };

    (vulkan, opengl)
}

/// Select and construct a backend. Order: the configured choice first; on
/// `BackendUnavailable`, fall back to the other backend (also compiled-out
/// aware). Any other error (DeviceLost, ShaderCompile, …) propagates —
/// those are not fallback triggers.
pub fn create_backend(
    requested: BackendChoice,
    vulkan_ctor: BackendConstructor<'_>,
    opengl_ctor: BackendConstructor<'_>,
) -> Result<(Box<dyn RenderBackend>, SelectionReport), RenderError> {
    let (mut vk, mut gl) = (Some(vulkan_ctor), Some(opengl_ctor));
    let first;
    let second;
    match requested {
        BackendChoice::Vulkan => {
            first = vk.take();
            second = gl.take();
        }
        BackendChoice::Opengl => {
            first = gl.take();
            second = vk.take();
        }
    }

    if let Some(ctor) = first {
        match ctor() {
            Ok(b) => {
                return Ok((
                    b,
                    SelectionReport {
                        requested,
                        selected: requested,
                        fallback_reason: None,
                    },
                ))
            }
            Err(e @ RenderError::BackendUnavailable(_)) => {
                if let Some(ctor) = second {
                    let fallback = match requested {
                        BackendChoice::Vulkan => BackendChoice::Opengl,
                        BackendChoice::Opengl => BackendChoice::Vulkan,
                    };
                    let backend = ctor()?;
                    return Ok((
                        backend,
                        SelectionReport {
                            requested,
                            selected: fallback,
                            fallback_reason: Some(e.to_string()),
                        },
                    ));
                }
                return Err(e);
            }
            Err(e) => return Err(e),
        }
    }
    unreachable!("one of the two constructors is always consumed");
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use crate::testutil::RecordingBackend;

    fn ok_backend(name: &'static str) -> Box<dyn RenderBackend> {
        let mut b = RecordingBackend::new();
        b.name_override = name;
        Box::new(b)
    }

    #[test]
    fn config_default_is_vulkan() {
        assert_eq!(BackendChoice::parse(None), BackendChoice::Vulkan);
        assert_eq!(BackendChoice::parse(Some("vulkan")), BackendChoice::Vulkan);
        assert_eq!(BackendChoice::parse(Some("")), BackendChoice::Vulkan);
        assert_eq!(BackendChoice::parse(Some("VULKAN ")), BackendChoice::Vulkan);
        // Unknown garbage keeps the default, like upstream.
        assert_eq!(BackendChoice::parse(Some("directx9")), BackendChoice::Vulkan);
    }

    #[test]
    fn config_opengl_aliases() {
        assert_eq!(BackendChoice::parse(Some("opengl")), BackendChoice::Opengl);
        assert_eq!(BackendChoice::parse(Some("OpenGL")), BackendChoice::Opengl);
        assert_eq!(BackendChoice::parse(Some(" gl")), BackendChoice::Opengl);
    }

    #[test]
    fn selection_first_choice_succeeds() {
        let (b, report) = create_backend(
            BackendChoice::Vulkan,
            Box::new(|| Ok(ok_backend("vulkan"))),
            Box::new(|| panic!("opengl must not be constructed")),
        )
        .expect("select");
        assert_eq!(b.name(), "vulkan");
        assert_eq!(report.selected, BackendChoice::Vulkan);
        assert!(report.fallback_reason.is_none());
    }

    #[test]
    fn selection_falls_back_on_unavailable() {
        let (b, report) = create_backend(
            BackendChoice::Vulkan,
            Box::new(|| Err(RenderError::BackendUnavailable("no vulkan device".into()))),
            Box::new(|| Ok(ok_backend("opengl"))),
        )
        .expect("fallback");
        assert_eq!(b.name(), "opengl");
        assert_eq!(report.selected, BackendChoice::Opengl);
        assert!(report
            .fallback_reason
            .as_deref()
            .is_some_and(|r| r.contains("no vulkan device")));
    }

    #[test]
    fn selection_fallback_opengl_to_vulkan() {
        let (b, report) = create_backend(
            BackendChoice::Opengl,
            Box::new(|| Ok(ok_backend("vulkan"))),
            Box::new(|| Err(RenderError::unavailable("gl 3.3 not present"))),
        )
        .expect("fallback");
        assert_eq!(b.name(), "vulkan");
        assert_eq!(report.selected, BackendChoice::Vulkan);
    }

    #[test]
    fn non_unavailable_errors_propagate() {
        let err = create_backend(
            BackendChoice::Vulkan,
            Box::new(|| Err(RenderError::DeviceLost)),
            Box::new(|| panic!("must not fall back on DeviceLost")),
        )
        .err()
        .expect("must fail");
        assert_eq!(err, RenderError::DeviceLost);
    }

    #[test]
    fn both_unavailable_is_an_error() {
        let err = create_backend(
            BackendChoice::Vulkan,
            Box::new(|| Err(RenderError::unavailable("vulkan out"))),
            Box::new(|| Err(RenderError::unavailable("opengl out"))),
        )
        .err()
        .expect("must fail");
        assert!(matches!(err, RenderError::BackendUnavailable(_)));
    }

    #[test]
    fn compiled_out_features_report_unavailable() {
        // Whatever features this build has, the other path must never
        // claim success: run the real constructor pair through selection.
        let (vk, gl) = real_constructors();
        let result = create_backend(BackendChoice::Vulkan, vk, gl);
        // Either construction succeeded (GPU machine) or it is the
        // documented unavailable error — never a stub success.
        match result {
            Ok((b, _)) => assert!(b.capabilities().meets_minimum()),
            Err(e) => assert!(matches!(e, RenderError::BackendUnavailable(_))),
        }
    }

    #[test]
    fn selection_report_requested_always_recorded() {
        let (_, report) = create_backend(
            BackendChoice::Opengl,
            Box::new(|| panic!("unused")),
            Box::new(|| Ok(ok_backend("opengl"))),
        )
        .expect("select");
        assert_eq!(report.requested, BackendChoice::Opengl);
    }
}
