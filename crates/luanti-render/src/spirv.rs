/*
 * luanti-render — render backend foundation.
 * Copyright (C) 2026 the Luanti Rust port contributors
 * SPDX-License-Identifier: LGPL-2.1-or-later
 */

//! GLSL → SPIR-V asset pipeline, decided *without* runtime tooling.
//!
//! ## The compile story
//!
//! Upstream Minetest ships Irrlicht's GLSL sources for the OpenGL path and
//! HLSL→SPIR-V for the Vulkan path (via `shaderc`/DXC at runtime). We lock
//! a different contract: **one set of GLSL sources shared by both
//! backends**. On the user's machine, a runtime compiler translates them:
//!
//! * Vulkan: `shaderc-rs` (bundled glslang) compiles `.vert`/`.frag` GLSL
//!   to SPIR-V at pipeline-build time. `PipelineDesc` carries the GLSL
//!   strings; `vulkan` compiles on demand and maps failures to
//!   [`crate::backend::RenderError::ShaderCompile`].
//! * OpenGL 3.3 core: the GLSL strings go straight to `glShaderSource` —
//!   no SPIR-V (GL_ARB_gl_spirv exists but is not guaranteed at 3.3).
//!
//! So SPIR-V is a *Vulkan-only intermediate derived from shared GLSL*,
//! never a shipped artifact, and no offline tooling is needed to build
//! this crate. What we validate here, headlessly, is that every vendored
//! shader is *structurally SPIR-V-ready*: declared stage, matched
//! inputs/outputs between stages, uniform blocks with explicit
//! `std140`/`std430` layout and `set`/`binding` decorations (required by
//! Vulkan, tolerated by GL via `layout(binding=N)` when
//! `GL_ARB_shading_language_420pack` is available in core 3.3+ layouts).
//!
//! Shader sources are stored as string constants here (later slices may
//! move them to asset files loaded at runtime; the parser API is the same
//! either way).

/// Shader stage as declared by the source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Vertex,
    Fragment,
}

impl Stage {
    fn from_pragma(line: &str) -> Option<Stage> {
        if line.contains("#pragma stage vertex") {
            Some(Stage::Vertex)
        } else if line.contains("#pragma stage fragment") {
            Some(Stage::Fragment)
        } else {
            None
        }
    }

    /// Vulkan SPIR-V execution model this stage compiles to.
    pub fn spirv_execution_model(self) -> &'static str {
        match self {
            Stage::Vertex => "Vertex",
            Stage::Fragment => "Fragment",
        }
    }
}

/// One interface variable (`in`/`out`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShaderIo {
    pub direction: Direction,
    pub location: u32,
    pub ty: String,
    pub name: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    In,
    Out,
}

/// A uniform block (`layout(set, binding, std140)` uniform BlockName { ... };)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UniformBlock {
    pub set: u32,
    pub binding: u32,
    pub layout: String,
    pub name: String,
    /// Number of structurally validated member lines inside the block.
    pub members: usize,
}

/// Structural parse result for a shader source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShaderReflection {
    pub stage: Stage,
    pub version: u32,
    pub inputs: Vec<ShaderIo>,
    pub outputs: Vec<ShaderIo>,
    pub uniform_blocks: Vec<UniformBlock>,
    /// GLSL `#extension` names the shader requires.
    pub extensions: Vec<String>,
}

/// Structural validation errors — these are what the test suite catches
/// before any SPIR-V compiler ever sees the source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParseError {
    /// No `#pragma stage` declaration found.
    MissingStage,
    /// Shader lacks a `#version` directive.
    MissingVersion,
    /// A declared `in`/`out` lacks an explicit `layout(location=…)`.
    MissingLocation(String),
    /// A uniform block lacks `set` or `binding` in its layout qualifier.
    MissingDescriptorDecoration { name: String, missing: &'static str },
    /// A uniform block lacks an explicit std140/std430 layout.
    MissingBlockLayout { name: String },
    /// Unbalanced braces in the source.
    UnbalancedBraces,
}

