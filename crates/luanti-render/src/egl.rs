/*
 * luanti-render — render backend foundation.
 * Copyright (C) 2026 the Luanti Rust port contributors
 * SPDX-License-Identifier: LGPL-2.1-or-later
 */

//! Headless EGL context (Mesa surfaceless platform), behind `opengl`.
//!
//! Desktop GL 3.3 core via `EGL_PLATFORM_SURFACELESS_MESA` + llvmpipe:
//! no window, no X11, no pbuffer — `eglMakeCurrent` with
//! `EGL_NO_SURFACE` (EGL_KHR_surfaceless_context, which Mesa implements).
//! `build.rs` links `libEGL.so.1`; `eglGetProcAddress` is handed to glow
//! as the GL loader, exactly like the windowing slice will do with the
//! windowing library's proc-address function.

#![allow(dead_code)]

use std::ffi::CString;
use std::os::raw::{c_char, c_void};

use crate::backend::RenderError;

type EGLDisplay = *mut c_void;
type EGLConfig = *mut c_void;
type EGLContext = *mut c_void;
type EGLSurface = *mut c_void;

// EGL enums (khronos eglplatform/egl.h, Mesa surfaceless platform id).
const EGL_TRUE: u32 = 1;
const EGL_FALSE: u32 = 0;
const EGL_SUCCESS: u32 = 0x3000;
const EGL_OPENGL_API: u32 = 0x30A2;
const EGL_OPENGL_BIT: u32 = 0x0008;
const EGL_RENDERABLE_TYPE: i32 = 0x3040;
const EGL_NONE: i32 = 0x3038;
/// EGL_NO_CONFIG_KHR (EGL_KHR_no_config_context): pass a null config.
const EGL_NO_CONFIG_KHR: EGLConfig = std::ptr::null_mut();
const EGL_CONTEXT_MAJOR_VERSION: i32 = 0x3098;
const EGL_CONTEXT_MINOR_VERSION: i32 = 0x30FB;
/// EGL_PLATFORM_SURFACELESS_MESA (Mesa-only platform id, documented in
/// Mesa's docs; this is the same id llvmpipe CI setups use).
const EGL_PLATFORM_SURFACELESS_MESA: u32 = 0x31DD;

#[link(name = "EGL")]
extern "C" {
    fn eglGetProcAddress(name: *const c_char) -> *const c_void;
    fn eglGetDisplay(native_display: *mut c_void) -> EGLDisplay;
    fn eglInitialize(display: EGLDisplay, major: *mut i32, minor: *mut i32) -> u32;
    fn eglChooseConfig(
        display: EGLDisplay,
        attrib_list: *const i32,
        configs: *mut EGLConfig,
        config_size: i32,
        num_config: *mut i32,
    ) -> u32;
    fn eglBindAPI(api: u32) -> u32;
    fn eglCreateContext(
        display: EGLDisplay,
        config: EGLConfig,
        share_context: EGLContext,
        attrib_list: *const i32,
    ) -> EGLContext;
    fn eglMakeCurrent(
        display: EGLDisplay,
        draw: EGLSurface,
        read: EGLSurface,
        context: EGLContext,
    ) -> u32;
    fn eglTerminate(display: EGLDisplay) -> u32;
    fn eglGetError() -> i32;
}

/// EGLBoolean return (EGL_TRUE/EGL_FALSE) — not a VkResult-style code.
fn ok_bool(res: u32, what: &'static str) -> Result<(), RenderError> {
    if res == EGL_TRUE {
        Ok(())
    } else {
        Err(RenderError::BackendUnavailable(format!(
            "EGL {what} failed (eglGetError=0x{:04X})",
            unsafe { eglGetError() }
        )))
    }
}

#[allow(dead_code)]
fn ok(res: u32, what: &'static str) -> Result<(), RenderError> {
    if res == EGL_SUCCESS {
        Ok(())
    } else {
        Err(RenderError::BackendUnavailable(format!(
            "EGL {what} failed (eglGetError=0x{res:04X})"
        )))
    }
}

/// A current surfaceless GL context; Drop releases current + terminates
/// the display so repeated tests don't leak displays.
pub struct EglHeadless {
    display: EGLDisplay,
    #[allow(dead_code)]
    context: EGLContext,
    /// (major, minor) from eglInitialize.
    pub egl_version: (i32, i32),
}

