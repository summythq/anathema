#include <arm_neon.h>
#include <stdio.h>
#include <stdint.h>
#include <string.h>
static void p(const char *n, uint8x16_t v) { uint8_t b[16]; vst1q_u8(b, v); printf("%s ", n); for (int i = 0; i < 16; i++) printf("%02x", b[i]); printf("\n"); }
static inline uint8x16_t vreinterpretq_u8_u8(uint8x16_t x) { return x; }
#define P(n, e) p(n, vreinterpretq_u8_##e)
int main(int argc, char **argv) {
  uint8_t a[16], b[16];
  for (int k = 0; k < 6; k++) {
    for (int i = 0; i < 16; i++) { a[i] = (uint8_t)(i * 37 + k * 91 + argc); b[i] = (uint8_t)(i * 53 + k * 13 + 200); }
    if (k == 5) { memset(a, 0x80, 16); memset(b, 0x7f, 16); }
    uint8x16_t A = vld1q_u8(a), B = vld1q_u8(b);
    P("urhadd8h", u16(vrhaddq_u16(vreinterpretq_u16_u8(A), vreinterpretq_u16_u8(B))));
    P("srhadd16b", s8(vrhaddq_s8(vreinterpretq_s8_u8(A), vreinterpretq_s8_u8(B))));
    P("uhadd16b", u8(vhaddq_u8(A, B)));
    P("shadd4s", s32(vhaddq_s32(vreinterpretq_s32_u8(A), vreinterpretq_s32_u8(B))));
    P("uhsub8h", u16(vhsubq_u16(vreinterpretq_u16_u8(A), vreinterpretq_u16_u8(B))));
    P("shsub2s", u32(vcombine_u32(vreinterpret_u32_s32(vhsub_s32(vreinterpret_s32_u8(vget_low_u8(A)), vreinterpret_s32_u8(vget_low_u8(B)))), vdup_n_u32(0))));
    float32x4_t F = vcvtq_f32_s32(vreinterpretq_s32_u8(A)), G = vcvtq_f32_s32(vreinterpretq_s32_u8(B));
    F = vmulq_n_f32(F, 1e-7f);
    float16x4_t H = vcvt_f16_f32(F);
    P("fcvtn", u16(vcombine_u16(vreinterpret_u16_f16(H), vdup_n_u16(0))));
    P("fcvtn2", f16(vcvt_high_f16_f32(H, G)));
    P("fcvtl", f32(vcvt_f32_f16(H)));
    P("fcvtl2", f32(vcvt_high_f32_f16(vcombine_f16(H, vcvt_f16_f32(vmulq_n_f32(G, 1e-6f))))));
    P("fcmlt4h", u16(vcombine_u16(vcltz_f16(H), vdup_n_u16(1))));
    P("fcmge8h", u16(vcgezq_f16(vcombine_f16(H, H))));
    P("fcmgt4h", u16(vcombine_u16(vcgtz_f16(H), vdup_n_u16(1))));
    P("fcmeq4h", u16(vcombine_u16(vceqz_f16(H), vdup_n_u16(1))));
    P("fneg4h", f16(vcombine_f16(vneg_f16(H), vabs_f16(H))));
    P("fneg8h", f16(vnegq_f16(vcombine_f16(vabs_f16(H), H))));
    P("fcmle4h", u16(vcombine_u16(vclez_f16(H), vdup_n_u16(1))));
    P("sqxtn4h", s16(vcombine_s16(vqmovn_s32(vreinterpretq_s32_u8(A)), vdup_n_s16(3))));
    P("sqxtn2_8h", s16(vqmovn_high_s32(vdup_n_s16(7), vreinterpretq_s32_u8(B))));
    P("uqxtn8b", u8(vcombine_u8(vqmovn_u16(vreinterpretq_u16_u8(A)), vdup_n_u8(9))));
    P("sqxtun8b", u8(vcombine_u8(vqmovun_s16(vreinterpretq_s16_u8(A)), vdup_n_u8(9))));
    P("sqxtun2", u8(vqmovun_high_s16(vdup_n_u8(5), vreinterpretq_s16_u8(B))));
    P("shll2d", u64(vshll_n_u32(vreinterpret_u32_u8(vget_low_u8(A)), 32)));
    P("shll2_8h", u16(vshll_high_n_u8(A, 8)));
    P("clz2s", u32(vcombine_u32(vclz_u32(vreinterpret_u32_u8(vget_low_u8(A))), vdup_n_u32(0))));
    P("clz16b", u8(vclzq_u8(A)));
    P("cls8h", s16(vclsq_s16(vreinterpretq_s16_u8(A))));
    float64x2_t D1 = vcvtq_f64_s64(vreinterpretq_s64_u8(A)), D2 = vcvtq_f64_s64(vreinterpretq_s64_u8(B));
    P("faddp2d", f64(vpaddq_f64(D1, D2)));
    P("faddp4s", f32(vpaddq_f32(F, G)));
    P("faddp2s", f32(vcombine_f32(vpadd_f32(vget_low_f32(F), vget_high_f32(G)), vdup_n_f32(0))));
    P("facgt4s", u32(vcagtq_f32(F, vnegq_f32(vmulq_n_f32(G, 1e-7f)))));
    P("facge2d", u64(vcageq_f64(D1, D2)));
    float16_t h0 = vget_lane_f16(H, 0), h1 = vget_lane_f16(H, 1);
    volatile float16_t r = (h0 < (float16_t)0) ? h1 : h0;
    volatile float16_t z = (h1 == (float16_t)0) ? (float16_t)1.5 : h1;
    uint16_t rr, zz; float16_t r2 = r, z2 = z; memcpy(&rr, &r2, 2); memcpy(&zz, &z2, 2);
    printf("half %04x %04x\n", rr, zz);
  }
  return 0;
}