/// Parse and structurally validate a GLSL source for SPIR-V readiness.
///
/// This is a real (small) parser over the subset of GLSL the render
/// pipeline uses — not a stub: it handles comments, `#pragma stage`,
/// `#version`, `#extension`, `layout(...)` qualifiers on `in`/`out` and on
/// uniform blocks, and brace balancing.
pub fn parse_shader(src: &str) -> Result<ShaderReflection, ParseError> {
    // Strip // line comments and /* */ block comments so tokens like
    // "in" inside comments don't confuse the scanner.
    let mut clean = String::with_capacity(src.len());
    let bytes = src.as_bytes();
    let mut i = 0;
    let mut depth: i64 = 0;
    while i < bytes.len() {
        let rest = &src[i..];
        if let Some(r) = rest.strip_prefix("//") {
            let end = r.find('\n').map(|e| i + 2 + e).unwrap_or(bytes.len());
            i = end;
            continue;
        }
        if rest.starts_with("/*") {
            let end = rest.find("*/").ok_or(ParseError::UnbalancedBraces)?;
            i += end + 2;
            continue;
        }
        let c = bytes[i] as char;
        if c == '{' {
            depth += 1;
        } else if c == '}' {
            depth -= 1;
            if depth < 0 {
                return Err(ParseError::UnbalancedBraces);
            }
        }
        clean.push(c);
        i += 1;
    }
    if depth != 0 {
        return Err(ParseError::UnbalancedBraces);
    }

    let mut stage = None;
    let mut version = 0u32;
    let mut inputs = Vec::new();
    let mut outputs = Vec::new();
    let mut uniform_blocks = Vec::new();
    let mut extensions = Vec::new();
    let mut block_acc: Option<String> = None;

    for raw_line in clean.lines() {
        let line = raw_line.trim();
        if stage.is_none() {
            if let Some(s) = Stage::from_pragma(line) {
                stage = Some(s);
            }
        }
        if let Some(v) = line.strip_prefix("#version ") {
            version = v
                .split_whitespace()
                .next()
                .and_then(|w| w.parse().ok())
                .unwrap_or(0);
        }
        if let Some(e) = line.strip_prefix("#extension ") {
            if let Some(name) = e.split(':').next() {
                extensions.push(name.trim().to_string());
            }
        }

        // in/out with layout(location=N)
        let (dir, is_io) = if has_decl(line, "in ") {
            (Direction::In, true)
        } else if has_decl(line, "out ") {
            (Direction::Out, true)
        } else {
            (Direction::In, false)
        };
        if is_io {
            let location = extract_layout_u32(line, "location")
                .ok_or_else(|| ParseError::MissingLocation(line.to_string()))?;
            let toks = line.split_whitespace().collect::<Vec<_>>();
            let ty = toks
                .iter()
                .position(|t| *t == "in" || *t == "out")
                .and_then(|p| toks.get(p + 1).copied())
                .unwrap_or("?")
                .trim_end_matches(';')
                .to_string();
            let name = toks
                .last()
                .copied()
                .unwrap_or("?")
                .trim_end_matches(';')
                .to_string();
            let io = ShaderIo {
                direction: dir,
                location,
                ty,
                name,
            };
            if dir == Direction::In {
                inputs.push(io);
            } else {
                outputs.push(io);
            }
            continue;
        }

        // uniform block: layout(...) uniform Name { ... } Name; — may span
        // multiple lines, so accumulate until the closing brace.
        if block_acc.is_none() && line.starts_with("layout(") && line.contains("uniform ") {
            if !line.contains('{') {
                // Plain uniform (sampler/texture) declaration, not a block.
                continue;
            }
            if line.contains('}') {
                if let Some(b) = finish_block(line)? {
                    uniform_blocks.push(b);
                }
            } else {
                block_acc = Some(line.to_string());
            }
            continue;
        }
        if let Some(acc) = block_acc.as_mut() {
            acc.push(' ');
            acc.push_str(line);
            if line.contains('}') {
                if let Some(text) = block_acc.take() {
                    if let Some(b) = finish_block(&text)? {
                        uniform_blocks.push(b);
                    }
                }
            }
            continue;
        }
    }

    let stage = stage.ok_or(ParseError::MissingStage)?;
    if version == 0 {
        return Err(ParseError::MissingVersion);
    }
    Ok(ShaderReflection {
        stage,
        version,
        inputs,
        outputs,
        uniform_blocks,
        extensions,
    })
}

fn has_decl(line: &str, kw: &str) -> bool {
    // "in " / "out " must start the declaration (after any layout(...)).
    if !line.ends_with(';') {
        return false;
    }
    let body = match line.strip_prefix("layout(") {
        Some(rest) => match rest.split_once(')') {
            Some((_, r)) => r.trim_start(),
            None => return false,
        },
        None => line,
    };
    body.starts_with(kw)
}

