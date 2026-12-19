#version 100

#ifdef GL_FRAGMENT_PRECISION_HIGH
precision highp float;
#else
precision mediump float;
#endif

uniform sampler2D tex;
uniform float alpha;
uniform vec2 quad_size;
uniform float corner_radius;

varying vec2 clarion_v_uv;
varying vec2 clarion_v_pos;

void main() {
    gl_FragColor = texture2D(tex, clarion_v_uv) * alpha;
    if (corner_radius > 0.0) {
        vec2 half_size = quad_size * 0.5;
        vec2 p = clarion_v_pos * quad_size;
        vec2 q = abs(p - half_size) - (half_size - vec2(corner_radius));
        float distance = length(max(q, vec2(0.0))) + min(max(q.x, q.y), 0.0) - corner_radius;
        float mask = clamp(0.5 - distance, 0.0, 1.0);
        gl_FragColor *= mask;
    }
}
