// MIT. 03-T1-18..23: float math (precise: the cases are compiled with fast math off).
#include <metal_stdlib>
using namespace metal;

kernel void fdiv(device const float2 *in [[buffer(0)]], device float *out [[buffer(1)]], uint i [[thread_position_in_grid]])
{
    out[i] = in[i].x / in[i].y;
}

kernel void unary_math(device const float *x [[buffer(0)]], device float *out [[buffer(1)]], uint i [[thread_position_in_grid]])
{
    float v = x[i];
    uint r = i * 16;
    out[r + 0] = sin(v); out[r + 1] = cos(v); out[r + 2] = tan(v); out[r + 3] = exp(v);
    out[r + 4] = exp2(v); out[r + 5] = log(fabs(v)); out[r + 6] = log2(fabs(v)); out[r + 7] = sqrt(fabs(v));
    out[r + 8] = rsqrt(fabs(v)); out[r + 9] = atan2(v, 0.5f); out[r + 10] = sinpi(v); out[r + 11] = cospi(v);
    out[r + 12] = pow(fabs(v), 1.5f); out[r + 13] = tanh(v); out[r + 14] = asin(clamp(v, -1.0f, 1.0f)); out[r + 15] = exp10(v);
}

kernel void pinned(device float *f [[buffer(0)]], device uint *u [[buffer(1)]], device const float *nanin [[buffer(2)]])
{
    float nan = nanin[0];
    f[0] = round(2.5f); f[1] = round(-2.5f); f[2] = round(0.5f); f[3] = fract(-1e-10f);
    f[4] = fmin(nan, 2.0f); f[5] = fmax(1.0f, nan); f[6] = pow(1.0f, nan); f[7] = pow(nan, 0.0f);
    f[8] = atan2(0.0f, -0.0f); f[9] = atan2(-0.0f, -0.0f); f[10] = ldexp(1.0f, 128); f[11] = median3(1.0f, nan, 3.0f);
    f[12] = 0.0f / nanin[1]; f[13] = sqrt(-nanin[2]); f[14] = nanin[3] - nanin[3]; f[15] = nanin[4] * 1.0f;
    u[0] = clz(0u); u[1] = ctz(0u); u[2] = popcount(0xF0F0u); u[3] = rotate(0x80000001u, 1u);
}

kernel void half_ops(device const half *h [[buffer(0)]], device const float *f [[buffer(1)]], device half *out [[buffer(2)]])
{
    out[0] = h[0] + h[1];
    out[1] = half(f[0]);
    out[2] = half(f[1]);
    out[3] = half(f[2]);
    out[4] = fma(h[2], h[2], h[3]);
    out[5] = h[4] * h[5] - h[6];
}