fn extract_layout_u32(line: &str, key: &str) -> Option<u32> {
    // Tolerates "location=0", "location = 0", "location  =  0".
    let mut search = line;
    loop {
        let i = search.find(key)?;
        let after = &search[i + key.len()..];
        if after.starts_with(|c: char| c.is_alphanumeric() || c == '_') {
            search = &search[i + key.len()..];
            continue;
        }
        let digits: String = after
            .chars()
            .skip_while(|c| c.is_whitespace() || *c == '=')
            .take_while(|c| c.is_ascii_digit())
            .collect();
        return digits.parse().ok();
    }
}

/// Complete a (possibly multi-line) uniform block declaration:
/// `layout(std140, set=N, binding=M) uniform Name { members } instance;`
/// Plain `uniform sampler2D name;` declarations (no braces) are not blocks
/// and yield `Ok(None)`.
fn finish_block(text: &str) -> Result<Option<UniformBlock>, ParseError> {
    if !text.contains('{') {
        return Ok(None);
    }
    let (qual, rest) = text
        .split_once(')')
        .ok_or(ParseError::UnbalancedBraces)?;
    let qual = &qual["layout(".len()..];
    let rest = rest.trim_start();
    let rest = rest
        .strip_prefix("uniform ")
        .ok_or(ParseError::UnbalancedBraces)?;
    let name = rest
        .split_whitespace()
        .next()
        .ok_or(ParseError::UnbalancedBraces)?;
    let mut set = None;
    let mut binding = None;
    let mut layout = None;
    for part in qual.split(',') {
        let part = part.trim();
        if part == "std140" || part == "std430" {
            layout = Some(part.to_string());
            continue;
        }
        if let Some((k, v)) = part.split_once('=') {
            let k = k.trim();
            let v = v.trim().parse().ok();
            if k == "set" {
                set = v;
            } else if k == "binding" {
                binding = v;
            }
        }
    }
    let members = count_members(text).ok_or(ParseError::UnbalancedBraces)?;
    Ok(Some(UniformBlock {
        set: set.ok_or(ParseError::MissingDescriptorDecoration {
            name: name.to_string(),
            missing: "set",
        })?,
        binding: binding.ok_or(ParseError::MissingDescriptorDecoration {
            name: name.to_string(),
            missing: "binding",
        })?,
        layout: layout.ok_or(ParseError::MissingBlockLayout {
            name: name.to_string(),
        })?,
        name: name.to_string(),
        members,
    }))
}

fn count_members(line: &str) -> Option<usize> {
    let start = line.find('{')?;
    let end = line.rfind('}')?;
    let inner = &line[start + 1..end];
    Some(
        inner
            .split(';')
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .count(),
    )
}

// ---------------------------------------------------------------------------
// Vendored shader sources (shared by both backends where possible).
// ---------------------------------------------------------------------------

/// Fullscreen blit / entity preview vertex shader.
pub const TRIANGLE_VERT: &str = r#"
#version 450
#extension GL_ARB_shading_language_420pack : require
#pragma stage vertex

layout(std140, set = 0, binding = 0) uniform FrameData {
    mat4 view_proj;
    vec4 fog_color;
    vec4 time_and_params;
} frame;

layout(location = 0) in vec3 in_position;
layout(location = 1) in vec3 in_normal;
layout(location = 2) in vec2 in_texcoord;

layout(location = 0) out vec2 v_texcoord;
layout(location = 1) out vec3 v_normal;
layout(location = 2) out float v_fog_factor;

void main() {
    vec4 world = vec4(in_position, 1.0);
    gl_Position = frame.view_proj * world;
    v_texcoord = in_texcoord;
    v_normal = in_normal;
    v_fog_factor = clamp(gl_Position.w / 100.0, 0.0, 1.0);
}
"#;

/// Matching fragment shader for [`TRIANGLE_VERT`].
pub const TRIANGLE_FRAG: &str = r#"
#version 450
#extension GL_ARB_shading_language_420pack : require
#pragma stage fragment

layout(std140, set = 0, binding = 1) uniform FrameData {
    mat4 view_proj;
    vec4 fog_color;
    vec4 time_and_params;
} frame;

layout(set = 1, binding = 0) uniform sampler2D base_texture;

layout(location = 0) in vec2 v_texcoord;
layout(location = 1) in vec3 v_normal;
layout(location = 2) in float v_fog_factor;

layout(location = 0) out vec4 out_color;

void main() {
    vec4 base = texture(base_texture, v_texcoord);
    vec3 lit = base.rgb * (0.5 + 0.5 * max(dot(v_normal, vec3(0.0, 1.0, 0.0)), 0.0));
    out_color = vec4(mix(lit, frame.fog_color.rgb, v_fog_factor), base.a);
}
"#;

