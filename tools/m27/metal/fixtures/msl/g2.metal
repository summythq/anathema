// MIT. T1-G2: 256-bin histograms with device atomics, and with threadgroup atomics merged into device memory.
#include <metal_stdlib>
using namespace metal;

kernel void hist_device(device const uchar *data [[buffer(0)]], device atomic_uint *bins [[buffer(1)]],
                        constant uint &n [[buffer(2)]], uint i [[thread_position_in_grid]])
{
    if (i < n)
        atomic_fetch_add_explicit(&bins[data[i]], 1u, memory_order_relaxed);
}

kernel void hist_tg(device const uchar *data [[buffer(0)]], device atomic_uint *bins [[buffer(1)]],
                    constant uint &n [[buffer(2)]], uint i [[thread_position_in_grid]],
                    uint lid [[thread_index_in_threadgroup]], uint tptg [[threads_per_threadgroup]])
{
    threadgroup atomic_uint local[256];
    for (uint b = lid; b < 256; b += tptg)
        atomic_store_explicit(&local[b], 0u, memory_order_relaxed);
    threadgroup_barrier(mem_flags::mem_threadgroup);
    if (i < n)
        atomic_fetch_add_explicit(&local[data[i]], 1u, memory_order_relaxed);
    threadgroup_barrier(mem_flags::mem_threadgroup);
    for (uint b = lid; b < 256; b += tptg) {
        uint c = atomic_load_explicit(&local[b], memory_order_relaxed);
        if (c)
            atomic_fetch_add_explicit(&bins[b], c, memory_order_relaxed);
    }
}
