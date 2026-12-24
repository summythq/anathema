// MIT. 03-T1-16, 17: float->int conversions and integer edge cases.
#include <metal_stdlib>
using namespace metal;

kernel void f2i(device const float *in [[buffer(0)]], device int *oi [[buffer(1)]], device uint *ou [[buffer(2)]],
                device short *os [[buffer(3)]], device uchar *oc [[buffer(4)]], device long *ol [[buffer(5)]],
                device ulong *oul [[buffer(6)]], uint i [[thread_position_in_grid]])
{
    float x = in[i];
    oi[i] = int(x); ou[i] = uint(x); os[i] = short(x); oc[i] = uchar(x); ol[i] = long(x); oul[i] = ulong(x);
}

kernel void int_edges(device const int *a [[buffer(0)]], device const int *b [[buffer(1)]], device int *q [[buffer(2)]],
                      device int *r [[buffer(3)]], device uint *sh [[buffer(4)]], uint i [[thread_position_in_grid]])
{
    q[i] = a[i] / b[i];
    r[i] = a[i] % b[i];
    sh[i] = 1u << uint(b[i] + 33);
}

kernel void int_ops(device const uint *a [[buffer(0)]], device const uint *b [[buffer(1)]], device uint *out [[buffer(2)]],
                    uint i [[thread_position_in_grid]])
{
    uint x = a[i], y = b[i];
    uint r = i * 12;
    out[r + 0] = clz(x); out[r + 1] = ctz(x); out[r + 2] = popcount(x); out[r + 3] = rotate(x, y & 31);
    out[r + 4] = mulhi(x, y); out[r + 5] = addsat(x, y); out[r + 6] = subsat(x, y); out[r + 7] = absdiff(x, y);
    out[r + 8] = hadd(x, y); out[r + 9] = rhadd(x, y); out[r + 10] = reverse_bits(x); out[r + 11] = extract_bits(x, y & 15, 8);
}

kernel void int_signed_ops(device const int *a [[buffer(0)]], device const int *b [[buffer(1)]], device int *out [[buffer(2)]],
                           uint i [[thread_position_in_grid]])
{
    int x = a[i], y = b[i];
    uint r = i * 8;
    out[r + 0] = abs(x); out[r + 1] = max(x, y); out[r + 2] = min(x, y); out[r + 3] = clamp(x, -100, 100);
    out[r + 4] = mulhi(x, y); out[r + 5] = addsat(x, y); out[r + 6] = subsat(x, y); out[r + 7] = (x >> 3) ^ (y << 2);
}
