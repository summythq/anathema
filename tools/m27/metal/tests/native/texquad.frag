// SPDX-License-Identifier: MIT
// texquad.frag: native equivalent of r2test's quad_fs (one linear sample per pixel), for vkdraw -t
#version 460
layout(set = 0, binding = 0) uniform sampler2D t;
layout(location = 0) in vec2 uv;
layout(location = 0) out vec4 o;
void main() { o = texture(t, uv); }
