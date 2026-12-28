#version 330 core
#extension GL_ARB_separate_shader_objects : enable
layout(location = 0) out vec3 v_color;
const vec3 palette[3] = vec3[3](vec3(0.9, 0.1, 0.1), vec3(0.1, 0.9, 0.1), vec3(0.1, 0.1, 0.9));
void main() {
    vec2 pos[3] = vec2[3](vec2(-0.6, -0.6), vec2(0.6, -0.6), vec2(0.0, 0.75));
    gl_Position = vec4(pos[gl_VertexIndex], 0.0, 1.0);
    v_color = palette[gl_VertexIndex];
}
