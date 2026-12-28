/*
 * luanti-render — build script.
 * Copyright (C) 2026 the Luanti Rust port contributors
 * SPDX-License-Identifier: LGPL-2.1-only
 */

//! Links `libEGL` for the headless EGL path (`opengl` feature): only the
//! versioned `.so.1` is shipped by runtime packages, so when no dev
//! symlink exists we point the linker at the versioned library directly
//! via a symlink in OUT_DIR.

use std::path::{Path, PathBuf};

fn main() {
    if std::env::var("CARGO_FEATURE_OPENGL").is_err() {
        return; // EGL is only referenced by the opengl backend.
    }
    println!("cargo:rerun-if-changed=build.rs");
    let dirs = [
        "/usr/lib/x86_64-linux-gnu",
        "/usr/lib64",
        "/usr/lib",
    ];
    for dir in dirs {
        for name in ["libEGL.so", "libEGL.so.1"] {
            let candidate = Path::new(dir).join(name);
            if candidate.exists() {
                if name == "libEGL.so" {
                    println!("cargo:rustc-link-search=native={dir}");
                    println!("cargo:rustc-link-lib=dylib=EGL");
                } else {
                    let out_dir = PathBuf::from(
                        std::env::var("OUT_DIR").unwrap_or_else(|_| "target".to_string()),
                    );
                    let link = out_dir.join("libEGL.so");
                    let _ = std::fs::remove_file(&link);
                    if std::os::unix::fs::symlink(&candidate, &link).is_err() {
                        // Fall back to letting the linker find libEGL.so.1
                        // itself (worked for every probed system layout).
                    }
                    println!("cargo:rustc-link-search=native={}", out_dir.display());
                    println!("cargo:rustc-link-lib=dylib=EGL");
                }
                println!("cargo:rustc-link-arg=-Wl,-rpath,/usr/lib/x86_64-linux-gnu");
                return;
            }
        }
    }
    // Nothing found: let the normal linker search handle it (may fail at
    // link time with a clear missing-library message rather than silently
    // compiling an unrunnable EGL path).
    println!("cargo:rustc-link-lib=dylib=EGL");
}
