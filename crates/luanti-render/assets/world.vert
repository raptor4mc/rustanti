#version 450
// World/terrain vertex shader (Vulkan headless device path).
// Per-vertex position + vertex color (nodedef base color * plain lighting
// shading baked by the content_mapblock pipeline), view+projection matrix
// and fog parameters via push constants.
//
// SPDX-License-Identifier: LGPL-2.1-or-later
layout(location = 0) in vec3 in_pos;
layout(location = 1) in vec4 in_color;

layout(push_constant) uniform Push {
    mat4 mvp;        // projection * view (column-major)
    vec4 fog;        // rgb = fog/sky color, a = fog start distance
    vec4 misc;       // x = fog transition length, y,z,w unused
} pc;

layout(location = 0) out vec4 v_color;
layout(location = 1) out float v_dist;

void main() {
    vec4 clip = pc.mvp * vec4(in_pos, 1.0);
    // Vulkan clip space: y points down, flip it so image-space rows match
    // the GL/readback convention (top-to-bottom); z already in [0, 1] via
    // the projection matrix (z_clip_from_zero = true).
    gl_Position = vec4(clip.x, -clip.y, clip.z, clip.w);
    v_color = in_color;
    v_dist = clip.w;
}
