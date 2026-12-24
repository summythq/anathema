// MIT. 03-T1-15: atomics on device and threadgroup memory.
#include <metal_stdlib>
using namespace metal;

kernel void atomics(device atomic_uint *cnt [[buffer(0)]], device atomic_int *mx [[buffer(1)]], device atomic_uint *mn [[buffer(2)]],
                    device uint *tgOut [[buffer(3)]], device atomic_uint *cas [[buffer(4)]], device atomic_float *fsum [[buffer(5)]],
                    uint gid [[thread_position_in_grid]], uint lid [[thread_index_in_threadgroup]])
{
    threadgroup atomic_uint t;
    if (lid == 0)
        atomic_store_explicit(&t, 0u, memory_order_relaxed);
    threadgroup_barrier(mem_flags::mem_threadgroup);
    atomic_fetch_add_explicit(cnt, 1u, memory_order_relaxed);
    atomic_fetch_max_explicit(mx, int(gid) - 512, memory_order_relaxed);
    atomic_fetch_min_explicit(mn, gid ^ 0x155u, memory_order_relaxed);
    atomic_fetch_add_explicit(&t, 1u, memory_order_relaxed);
    uint e = atomic_load_explicit(cas, memory_order_relaxed);
    while (!atomic_compare_exchange_weak_explicit(cas, &e, e + 1, memory_order_relaxed, memory_order_relaxed)) {
    }
    atomic_fetch_add_explicit(fsum, 0.5f, memory_order_relaxed);
    threadgroup_barrier(mem_flags::mem_threadgroup);
    if (lid == 0)
        tgOut[gid / 1024] = atomic_load_explicit(&t, memory_order_relaxed);
}

kernel void atomic_xchg_ops(device atomic_uint *a [[buffer(0)]], device uint *old [[buffer(1)]], uint gid [[thread_position_in_grid]])
{
    old[gid] = atomic_exchange_explicit(&a[gid % 4], gid, memory_order_relaxed) | 0;
    atomic_fetch_or_explicit(&a[4], 1u << (gid % 32), memory_order_relaxed);
    atomic_fetch_and_explicit(&a[5], ~(1u << (gid % 32)), memory_order_relaxed);
    atomic_fetch_xor_explicit(&a[6], 1u << (gid % 8), memory_order_relaxed);
    atomic_fetch_sub_explicit(&a[7], 2u, memory_order_relaxed);
}
