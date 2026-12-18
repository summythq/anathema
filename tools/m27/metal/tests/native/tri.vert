// SPDX-License-Identifier: MIT
// tri.vert: native equivalent of fixtures/msl/render.metal tri_vs, same binding contract (air2spv/abi.h)
#version 460
#extension GL_EXT_buffer_reference : require
#extension GL_EXT_shader_explicit_arithmetic_types_int64 : require
#extension GL_EXT_scalar_block_layout : require
layout(buffer_reference, buffer_reference_align = 4, scalar) buffer V2 { vec2 v[]; };
layout(buffer_reference, buffer_reference_align = 4, scalar) buffer V3 { vec3 v[]; };
layout(buffer_reference, buffer_reference_align = 16, scalar) buffer Args { uint64_t addr[31]; };
layout(push_constant) uniform P { Args vs; Args fs; } p;
layout(location = 0) out vec3 color;
void main()
{
	gl_Position = vec4(V2(p.vs.addr[0]).v[gl_VertexIndex], 0.0, 1.0);
	color = V3(p.vs.addr[1]).v[gl_VertexIndex];
}
