/*
 * luanti-render — shared render-stage shader sources.
 * Copyright (C) 2026 the Luanti Rust port contributors
 * SPDX-License-Identifier: LGPL-2.1-or-later
 */

//! GL 3.3 core shader sources for the client render stages (world terrain
//! and the 2D HUD overlay). The Vulkan path compiles the `#version 450`
//! push-constant variants in `assets/` to SPIR-V with `glslangValidator`
//! (see `headless_vulkan`); the GL path compiles these strings directly.
//! Both variants share the same vertex layout and the same per-draw
//! `FrameData` payload (std140 uniform block on GL, push constants on
//! Vulkan), so `ClientRenderer` uploads identical bytes to either backend.

/// World terrain vertex shader (GL 3.3): stride-28 vertices
/// (pos 3×f32 + color 4×f32), FrameData uniform block = the 96-byte
/// push-constant payload (mvp, fog rgba, misc).
pub const WORLD_VERT_GLSL: &str = r#"#version 330 core
layout(location = 0) in vec3 in_pos;
layout(location = 1) in vec4 in_color;
layout(std140) uniform FrameData { mat4 mvp; vec4 fog; vec4 misc; };
out vec4 v_color;
out float v_dist;
void main() {
    vec4 clip = mvp * vec4(in_pos, 1.0);
    gl_Position = clip;
    v_color = in_color;
    v_dist = clip.w;
}
"#;

/// World terrain fragment shader (GL 3.3): vertex color with quadratic
/// distance fog toward the sky color (fog-to-sky blend, matching the
/// Vulkan `world.frag`).
pub const WORLD_FRAG_GLSL: &str = r#"#version 330 core
in vec4 v_color;
in float v_dist;
layout(std140) uniform FrameData { mat4 mvp; vec4 fog; vec4 misc; };
out vec4 out_color;
void main() {
    float t = clamp((v_dist - fog.a) / max(misc.x, 1.0), 0.0, 1.0);
    out_color = vec4(mix(v_color.rgb, fog.rgb, t * t), 1.0);
}
"#;

/// HUD overlay vertex shader (GL 3.3): screen-space quads, stride-28
/// vertices (pos 3×f32 with z = 0 + color 4×f32), ortho FrameData
/// (mvp only, 64 bytes).
pub const HUD_VERT_GLSL: &str = r#"#version 330 core
layout(location = 0) in vec3 in_pos;
layout(location = 1) in vec4 in_color;
layout(std140) uniform FrameData { mat4 mvp; };
out vec4 v_color;
void main() {
    gl_Position = mvp * vec4(in_pos, 1.0);
    v_color = in_color;
}
"#;

/// HUD overlay fragment shader (GL 3.3): flat vertex color, no lighting,
/// no depth interaction (the HUD pass runs after the world pass with
/// depth writes off).
pub const HUD_FRAG_GLSL: &str = r#"#version 330 core
in vec4 v_color;
layout(std140) uniform FrameData { mat4 mvp; };
out vec4 out_color;
void main() {
    out_color = vec4(v_color.rgb, 1.0);
}
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn world_shaders_match_frame_data_layout() {
        for src in [WORLD_VERT_GLSL, WORLD_FRAG_GLSL] {
            assert!(src.contains("#version 330 core"));
            assert!(src.contains("layout(std140) uniform FrameData { mat4 mvp; vec4 fog; vec4 misc; };"));
        }
        assert!(WORLD_VERT_GLSL.contains("layout(location = 0) in vec3"));
        assert!(WORLD_VERT_GLSL.contains("layout(location = 1) in vec4"));
        assert!(WORLD_FRAG_GLSL.contains("mix(v_color.rgb, fog.rgb, t * t)"));
    }

    #[test]
    fn hud_shaders_declare_locations_and_ortho_block() {
        for src in [HUD_VERT_GLSL, HUD_FRAG_GLSL] {
            assert!(src.contains("#version 330 core"));
            assert!(src.contains("layout(std140) uniform FrameData { mat4 mvp; };"));
        }
        assert!(HUD_VERT_GLSL.contains("layout(location = 0) in vec3"));
        assert!(HUD_VERT_GLSL.contains("layout(location = 1) in vec4"));
        assert!(HUD_FRAG_GLSL.contains("out_color = vec4(v_color.rgb, 1.0)"));
    }
}
