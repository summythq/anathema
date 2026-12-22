// MIT. 03-T1-11..14, 32: SIMD-group and quad-group operations (SIMD-groups are 32 wide).
#include <metal_stdlib>
using namespace metal;

kernel void simdsum_det(device const float *v [[buffer(0)]], device float *out [[buffer(1)]], uint l [[thread_index_in_simdgroup]])
{
    out[l] = simd_sum(v[l]);
}

kernel void simd_permutes(device uint *out [[buffer(0)]], uint gid [[thread_position_in_grid]],
                          uint l [[thread_index_in_simdgroup]])
{
    uint x = gid, y = 1000 + gid;
    uint r = gid * 9;
    out[r + 0] = simd_shuffle(x, 31 - l);
    out[r + 1] = simd_shuffle_up(x, 3);
    out[r + 2] = simd_shuffle_down(x, 3);
    out[r + 3] = simd_shuffle_xor(x, 5);
    out[r + 4] = simd_shuffle_rotate_down(x, 7);
    out[r + 5] = simd_shuffle_and_fill_down(x, y, 2, 8);
    out[r + 6] = simd_broadcast(x, 17);
    out[r + 7] = (uint)(ulong)simd_ballot((x & 1) != 0);
    out[r + 8] = simd_prefix_exclusive_sum(1u);
}

kernel void simd_inactive(device uint *out [[buffer(0)]], uint l [[thread_index_in_simdgroup]])
{
    if (l % 2 == 0)
        out[l] = simd_shuffle_xor(l, 2);
}

kernel void quad_ops(device uint *out [[buffer(0)]], uint l [[thread_index_in_simdgroup]])
{
    out[l * 3 + 0] = quad_sum(l);
    out[l * 3 + 1] = quad_shuffle_xor(l, 1);
    out[l * 3 + 2] = quad_broadcast(l, 2);
}

kernel void simd_reduce_misc(device const int *v [[buffer(0)]], device int *out [[buffer(1)]], uint gid [[thread_position_in_grid]])
{
    int x = v[gid];
    uint r = gid * 6;
    out[r + 0] = simd_max(x);
    out[r + 1] = simd_min(x);
    out[r + 2] = simd_product(x & 1 ? 1 : 2) ;
    out[r + 3] = simd_prefix_inclusive_sum(x);
    out[r + 4] = simd_and(x | 0x100);
    out[r + 5] = simd_or(x & 7);
}
