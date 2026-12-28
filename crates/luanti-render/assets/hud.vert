#version 450
// HUD overlay vertex shader (Vulkan headless device path).
// Screen-space quads (crosshair, hotbar) in stride-28 vertices
// (pos 3×f32 with z = 0 + color 4×f32), ortho matrix via push constants.
// The GL 3.3 twin lives in luanti-render/src/shaders.rs (HUD_VERT_GLSL).
//
// SPDX-License-Identifier: LGPL-2.1-or-later
layout(location = 0) in vec3 in_pos;
layout(location = 1) in vec4 in_color;

layout(push_constant) uniform Push {
    mat4 mvp; // ortho projection, pixel coordinates → clip space
} pc;

layout(location = 0) out vec4 v_color;

void main() {
    vec4 clip = pc.mvp * vec4(in_pos, 1.0);
    // Vulkan clip space: y points down, flip so image-space rows match the
    // GL/readback convention (same flip as world.vert).
    gl_Position = vec4(clip.x, -clip.y, clip.z, clip.w);
    v_color = in_color;
}