/// Simple solid-color vertex shader for debug/selection boxes.
pub const SOLID_VERT: &str = r#"
#version 450
#pragma stage vertex

layout(std140, set = 0, binding = 0) uniform FrameData {
    mat4 view_proj;
    vec4 fog_color;
    vec4 time_and_params;
} frame;

layout(location = 0) in vec3 in_position;

layout(location = 0) out vec3 v_position;

void main() {
    gl_Position = frame.view_proj * vec4(in_position, 1.0);
    v_position = in_position;
}
"#;

/// All vendored sources with their stage, for the parser test suite.
pub fn all_shader_sources() -> Vec<(&'static str, &'static str)> {
    vec![
        ("triangle.vert", TRIANGLE_VERT),
        ("triangle.frag", TRIANGLE_FRAG),
        ("solid.vert", SOLID_VERT),
    ]
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

    #[test]
    fn parses_all_vendored_shaders() {
        for (name, src) in all_shader_sources() {
            let refl = parse_shader(src).unwrap_or_else(|e| panic!("{name}: {e:?}"));
            assert_eq!(refl.version, 450, "{name} version");
        }
    }

    #[test]
    fn triangle_stages_match_interface() {
        let v = parse_shader(TRIANGLE_VERT).expect("vert");
        let f = parse_shader(TRIANGLE_FRAG).expect("frag");
        assert_eq!(v.stage, Stage::Vertex);
        assert_eq!(f.stage, Stage::Fragment);
        // Every fragment `in` has a matching vertex `out` at same
        // location/type — exactly the check SPIR-V link validation does.
        assert_eq!(v.outputs.len(), f.inputs.len(), "stage interface arity");
        for fin in &f.inputs {
            let vout = v
                .outputs
                .iter()
                .find(|o| o.location == fin.location)
                .unwrap_or_else(|| {
                    panic!("fragment input loc {} has no vertex output", fin.location)
                });
            assert_eq!(vout.ty, fin.ty, "type mismatch at loc {}", fin.location);
            assert_eq!(vout.name, fin.name, "name mismatch at loc {}", fin.location);
        }
    }

    #[test]
    fn uniform_blocks_are_descriptor_ready() {
        let v = parse_shader(TRIANGLE_VERT).expect("vert");
        assert_eq!(v.uniform_blocks.len(), 1);
        let b = &v.uniform_blocks[0];
        assert_eq!(b.name, "FrameData");
        assert_eq!(b.set, 0);
        assert_eq!(b.binding, 0);
        assert_eq!(b.layout, "std140");
        assert_eq!(b.members, 3);
        assert_eq!(v.stage.spirv_execution_model(), "Vertex");

        let f = parse_shader(TRIANGLE_FRAG).expect("frag");
        assert_eq!(f.uniform_blocks.len(), 1);
        assert_eq!(f.uniform_blocks[0].binding, 1);
    }

    #[test]
    fn every_io_has_explicit_location() {
        for (name, src) in all_shader_sources() {
            let r = parse_shader(src).unwrap_or_else(|e| panic!("{name}: {e:?}"));
            for io in r.inputs.iter().chain(r.outputs.iter()) {
                // parse_shader rejects missing locations outright; assert
                // the collected values are sane here for documentation.
                assert!(io.location < 8, "{name} loc {} too high", io.location);
            }
        }
    }

    #[test]
    fn parser_rejects_broken_sources() {
        assert_eq!(parse_shader("void main() {}"), Err(ParseError::MissingStage));
        assert_eq!(
            parse_shader("#pragma stage vertex\nvoid main() {}"),
            Err(ParseError::MissingVersion)
        );
        // Missing location.
        let bad = "#version 450\n#pragma stage vertex\nin vec3 pos;\nvoid main() {}\n";
        assert!(matches!(
            parse_shader(bad),
            Err(ParseError::MissingLocation(_))
        ));
        // Unbalanced braces.
        let bad = "#version 450\n#pragma stage vertex\nvoid main() {\n";
        assert_eq!(parse_shader(bad), Err(ParseError::UnbalancedBraces));
        // Uniform block without binding.
        let bad = "#version 450\n#pragma stage vertex\nlayout(std140, set = 0) uniform B { mat4 m; };\nvoid main() {}\n";
        assert!(matches!(
            parse_shader(bad),
            Err(ParseError::MissingDescriptorDecoration { missing: "binding", .. })
        ));
    }
}