impl EglHeadless {
    /// Raw handles for moving EGL ownership into the backend.
    pub fn display_handle(&self) -> usize {
        self.display as usize
    }

    pub fn context_handle(&self) -> usize {
        self.context as usize
    }

    /// Release current + terminate (called by `OpenGLBackend::drop`).
    ///
    /// # Safety
    /// `display`/`context` must come from `display_handle`/`context_handle`
    /// of a live `EglHeadless` whose guard was forgotten.
    pub unsafe fn shutdown(display: usize, context: usize) {
        let _ = context;
        eglMakeCurrent(
            display as EGLDisplay,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        );
        eglTerminate(display as EGLDisplay);
    }
}

impl Drop for EglHeadless {
    fn drop(&mut self) {
        unsafe {
            eglMakeCurrent(self.display, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut());
            eglTerminate(self.display);
        }
    }
}

impl EglHeadless {
    /// Create a surfaceless desktop-GL `major.minor` context on llvmpipe.
    pub fn create(major: i32, minor: i32) -> Result<Self, RenderError> {
        unsafe {
            // Mesa surfaceless platform; fall back to the default display.
            // eglGetPlatformDisplayEXT is an extension — resolve it through
            // eglGetProcAddress (libEGL.so.1 does not export it directly).
            type GetPlatformDisplay =
                unsafe extern "C" fn(u32, *mut c_void, *const i32) -> EGLDisplay;
            let ext_name = b"eglGetPlatformDisplayEXT\0";
            let gpd = eglGetProcAddress(ext_name.as_ptr().cast::<c_char>());
            let mut display = if gpd.is_null() {
                std::ptr::null_mut()
            } else {
                let gpd: GetPlatformDisplay = std::mem::transmute(gpd);
                gpd(EGL_PLATFORM_SURFACELESS_MESA, std::ptr::null_mut(), std::ptr::null())
            };
            if display.is_null() {
                display = eglGetDisplay(std::ptr::null_mut());
            }
            if display.is_null() {
                return Err(RenderError::BackendUnavailable(
                    "EGL: no display (surfaceless platform unavailable)".into(),
                ));
            }
            // glvnd's EGL routes the default display by EGL_PLATFORM; the
            // Mesa surfaceless platform only dispatches with this env set
            // (glvnd itself does not know the 0x31DD platform id).
            if std::env::var_os("EGL_PLATFORM").is_none() {
                std::env::set_var("EGL_PLATFORM", "surfaceless");
            }
            let (mut emaj, mut emin) = (0, 0);
            ok_bool(eglInitialize(display, &mut emaj, &mut emin), "eglInitialize")?;
            // Mesa's surfaceless platform exposes no configs at all
            // (0 configs even with empty attribs) but advertises
            // EGL_KHR_no_config_context + EGL_MESA_configless_context:
            // create the context with EGL_NO_CONFIG_KHR (null config).
            // FBO rendering + readback do not depend on the config.
            ok_bool(eglBindAPI(EGL_OPENGL_API), "eglBindAPI")?;
            let ctx_attribs = [
                EGL_CONTEXT_MAJOR_VERSION, major,
                EGL_CONTEXT_MINOR_VERSION, minor,
                EGL_NONE,
            ];
            let context = eglCreateContext(
                display,
                EGL_NO_CONFIG_KHR, // EGL_KHR_no_config_context / configless
                std::ptr::null_mut(),
                ctx_attribs.as_ptr(),
            );
            if context.is_null() {
                return Err(RenderError::BackendUnavailable(format!(
                    "EGL: context creation failed (eglGetError=0x{:04X})",
                    eglGetError()
                )));
            }
            // EGL_KHR_surfaceless_context: no draw/read surface at all.
            ok_bool(
                eglMakeCurrent(display, std::ptr::null_mut(), std::ptr::null_mut(), context),
                "eglMakeCurrent(surfaceless)",
            )?;
            Ok(EglHeadless {
                display,
                context,
                egl_version: (emaj, emin),
            })
        }
    }

    /// The GL loader for glow: eglGetProcAddress resolves every core and
    /// extension entry point for the current context on Mesa.
    pub fn glow_loader(&self) -> crate::opengl::GLLoaderFn {
        Box::new(|name: &str| {
            let c = CString::new(name).unwrap_or_else(|_| CString::new("").unwrap_or_else(|_| unreachable!("empty")));
            unsafe { eglGetProcAddress(c.as_ptr()) }
        })
    }
}
