// MIT. 03-T1-04..09, 31: threadgroup memory and threadgroup shapes.
#include <metal_stdlib>
using namespace metal;

kernel void subword_stores(device uchar *out [[buffer(0)]], uint i [[thread_index_in_threadgroup]])
{
    threadgroup uchar t[256];
    t[i] = uchar(i);
    threadgroup_barrier(mem_flags::mem_threadgroup);
    out[i] = t[255 - i];
}

kernel void dyn_tgmem(threadgroup float *a [[threadgroup(0)]], threadgroup uint *b [[threadgroup(1)]],
                      device uint *out [[buffer(0)]], device float *out2 [[buffer(1)]], uint i [[thread_index_in_threadgroup]])
{
    b[i] = i * 3;
    if (i == 0)
        a[15] = 7.0f;
    threadgroup_barrier(mem_flags::mem_threadgroup);
    out[i] = b[1023 - i];
    if (i == 0)
        out2[0] = a[15];
}

// (a plain read of memory never written is removed by the compiler: the store below keeps it, never taken)
kernel void tg_zero(device uint *out [[buffer(0)]], constant uint &never [[buffer(1)]], uint i [[thread_index_in_threadgroup]])
{
    threadgroup uint t[1024];
    if (i == never)
        t[i] = 5;
    threadgroup_barrier(mem_flags::mem_threadgroup);
    out[i] = t[i];
}

kernel void early_return_barrier(device uint *out [[buffer(0)]], uint gid [[thread_position_in_grid]],
                                 uint lid [[thread_position_in_threadgroup]], uint tptg [[threads_per_threadgroup]])
{
    threadgroup uint tg[256];
    if (gid >= 1000)
        return;
    tg[lid] = gid;
    threadgroup_barrier(mem_flags::mem_threadgroup);
    out[gid] = tg[(lid + 1) % tptg];
}

kernel void lid5_return(device uint *out [[buffer(0)]], uint gid [[thread_position_in_grid]],
                        uint lid [[thread_position_in_threadgroup]])
{
    threadgroup uint tg[256];
    if (lid == 5)
        return;
    tg[lid] = gid;
    threadgroup_barrier(mem_flags::mem_threadgroup);
    uint j = (lid + 1) % 256;
    if (j == 5) j = 6;
    out[gid] = tg[j];
}

kernel void deep_tg(device uint *out [[buffer(0)]], uint idx [[thread_index_in_threadgroup]],
                    uint3 pos [[thread_position_in_threadgroup]])
{
    out[idx] = pos.z;
}

kernel void partial_tg(device uint4 *out [[buffer(0)]], uint2 gid [[thread_position_in_grid]],
                       uint2 tptg [[threads_per_threadgroup]], uint sgs [[simdgroups_per_threadgroup]],
                       uint lid [[thread_index_in_threadgroup]])
{
    threadgroup uint t[64];
    t[lid] = gid.x + 100 * gid.y;
    threadgroup_barrier(mem_flags::mem_threadgroup);
    out[gid.y * 37 + gid.x] = uint4(tptg.x, tptg.y, sgs, t[lid]);
}
