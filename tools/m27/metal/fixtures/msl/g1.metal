// MIT. T1-G1: SAXPY, threadgroup-memory sum, SIMD-group sum (spec 06-tests/01).
#include <metal_stdlib>
using namespace metal;

kernel void saxpy(device const float *x [[buffer(0)]], device float *y [[buffer(1)]], constant float &a [[buffer(2)]],
                  constant uint &n [[buffer(3)]], uint i [[thread_position_in_grid]])
{
    if (i < n)
        y[i] = a * x[i] + y[i];
}

// one partial sum per threadgroup (256 threads), tree reduction in threadgroup memory
kernel void tg_sum(device const float *x [[buffer(0)]], device float *partial [[buffer(1)]], constant uint &n [[buffer(2)]],
                   uint i [[thread_position_in_grid]], uint lid [[thread_position_in_threadgroup]],
                   uint gid [[threadgroup_position_in_grid]], uint tptg [[threads_per_threadgroup]])
{
    threadgroup float s[256];
    s[lid] = i < n ? x[i] : 0.0f;
    threadgroup_barrier(mem_flags::mem_threadgroup);
    for (uint w = 128; w > 0; w >>= 1) {
        if (lid < w && lid + w < tptg)
            s[lid] += s[lid + w];
        threadgroup_barrier(mem_flags::mem_threadgroup);
    }
    if (lid == 0)
        partial[gid] = s[0];
}

// one partial sum per SIMD-group
kernel void simd_sum_k(device const float *x [[buffer(0)]], device float *partial [[buffer(1)]], constant uint &n [[buffer(2)]],
                       uint i [[thread_position_in_grid]], uint lane [[thread_index_in_simdgroup]])
{
    float v = i < n ? x[i] : 0.0f;
    float s = simd_sum(v);
    if (lane == 0)
        partial[i / 32] = s;
}
