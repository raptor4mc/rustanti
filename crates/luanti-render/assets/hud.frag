#version 450
// HUD overlay fragment shader (Vulkan headless device path): flat vertex
// color, alpha forced to 1 (the HUD is opaque for this slice — no textures
// yet, item colors are flat per-slot quads).
//
// SPDX-License-Identifier: LGPL-2.1-or-later
layout(location = 0) in vec4 v_color;

layout(push_constant) uniform Push {
    mat4 mvp;
} pc;

layout(location = 0) out vec4 out_color;

void main() {
    out_color = vec4(v_color.rgb, 1.0);
}
