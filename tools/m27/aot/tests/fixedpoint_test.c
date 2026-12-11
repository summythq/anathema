#include <arm_neon.h>
#include <stdio.h>
#include <stdint.h>
static void p(const char *n, uint8x16_t v) { uint8_t b[16]; vst1q_u8(b, v); printf("%s ", n); for (int i = 0; i < 16; i++) printf("%02x", b[i]); printf("\n"); }
int main(int argc, char **argv) {
  for (int k = 0; k < 8; k++) {
    double s = (k - 3) * 123.4567 * (1 << (k * 4)) + argc;
    float64x2_t D = {s, -s * 0.37}; float32x4_t F = {(float)s, (float)(-s), (float)(s * 1e-3), 1e30f};
    int64x2_t I = {(int64_t)(s * 1000), -7}; int32x4_t J = {(int32_t)s, -(int32_t)s, 5, -1};
    p("fcvtzs2d12", vreinterpretq_u8_s64(vcvtq_n_s64_f64(D, 12)));
    p("fcvtzu2d3", vreinterpretq_u8_u64(vcvtq_n_u64_f64(D, 3)));
    p("fcvtzs4s16", vreinterpretq_u8_s32(vcvtq_n_s32_f32(F, 16)));
    p("fcvtzu4s1", vreinterpretq_u8_u32(vcvtq_n_u32_f32(F, 1)));
    p("scvtf2d12", vreinterpretq_u8_f64(vcvtq_n_f64_s64(I, 12)));
    p("ucvtf2d40", vreinterpretq_u8_f64(vcvtq_n_f64_u64(vreinterpretq_u64_s64(I), 40)));
    p("scvtf4s8", vreinterpretq_u8_f32(vcvtq_n_f32_s32(J, 8)));
    p("ucvtf2s31", vreinterpretq_u8_f32(vcombine_f32(vcvt_n_f32_u32(vreinterpret_u32_s32(vget_low_s32(J)), 31), vdup_n_f32(0))));
  }
  return 0;
}
