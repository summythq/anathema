// SPDX-License-Identifier: MIT
// T2 rendering fixtures: vertex and fragment functions (our own source; the AIR made from it is never committed)
#include <metal_stdlib>
using namespace metal;

struct VOut {
    float4 pos [[position]];
    float3 color;
};

// vertices pulled by vertex_id from a buffer
vertex VOut tri_vs(uint vid [[vertex_id]], const device packed_float2 *pos [[buffer(0)]],
                   const device packed_float3 *col [[buffer(1)]])
{
    VOut o;
    o.pos = float4(pos[vid], 0.0, 1.0);
    o.color = col[vid];
    return o;
}

fragment float4 tri_fs(VOut in [[stage_in]]) { return float4(in.color, 1.0); }

// vertices through a vertex descriptor
struct VIn {
    float2 pos [[attribute(0)]];
    float4 color [[attribute(1)]];
};
struct VOut2 {
    float4 pos [[position]];
    float4 color [[user(col)]];
    float depth_hint;
};
struct Uniforms {
    float4x4 mvp;
    float depth;
};
vertex VOut2 stagein_vs(VIn in [[stage_in]], constant Uniforms &u [[buffer(2)]], uint iid [[instance_id]])
{
    VOut2 o;
    o.pos = u.mvp * float4(in.pos, u.depth, 1.0);
    o.pos.x += float(iid) * 0.1;
    o.color = in.color;
    o.depth_hint = u.depth;
    return o;
}
struct FIn2 {
    float depth_hint;
    float4 color [[user(col)]];
};
fragment float4 stagein_fs(FIn2 in [[stage_in]]) { return in.color; }

// several outputs, depth write, front facing, discard, derivatives
struct FOut {
    float4 c0 [[color(0)]];
    uint4 c1 [[color(1)]];
    float d [[depth(any)]];
};
fragment FOut multi_fs(VOut in [[stage_in]], bool ff [[front_facing]])
{
    float4 fc = in.pos;
    if (in.color.r > 0.99) discard_fragment();
    FOut o;
    o.c0 = float4(in.color * (ff ? 1.0 : 0.5), fwidth(in.color.g));
    o.c1 = uint4(uint(fc.x), uint(fc.y), ff ? 1 : 0, 7);
    o.d = 0.25;
    return o;
}

// textures and samplers
struct VOutUV {
    float4 pos [[position]];
    float2 uv;
};
vertex VOutUV quad_vs(uint vid [[vertex_id]])
{
    float2 p = float2((vid << 1) & 2, vid & 2);
    VOutUV o;
    o.pos = float4(p * 2.0 - 1.0, 0.0, 1.0);
    o.uv = float2(p.x, 1.0 - p.y);
    return o;
}
fragment float4 tex_fs(VOutUV in [[stage_in]], texture2d<float> t [[texture(0)]], sampler s [[sampler(0)]])
{
    return t.sample(s, in.uv);
}
fragment float4 tex_const_fs(VOutUV in [[stage_in]], texture2d<float> t [[texture(0)]])
{
    constexpr sampler s(filter::linear, address::clamp_to_edge);
    return t.sample(s, in.uv) + t.read(uint2(0, 0));
}
kernel void tex_write(texture2d<float, access::write> t [[texture(0)]], uint2 g [[thread_position_in_grid]])
{
    t.write(float4(float(g.x) / 255.0, float(g.y) / 255.0, 0.5, 1.0), g);
}
fragment float4 depth_tex_fs(VOutUV in [[stage_in]], depth2d<float> d [[texture(0)]], sampler s [[sampler(0)]])
{
    return float4(d.sample_compare(s, in.uv, 0.5), d.read(uint2(1, 1)), 0, 1);
}
