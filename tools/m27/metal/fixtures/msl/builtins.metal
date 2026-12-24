// MIT. 03-T1-10: grid builtins.
#include <metal_stdlib>
using namespace metal;

kernel void builtins(device uint *out [[buffer(0)]], uint3 pos [[thread_position_in_grid]], uint3 tpg [[threads_per_grid]],
                     uint3 tgpos [[threadgroup_position_in_grid]], uint3 tgpg [[threadgroups_per_grid]],
                     uint lidx [[thread_index_in_threadgroup]], uint sgi [[simdgroup_index_in_threadgroup]],
                     uint lane [[thread_index_in_simdgroup]], uint tpsg [[threads_per_simdgroup]],
                     uint sgpt [[simdgroups_per_threadgroup]], uint qgi [[quadgroup_index_in_threadgroup]],
                     uint3 lpos [[thread_position_in_threadgroup]])
{
    uint r = (pos.y * tpg.x + pos.x) * 16;
    out[r + 0] = pos.x; out[r + 1] = pos.y; out[r + 2] = tpg.x; out[r + 3] = tpg.y;
    out[r + 4] = tgpos.x; out[r + 5] = tgpos.y; out[r + 6] = tgpg.x; out[r + 7] = tgpg.y;
    out[r + 8] = lidx; out[r + 9] = sgi; out[r + 10] = lane; out[r + 11] = tpsg;
    out[r + 12] = sgpt; out[r + 13] = qgi; out[r + 14] = lpos.x + 10 * lpos.y; out[r + 15] = 99;
}
