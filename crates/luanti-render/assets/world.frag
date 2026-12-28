#version 450
// World/terrain fragment shader: vertex color with linear distance fog
// toward the sky color.
//
// SPDX-License-Identifier: LGPL-2.1-or-later
layout(location = 0) in vec4 v_color;
layout(location = 1) in float v_dist;

layout(push_constant) uniform Push {
    mat4 mvp;
    vec4 fog;   // rgb = fog/sky color, a = fog start distance
    vec4 misc;  // x = fog transition length
} pc;

layout(location = 0) out vec4 out_color;

void main() {
    float t = clamp((v_dist - pc.fog.a) / max(pc.misc.x, 1.0), 0.0, 1.0);
    vec3 rgb = mix(v_color.rgb, pc.fog.rgb, t * t);
    out_color = vec4(rgb, 1.0);
}
