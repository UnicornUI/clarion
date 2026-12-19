#version 450

#ifdef GL_FRAGMENT_PRECISION_HIGH
precision highp float;
#else
precision mediump float;
#endif

layout(push_constant) uniform MeshPushConstants {
    mat4 matrix;
    vec2 tex_scale;
    float alpha;
    float y_inverted;
    vec2 quad_size;
    float corner_radius;
} pc;

layout(binding = 0) uniform sampler2D tex_sampler;

layout(location = 0) in vec2 in_uv;
layout(location = 1) in float in_alpha;
layout(location = 2) in vec2 in_pos;
layout(location = 0) out vec4 out_color;

void main() {
    out_color = texture(tex_sampler, in_uv) * in_alpha;
    if (pc.corner_radius > 0.0) {
        vec2 half_size = pc.quad_size * 0.5;
        vec2 p = in_pos * pc.quad_size;
        vec2 q = abs(p - half_size) - (half_size - vec2(pc.corner_radius));
        float distance = length(max(q, vec2(0.0))) + min(max(q.x, q.y), 0.0) - pc.corner_radius;
        float mask = clamp(0.5 - distance, 0.0, 1.0);
        out_color *= mask;
    }
}
