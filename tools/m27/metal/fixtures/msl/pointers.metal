// MIT. 03-T1-28..30: program-scope constants, pointers stored in buffers, out-of-bounds through a bound buffer.
#include <metal_stdlib>
using namespace metal;

constant float tbl[5] = {1, 2, 3, 4, 5};

static float readNext(constant float *p) { return p[1]; }

kernel void const_table(device const uint *idx [[buffer(0)]], device float *out [[buffer(1)]], uint i [[thread_position_in_grid]])
{
    out[i] = tbl[idx[i]];
    if (i == 0)
        out[5] = readNext(&tbl[2]);
}

struct P { device float *p; };

kernel void ptrs_in_memory(device const P *a [[buffer(0)]], device float *out [[buffer(1)]],
                           device P *c [[buffer(2)]], uint i [[thread_position_in_grid]])
{
    out[i] = *a[i].p;
    if (i == 0) {
        c[0].p = a[0].p + 1;
        out[4] = *c[0].p;
    }
}

kernel void oob_bound(device uint *p [[buffer(0)]], device uint *seen [[buffer(1)]], uint i [[thread_position_in_grid]])
{
    seen[0] = p[1000];
    p[1000] = 7;
}
