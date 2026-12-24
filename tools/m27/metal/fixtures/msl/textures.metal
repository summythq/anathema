// SPDX-License-Identifier: MIT
// texture fixtures (our own source; the AIR made from it is never committed)
#include <metal_stdlib>
using namespace metal;

kernel void k_tarr(array<texture2d<float>, 3> ts [[texture(0)]], device float *out [[buffer(0)]], uint i [[thread_position_in_grid]])
{
    out[i] = ts[i].read(uint2(0)).r;
}
kernel void k_sample_level(texture2d<float> t [[texture(0)]], sampler s [[sampler(0)]], device float4 *out [[buffer(0)]])
{
    out[0] = t.sample(s, float2(0.5), level(1.0));
    out[1] = t.sample(s, float2(0.5), bias(1.0));
}
fragment float4 f_fetch(float4 dst [[color(0)]]) { return float4(dst.r * 0.5, dst.g + 0.5, dst.b, 1.0); }
