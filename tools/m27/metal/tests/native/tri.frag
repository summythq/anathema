// SPDX-License-Identifier: MIT
// tri.frag: native equivalent of render.metal tri_fs
#version 460
layout(location = 0) in vec3 color;
layout(location = 0) out vec4 o;
void main() { o = vec4(color, 1.0); }
