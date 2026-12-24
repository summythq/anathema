// MIT. 03-T1-01..03: scalar types and layout, vec3 vs packed stride, type punning.
#include <metal_stdlib>
using namespace metal;

struct S {
    char a; short b; int c; long d; half e; float f; packed_float3 g; float3 h; float2x3 m;
};

static uint off(device const void *m, device const S *s) { return uint((device const char *)m - (device const char *)s); }

kernel void layout_copy(device const S *in [[buffer(0)]], device S *out [[buffer(1)]], device uint *info [[buffer(2)]],
                        uint i [[thread_position_in_grid]])
{
    out[i].a = in[i].a; out[i].b = in[i].b; out[i].c = in[i].c; out[i].d = in[i].d; out[i].e = in[i].e;
    out[i].f = in[i].f; out[i].g = in[i].g; out[i].h = in[i].h; out[i].m = in[i].m;
    if (i == 0) {
        info[0] = off(&in[0].a, in); info[1] = off(&in[0].b, in); info[2] = off(&in[0].c, in); info[3] = off(&in[0].d, in);
        info[4] = off(&in[0].e, in); info[5] = off(&in[0].f, in); info[6] = off(&in[0].g, in); info[7] = off(&in[0].h, in);
        info[8] = off(&in[0].m, in); info[9] = sizeof(S);
    }
}

kernel void vec3_stride(device const float3 *v [[buffer(0)]], device const packed_float3 *p [[buffer(1)]],
                        device float *out [[buffer(2)]], uint i [[thread_position_in_grid]])
{
    out[i] = v[i].z;
    out[4 + i] = p[i].z;
}

kernel void punning(device uint *u [[buffer(0)]], device float *out [[buffer(1)]], uint i [[thread_position_in_grid]])
{
    u[i] = 0x3F800000u;
    threadgroup_barrier(mem_flags::mem_device);
    device float *f = (device float *)u;
    out[i] = f[i];
}
